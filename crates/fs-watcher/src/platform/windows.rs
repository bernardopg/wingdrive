//! Windows-specific event handler
//!
//! Windows ReadDirectoryChangesW provides reasonable rename tracking,
//! but still benefits from event buffering for stability.

use crate::event::{FsEvent, RawEventKind, RawNotifyEvent};
use crate::platform::EventHandler;
use crate::Result;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::trace;

/// Timeout for event stabilization
const STABILIZATION_TIMEOUT_MS: u64 = 100;

/// Windows event handler
pub struct WindowsHandler {
	/// Files pending stabilization
	pending_updates: RwLock<HashMap<PathBuf, Instant>>,

	/// Pending rename sources (waiting for target)
	pending_rename_from: RwLock<Option<(PathBuf, Instant)>>,
}

impl WindowsHandler {
	/// Create a new Windows handler
	pub fn new() -> Self {
		Self {
			pending_updates: RwLock::new(HashMap::new()),
			pending_rename_from: RwLock::new(None),
		}
	}

	/// Evict pending updates that have stabilized
	async fn evict_updates(&self, timeout: Duration) -> Vec<FsEvent> {
		let mut events = Vec::new();
		let mut updates = self.pending_updates.write().await;
		let mut to_remove = Vec::new();

		for (path, timestamp) in updates.iter() {
			if timestamp.elapsed() > timeout {
				to_remove.push(path.clone());
				events.push(FsEvent::modify(path.clone()));
				trace!("Evicting update (stabilized): {}", path.display());
			}
		}

		for path in to_remove {
			updates.remove(&path);
		}

		events
	}

	/// Evict pending rename source if timed out
	async fn evict_pending_rename(&self, timeout: Duration) -> Vec<FsEvent> {
		let mut events = Vec::new();
		let mut pending = self.pending_rename_from.write().await;

		if let Some((path, timestamp)) = pending.take() {
			if timestamp.elapsed() > timeout {
				// Rename source without target - treat as remove
				events.push(FsEvent::remove(path));
			} else {
				// Put it back
				*pending = Some((path, timestamp));
			}
		}

		events
	}
}

impl Default for WindowsHandler {
	fn default() -> Self {
		Self::new()
	}
}

#[async_trait::async_trait]
impl EventHandler for WindowsHandler {
	async fn process(&self, event: RawNotifyEvent) -> Result<Vec<FsEvent>> {
		let Some(path) = event.primary_path().cloned() else {
			return Ok(vec![]);
		};

		match event.kind {
			RawEventKind::Create => {
				// Check if this matches a pending rename
				let pending = self.pending_rename_from.write().await.take();
				if let Some((from_path, _)) = pending {
					return Ok(vec![FsEvent::rename(from_path, path)]);
				}
				Ok(vec![FsEvent::create(path)])
			}
			RawEventKind::Remove => {
				// Buffer as potential rename source
				let mut pending = self.pending_rename_from.write().await;
				*pending = Some((path, Instant::now()));
				Ok(vec![])
			}
			RawEventKind::Unmount => Ok(vec![FsEvent::unmount(path)]),
			RawEventKind::Modify => {
				// Buffer modifications for stabilization
				let mut updates = self.pending_updates.write().await;
				updates.insert(path, Instant::now());
				Ok(vec![])
			}
			RawEventKind::Rename => {
				if event.paths.len() >= 2 {
					let from = event.paths[0].clone();
					let to = event.paths[1].clone();
					return Ok(vec![FsEvent::rename(from, to)]);
				}
				// ReadDirectoryChangesW reports a rename as two events with one path
				// each: the old name, then the new one. The old name is gone by the
				// time its event arrives and the new name exists.
				if std::fs::symlink_metadata(&path).is_err() {
					// Old name. Wait for the new name; without one, `tick` reports a removal.
					let mut pending = self.pending_rename_from.write().await;
					*pending = Some((path, Instant::now()));
					return Ok(vec![]);
				}
				// New name. Without a buffered old name, the item arrived from
				// outside the watched tree.
				match self.pending_rename_from.write().await.take() {
					Some((from_path, _)) => Ok(vec![FsEvent::rename(from_path, path)]),
					None => Ok(vec![FsEvent::create(path)]),
				}
			}
			RawEventKind::Other(ref kind) => {
				trace!("Ignoring unknown event kind: {}", kind);
				Ok(vec![])
			}
		}
	}

	async fn tick(&self) -> Result<Vec<FsEvent>> {
		let timeout = Duration::from_millis(STABILIZATION_TIMEOUT_MS);
		let mut events = Vec::new();

		events.extend(self.evict_updates(timeout).await);
		events.extend(self.evict_pending_rename(timeout).await);

		Ok(events)
	}

	async fn reset(&self) {
		self.pending_updates.write().await.clear();
		*self.pending_rename_from.write().await = None;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn test_handler_creation() {
		let handler = WindowsHandler::new();
		assert!(handler.pending_updates.read().await.is_empty());
		assert!(handler.pending_rename_from.read().await.is_none());
	}

	#[tokio::test]
	async fn test_create_event() {
		let handler = WindowsHandler::new();
		let event = RawNotifyEvent {
			kind: RawEventKind::Create,
			paths: vec![PathBuf::from("C:\\test\\file.txt")],
			timestamp: std::time::SystemTime::now(),
		};

		let events = handler.process(event).await.unwrap();
		assert_eq!(events.len(), 1);
		assert!(events[0].kind.is_create());
	}

	#[tokio::test]
	async fn test_rename_detection() {
		let handler = WindowsHandler::new();

		// First, a remove event (potential rename source)
		let remove_event = RawNotifyEvent {
			kind: RawEventKind::Remove,
			paths: vec![PathBuf::from("C:\\test\\old.txt")],
			timestamp: std::time::SystemTime::now(),
		};
		let events = handler.process(remove_event).await.unwrap();
		assert!(events.is_empty()); // Buffered

		// Then, a create event (rename target)
		let create_event = RawNotifyEvent {
			kind: RawEventKind::Create,
			paths: vec![PathBuf::from("C:\\test\\new.txt")],
			timestamp: std::time::SystemTime::now(),
		};
		let events = handler.process(create_event).await.unwrap();
		assert_eq!(events.len(), 1);
		assert!(events[0].kind.is_rename());
	}

	fn rename_event(path: &std::path::Path) -> RawNotifyEvent {
		RawNotifyEvent {
			kind: RawEventKind::Rename,
			paths: vec![path.to_path_buf()],
			timestamp: std::time::SystemTime::now(),
		}
	}

	/// A rename arrives as the old name and then the new name, one path each.
	#[tokio::test]
	async fn rename_reported_as_old_then_new_name_is_one_rename() {
		let dir = tempfile::tempdir().unwrap();
		let old = dir.path().join(".wing-part-1");
		let new = dir.path().join("copy.txt");
		std::fs::write(&new, b"data").unwrap();
		let handler = WindowsHandler::new();

		assert!(handler
			.process(rename_event(&old))
			.await
			.unwrap()
			.is_empty());
		let events = handler.process(rename_event(&new)).await.unwrap();

		assert_eq!(events.len(), 1);
		assert!(events[0].kind.is_rename());
		assert_eq!(events[0].path, new);
		// Nothing is left to become a removal of either name.
		tokio::time::sleep(Duration::from_millis(STABILIZATION_TIMEOUT_MS + 50)).await;
		assert!(handler.tick().await.unwrap().is_empty());
	}

	#[tokio::test]
	async fn new_name_without_an_old_name_is_a_create() {
		let dir = tempfile::tempdir().unwrap();
		let new = dir.path().join("moved-in.txt");
		std::fs::write(&new, b"data").unwrap();
		let handler = WindowsHandler::new();

		let events = handler.process(rename_event(&new)).await.unwrap();

		assert_eq!(events.len(), 1);
		assert!(events[0].kind.is_create());
	}

	#[tokio::test]
	async fn old_name_without_a_new_name_is_a_remove() {
		let dir = tempfile::tempdir().unwrap();
		let old = dir.path().join("gone.txt");
		let handler = WindowsHandler::new();

		assert!(handler
			.process(rename_event(&old))
			.await
			.unwrap()
			.is_empty());
		tokio::time::sleep(Duration::from_millis(STABILIZATION_TIMEOUT_MS + 50)).await;
		let events = handler.tick().await.unwrap();

		assert_eq!(events.len(), 1);
		assert!(events[0].kind.is_remove());
		assert_eq!(events[0].path, old);
	}
}
