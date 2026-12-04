//! Restoring the adapters of a lockfile on another machine.
//!
//! `wing adapters lock` exports `adapters.lock.json`; `wing adapters restore` reads it elsewhere.
//! [`plan_restore`] compares each locked adapter with what is installed and what the registries
//! publish now, and decides without side effects. A restore never replaces an adapter that is
//! already installed, and installs a locked version only when the registry still serves the same
//! archive (same version and SHA-256). A newer version is offered as [`RestorePlan::Newer`] and is
//! installed only when the user allows it.

use std::collections::BTreeMap;

use super::{version_key, LockEntry, StoreIndex, OFFICIAL_REGISTRY};

/// What a restore does with one locked adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestorePlan {
	/// The adapter is installed here already, in this version; nothing to do.
	Installed { version: String },
	/// The registry serves the locked version with the locked checksum: install it.
	Install,
	/// The registry serves only a newer version; install it if the user allows newer versions.
	Newer { published: String },
	/// It cannot be restored; the reason says why.
	Unavailable { reason: String },
}

/// One locked adapter and what to do with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreStep {
	pub id: String,
	pub locked: LockEntry,
	pub plan: RestorePlan,
}

fn registry_label(registry: Option<&str>) -> &str {
	registry.unwrap_or(OFFICIAL_REGISTRY)
}

/// Decides, for every adapter of `locked`, whether to install it from `index`.
///
/// `installed` is this machine's lockfile and `index` the merged index of the registries
/// configured here (`None` before any index was downloaded). Steps come in id order.
pub fn plan_restore(
	locked: &BTreeMap<String, LockEntry>,
	installed: &BTreeMap<String, LockEntry>,
	index: Option<&StoreIndex>,
) -> Vec<RestoreStep> {
	locked
		.iter()
		.map(|(id, entry)| RestoreStep {
			id: id.clone(),
			locked: entry.clone(),
			plan: plan_one(id, entry, installed.get(id), index),
		})
		.collect()
}

fn plan_one(
	id: &str,
	locked: &LockEntry,
	installed: Option<&LockEntry>,
	index: Option<&StoreIndex>,
) -> RestorePlan {
	let unavailable = |reason: String| RestorePlan::Unavailable { reason };
	if let Some(installed) = installed {
		return RestorePlan::Installed {
			version: installed.version.clone(),
		};
	}
	let Some(index) = index else {
		return unavailable("no adapter index has been downloaded yet".into());
	};
	let Some(published) = index.adapter(id) else {
		return unavailable(format!(
			"no registry configured here publishes it (it came from {})",
			registry_label(locked.registry.as_deref())
		));
	};
	if published.registry != locked.registry {
		return unavailable(format!(
			"it came from {}, but here {} publishes this id",
			registry_label(locked.registry.as_deref()),
			registry_label(published.registry.as_deref())
		));
	}
	if published.version == locked.version {
		if let Some(revocation) = index.revocation(id, &published.version) {
			return unavailable(format!(
				"{} is revoked: {}",
				published.version, revocation.reason
			));
		}
		return match published.artifact() {
			Some(artifact) if artifact.sha256 == locked.sha256 => RestorePlan::Install,
			Some(_) => unavailable(format!(
				"the registry's archive of {} differs from the locked checksum",
				locked.version
			)),
			None => unavailable(format!("{} has no build for this system", locked.version)),
		};
	}
	if version_key(&published.version) > version_key(&locked.version) {
		if let Some(revocation) = index.revocation(id, &published.version) {
			return unavailable(format!(
				"{} is no longer published and {} is revoked: {}",
				locked.version, published.version, revocation.reason
			));
		}
		return RestorePlan::Newer {
			published: published.version.clone(),
		};
	}
	unavailable(format!(
		"the registry offers only {}, older than the locked {}",
		published.version, locked.version
	))
}
