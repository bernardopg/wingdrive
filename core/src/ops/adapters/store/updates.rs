//! Background adapter update checks: automatic installs and one announcement per version.
//!
//! [`check_once`] runs after each index refresh of [`super::spawn_update_checks`]. It installs the
//! updates the user allowed to install by themselves (`adapter_updates.auto_install`, never one
//! that asks for more permissions), then announces the remaining ones with
//! [`Event::AdapterUpdatesAvailable`]. Each `(id, version)` is announced once: the announced pairs
//! live in `<data dir>/adapters/announced.json`, so a restart does not repeat a notification.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use tracing::{info, warn};
use wing_archive::store::{AvailableUpdate, Store, StoreIndex};

use super::install::install_from_index;
use crate::config::{AdapterUpdatesConfig, AppConfig};
use crate::context::CoreContext;
use crate::infra::event::Event;

/// One adapter update, as an announcement names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AdapterUpdateNotice {
	pub id: String,
	pub name: String,
	/// The installed version before the update.
	pub installed: String,
	pub available: String,
	/// The installed version is revoked, so the update fixes a security problem.
	pub security: bool,
	/// The update asks for permissions the user has not accepted; it waits for consent.
	pub needs_consent: bool,
}

fn announced_path(store_root: &Path) -> PathBuf {
	store_root.join("announced.json")
}

/// `id@version` pairs already announced.
fn read_announced(store_root: &Path) -> BTreeSet<String> {
	std::fs::read(announced_path(store_root))
		.ok()
		.and_then(|bytes| serde_json::from_slice(&bytes).ok())
		.unwrap_or_default()
}

fn write_announced(store_root: &Path, announced: &BTreeSet<String>) {
	let result = serde_json::to_vec_pretty(announced)
		.map_err(std::io::Error::other)
		.and_then(|bytes| std::fs::write(announced_path(store_root), bytes));
	if let Err(error) = result {
		warn!(%error, "cannot remember the announced adapter updates");
	}
}

fn key(notice: &AdapterUpdateNotice) -> String {
	format!("{}@{}", notice.id, notice.available)
}

fn notice(update: &AvailableUpdate, index: &StoreIndex) -> AdapterUpdateNotice {
	AdapterUpdateNotice {
		name: index
			.adapter(&update.id)
			.map(|a| a.name.clone())
			.unwrap_or_else(|| update.id.clone()),
		id: update.id.clone(),
		installed: update.installed.clone(),
		available: update.available.clone(),
		security: update.security,
		needs_consent: update.new_permissions,
	}
}

/// The notices not announced yet, after recording them as announced. Versions no longer pending
/// are forgotten, so the file stays as small as the list of updates.
pub fn take_unannounced(
	store_root: &Path,
	pending: &[AdapterUpdateNotice],
) -> Vec<AdapterUpdateNotice> {
	let announced = read_announced(store_root);
	let fresh: Vec<AdapterUpdateNotice> = pending
		.iter()
		.filter(|n| !announced.contains(&key(n)))
		.cloned()
		.collect();
	let now: BTreeSet<String> = pending.iter().map(key).collect();
	if now != announced {
		write_announced(store_root, &now);
	}
	fresh
}

/// Updates the daemon may install on its own: none that asks for new permissions.
pub fn auto_installable(updates: &[AvailableUpdate]) -> Vec<&AvailableUpdate> {
	updates.iter().filter(|u| !u.new_permissions).collect()
}

/// What one check did, for logs and tests.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CheckOutcome {
	pub installed: Vec<AdapterUpdateNotice>,
	pub announced: Vec<AdapterUpdateNotice>,
}

/// Installs and announces after an index refresh, following `settings`. Returns whether any
/// adapter was installed, so the caller reloads the libraries.
pub async fn check_once(
	context: &Arc<CoreContext>,
	store: &Store,
	store_root: &Path,
	index: &StoreIndex,
	settings: AdapterUpdatesConfig,
) -> Result<CheckOutcome, String> {
	let mut outcome = CheckOutcome::default();
	let updates = store.updates(index).map_err(|e| e.to_string())?;
	if settings.auto_install {
		for update in auto_installable(&updates) {
			match install_from_index(store, index, &update.id, false).await {
				Ok(output) => {
					info!(adapter = %output.id, version = %output.version, "adapter updated automatically");
					outcome.installed.push(notice(update, index));
				}
				Err(error) => {
					warn!(adapter = %update.id, %error, "automatic adapter update failed")
				}
			}
		}
	}
	let pending: Vec<AdapterUpdateNotice> = store
		.updates(index)
		.map_err(|e| e.to_string())?
		.iter()
		.map(|u| notice(u, index))
		.collect();
	if settings.notify {
		outcome.announced = take_unannounced(store_root, &pending);
	}
	if !outcome.announced.is_empty() || !outcome.installed.is_empty() {
		context.events.emit(Event::AdapterUpdatesAvailable {
			updates: outcome.announced.clone(),
			installed: outcome.installed.clone(),
		});
	}
	Ok(outcome)
}

/// The adapter update settings saved in the daemon's config, or the defaults when it cannot be
/// read.
pub fn settings(context: &CoreContext) -> AdapterUpdatesConfig {
	AppConfig::load_from(&context.data_dir)
		.map(|config| config.adapter_updates)
		.unwrap_or_default()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn update(id: &str, available: &str, new_permissions: bool) -> AvailableUpdate {
		AvailableUpdate {
			id: id.into(),
			installed: "1.0.0".into(),
			available: available.into(),
			new_permissions,
			security: false,
		}
	}

	fn notice_of(id: &str, available: &str) -> AdapterUpdateNotice {
		AdapterUpdateNotice {
			id: id.into(),
			name: id.into(),
			installed: "1.0.0".into(),
			available: available.into(),
			security: false,
			needs_consent: false,
		}
	}

	#[test]
	fn each_version_is_announced_once_even_after_a_restart() {
		let dir = tempfile::tempdir().unwrap();
		let root = dir.path();
		let first = [notice_of("notes", "1.1.0")];
		assert_eq!(take_unannounced(root, &first), first);
		// The same version again, as after a restart that reads the file: nothing new.
		assert!(take_unannounced(root, &first).is_empty());
		// A newer version is announced; the older one is forgotten.
		let second = [notice_of("notes", "1.2.0"), notice_of("mail", "2.0.0")];
		assert_eq!(take_unannounced(root, &second), second);
		assert_eq!(
			read_announced(root),
			BTreeSet::from(["mail@2.0.0".to_string(), "notes@1.2.0".to_string()])
		);
		// Installed: nothing pending, the file empties.
		assert!(take_unannounced(root, &[]).is_empty());
		assert!(read_announced(root).is_empty());
		// A damaged file reads as nothing announced.
		std::fs::write(announced_path(root), "not json").unwrap();
		assert_eq!(take_unannounced(root, &first), first);
	}

	#[test]
	fn updates_asking_for_new_permissions_are_never_installed_alone() {
		let updates = [
			update("plain", "1.1.0", false),
			update("asks", "2.0.0", true),
		];
		let ids: Vec<&str> = auto_installable(&updates)
			.iter()
			.map(|u| u.id.as_str())
			.collect();
		assert_eq!(ids, ["plain"]);
	}

	#[test]
	fn settings_default_to_checking_and_notifying_only() {
		let dir = tempfile::tempdir().unwrap();
		let defaults = AdapterUpdatesConfig::default();
		assert!(defaults.check && defaults.notify && !defaults.auto_install);
		let parsed: AdapterUpdatesConfig =
			serde_json::from_str(r#"{"auto_install":true}"#).unwrap();
		assert!(parsed.check && parsed.notify && parsed.auto_install);
		assert_eq!(defaults, AdapterUpdatesConfig::default());
		let _ = dir;
	}
}
