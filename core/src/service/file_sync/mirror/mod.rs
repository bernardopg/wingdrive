//! # Reviewed local mirrors
//! A caller can inspect a preview but cannot change its operations. Commit
//! compares the entire snapshot again under the library mirror lock.

mod journal;
mod plan;

use super::{sync_conduit, Endpoint, FileSyncService, GenerationStats};
use anyhow::{ensure, Context, Result};
use journal::Journal;
pub use plan::{Change, Operation, Summary};
use plan::{Item, Snapshot};
use std::collections::HashMap;
use std::sync::Arc;
use std::{collections::BTreeSet, path::PathBuf};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub struct Preview {
	conduit: sync_conduit::Model,
	locations: [Option<crate::infra::db::entities::location::Model>; 2],
	selection: Option<[BTreeSet<PathBuf>; 2]>,
	source: Snapshot,
	target: Snapshot,
	summary: Summary,
}

impl Preview {
	pub(crate) fn roots(&self) -> [(PathBuf, (u64, u64)); 2] {
		[&self.source, &self.target].map(|s| (s.root.clone(), s.identity))
	}
	pub(crate) fn conflicts(&self) -> Vec<crate::ops::sync::mirror::MirrorConflict> {
		let identity = |item: &Item| match item {
			Item::File(_, hash) => hash.clone(),
			Item::Directory => "directory".into(),
			Item::Excluded(_) => "excluded".into(),
		};
		self.summary
			.operations
			.iter()
			.enumerate()
			.filter(|(_, op)| matches!(op.change, Change::Replace | Change::TypeConflict))
			.map(|(i, op)| crate::ops::sync::mirror::MirrorConflict {
				path: op.path.clone(),
				source: identity(&self.source.entries[&op.path]),
				target: identity(&self.target.entries[&op.path]),
				slot: (op.change == Change::Replace).then_some(i as u32),
			})
			.collect()
	}

	pub fn summary(&self) -> &Summary {
		&self.summary
	}
	pub fn generation(&self) -> i64 {
		self.conduit.sync_generation + 1
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleanup {
	Keep,
	RetainAndRemove,
}

#[derive(Debug)]
pub struct Receipt {
	pub restore_id: Uuid,
	pub generation: i64,
	pub stats: GenerationStats,
}

impl FileSyncService {
	pub(crate) async fn mirror_receipts(
		&self,
		cache: &mut HashMap<Uuid, (Uuid, i32)>,
	) -> Result<(Option<Uuid>, std::collections::HashMap<(Uuid, i32), Uuid>)> {
		let dir = self.mirror_dir();
		// Completed receipts are immutable. Avoid parsing entire tree manifests on each poll.
		let known = std::mem::take(cache);
		let (pending, receipts) = tokio::task::spawn_blocking(move || -> Result<_> {
			#[derive(serde::Deserialize)]
			struct Header {
				id: Uuid,
				conduit: Uuid,
				generation: i32,
			}
			let mut pending = None;
			let mut receipts = std::collections::HashMap::new();
			if dir.try_exists()? {
				for entry in std::fs::read_dir(dir)? {
					let path = entry?.path();
					if path.extension().is_none_or(|e| e != "json") {
						continue;
					}
					if let Some(id) = path
						.file_stem()
						.and_then(|n| n.to_str())
						.and_then(|n| Uuid::parse_str(n).ok())
					{
						if let Some(key) = known.get(&id) {
							receipts.insert(*key, id);
							continue;
						}
					}
					let Ok(file) = std::fs::File::open(&path) else {
						continue;
					};
					let h: Header = serde_json::from_reader(std::io::BufReader::new(file))?;
					if path.ends_with("pending.json") {
						pending = Some(h.conduit);
					} else {
						receipts.insert((h.conduit, h.generation), h.id);
					}
				}
			}
			Ok((pending, receipts))
		})
		.await??;
		cache.extend(receipts.iter().map(|(key, id)| (*id, *key)));
		Ok((pending, receipts))
	}
	fn mirror_dir(&self) -> PathBuf {
		self.library.path().join("mirror-journal")
	}

	async fn selection(&self, endpoint: &Endpoint) -> Result<BTreeSet<PathBuf>> {
		Ok(self
			.resolver
			.get_entries_recursive(endpoint.entry_id)
			.await?
			.into_iter()
			.map(|e| e.relative_path)
			.collect())
	}

	pub async fn preview_mirror(&self, id: i32) -> Result<Preview> {
		let conduit = self.conduit_manager.get_conduit(id).await?;
		ensure!(conduit.enabled, "Conduit is disabled");
		ensure!(
			matches!(
				sync_conduit::SyncMode::from_str(&conduit.sync_mode),
				Some(sync_conduit::SyncMode::Mirror | sync_conduit::SyncMode::Selective)
			),
			"Expected a one-way mirror"
		);
		let (a, b) = self.endpoints(&conduit).await?;
		let selection = if conduit.use_index_rules {
			Some([self.selection(&a).await?, self.selection(&b).await?])
		} else {
			None
		};
		let dir = self.mirror_dir();
		tokio::task::spawn_blocking(move || {
			ensure!(
				!dir.join("pending.json").try_exists()?,
				"Recover the interrupted mirror before preview"
			);
			let source = Snapshot::read(&a.path)?;
			let target = Snapshot::read(&b.path)?;
			ensure!(
				source.identity != target.identity
					&& !source.root.starts_with(&target.root)
					&& !target.root.starts_with(&source.root),
				"Overlapping mirror roots"
			);
			let library = dir.parent().unwrap().canonicalize()?;
			for tree in [&source, &target] {
				ensure!(
					!library.starts_with(&tree.root) && !tree.root.starts_with(&library),
					"Library storage overlaps the mirror"
				);
			}
			if let Some(sets) = &selection {
				for (set, tree) in sets.iter().zip([&source, &target]) {
					ensure!(
						set.iter().all(|p| tree.entries.contains_key(p)
							|| p.ancestors()
								.any(|a| matches!(tree.entries.get(a), Some(Item::Excluded(_))))),
						"Indexed item missing. Rescan and preview again"
					);
				}
			}
			let summary = plan::describe(&source.entries, &target.entries, selection.as_ref());
			Ok(Preview {
				source,
				target,
				conduit,
				locations: [a.location, b.location],
				selection,
				summary,
			})
		})
		.await?
	}

	/// Cancellation of a caller must not release the lock during promotion.
	pub async fn commit_mirror(&self, preview: Preview, cleanup: Cleanup) -> Result<Receipt> {
		self.commit_controlled(preview, cleanup, None).await
	}
	pub(crate) async fn commit_controlled(
		&self,
		preview: Preview,
		cleanup: Cleanup,
		progress: Option<Arc<crate::ops::sync::mirror::Progress>>,
	) -> Result<Receipt> {
		let service = self.clone();
		tokio::spawn(async move {
			let id = preview.conduit.id;
			{
				let mut active = service.active_syncs.write().await;
				ensure!(!active.contains_key(&id), "Sync already in progress");
				active.insert(id, preview.generation());
			}
			let result = service.commit_reviewed(preview, cleanup, progress).await;
			service.active_syncs.write().await.remove(&id);
			result
		})
		.await?
	}

	async fn commit_reviewed(
		&self,
		preview: Preview,
		cleanup: Cleanup,
		progress: Option<Arc<crate::ops::sync::mirror::Progress>>,
	) -> Result<Receipt> {
		let dir = self.mirror_dir();
		let _lock = tokio::task::spawn_blocking(move || journal::lock(&dir)).await??;
		let id = preview.conduit.id;
		ensure!(
			self.preview_mirror(id).await? == preview,
			"Mirror changed. Preview again"
		);
		let generation = preview.generation();
		let manager = &self.conduit_manager;

		let remove = cleanup == Cleanup::RetainAndRemove;
		let stats = GenerationStats {
			files_copied: preview
				.summary
				.operations
				.iter()
				.filter(|o| matches!(o.change, Change::Copy | Change::Replace))
				.count()
				.try_into()?,
			files_deleted: preview
				.summary
				.operations
				.iter()
				.filter(|o| {
					remove
						&& o.change == Change::Remove
						&& matches!(preview.target.entries.get(&o.path), Some(Item::File(..)))
				})
				.count()
				.try_into()?,
			bytes_transferred: preview.summary.bytes_to_copy.try_into()?,
			..Default::default()
		};
		let row = manager.create_generation(id, generation).await?;
		let restore_id = progress.as_ref().map_or_else(Uuid::new_v4, |p| p.operation);
		let conduit = preview.conduit.uuid;
		let journal = Journal {
			id: restore_id,
			conduit,
			generation: row.id,
			source: preview.source,
			target: preview.target,
			summary: preview.summary,
			remove,
		};
		let dir = self.mirror_dir();
		let result: Result<()> = async {
			let tracker = progress.clone();
			let journal = tokio::task::spawn_blocking(move || -> Result<_> {
				journal.begin(&dir)?;
				journal.apply(|phase, path| {
					if let Some(p) = &progress {
						use std::sync::atomic::Ordering;
						p.check()?;
						if phase == "staged" {
							p.bytes
								.fetch_add(std::fs::metadata(path)?.len(), Ordering::Relaxed);
						}
						if matches!(phase, "promoted" | "removed") {
							p.completed.fetch_add(1, Ordering::Relaxed);
						}
					}
					Ok(())
				})?;
				Ok(journal)
			})
			.await??;
			self.refresh_mirror(id).await?;
			if let Some(p) = tracker {
				p.seal()?;
			}
			manager
				.complete_generation_with_stats(row.id, stats)
				.await?;
			manager
				.update_verification_status(row.id, "verified")
				.await?;
			let dir = self.mirror_dir();
			tokio::task::spawn_blocking(move || journal.finish(&dir)).await??;
			Ok(())
		}
		.await;
		if let Err(error) = result {
			let dir = self.mirror_dir();
			let recovered =
				tokio::task::spawn_blocking(move || journal::recover(&dir, conduit, None)).await?;
			let error = match recovered {
				Ok(Some(_)) => match self.refresh_mirror(id).await {
					Ok(()) => error,
					Err(refresh) => {
						error.context(format!("Restored files need a rescan: {refresh}"))
					}
				},
				Ok(None) => error,
				Err(recovery) => error.context(format!("Unresolved recovery: {recovery}")),
			};
			manager
				.complete_generation_with_stats(
					row.id,
					GenerationStats {
						errors_encountered: 1,
						..Default::default()
					},
				)
				.await?;
			manager
				.update_verification_status(row.id, &format!("failed:{error:#}"))
				.await?;
			manager.record_sync_error(id, format!("{error:#}")).await?;
			return Err(error);
		}
		manager.update_after_sync(id).await.with_context(|| {
			format!("Mirror committed ({restore_id}), generation update failed")
		})?;
		manager
			.add_transfer_totals(id, stats)
			.await
			.with_context(|| format!("Mirror committed ({restore_id}), totals update failed"))?;
		Ok(Receipt {
			restore_id,
			generation,
			stats,
		})
	}

	async fn refresh_mirror(&self, id: i32) -> Result<()> {
		let conduit = self.conduit_manager.get_conduit(id).await?;
		let target = Endpoint::resolve(self.library.db().conn(), conduit.target_entry_id).await?;
		self.reindex_destination(&target).await
	}

	/// Pass None after interruption or the receipt ID to undo a completed mirror.
	pub async fn recover_mirror(&self, id: i32, restore: Option<Uuid>) -> Result<bool> {
		let conduit = self.conduit_manager.get_conduit(id).await?;
		let dir = self.mirror_dir();
		let (_guard, generation) = tokio::task::spawn_blocking(move || -> Result<_> {
			let guard = journal::lock(&dir)?;
			Ok((guard, journal::recover(&dir, conduit.uuid, restore)?))
		})
		.await??;
		let Some(row) = generation else {
			return Ok(false);
		};
		if restore.is_none() {
			self.conduit_manager.complete_generation(row).await?;
		}
		self.conduit_manager
			.update_verification_status(row, "restored")
			.await?;
		self.refresh_mirror(id).await?;
		Ok(true)
	}
}
