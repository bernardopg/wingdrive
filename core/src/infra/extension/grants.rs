//! # Access Grants
//!
//! An extension reads nothing until a person gives it folders of a library. The manifest
//! only says what an extension wants to do. Grants live in memory: extensions are loaded
//! again after every start, and access starts at none each time.
//!
//! Every access asks for the grant again, so a revocation also ends it for a job that is
//! running. Handles remember the grant they were opened under, and a new grant for the same
//! folder does not bring them back.

use std::{
	collections::HashMap,
	path::{Path, PathBuf},
	sync::{
		atomic::{AtomicU64, Ordering},
		Arc, PoisonError, RwLock,
	},
};

use uuid::Uuid;

/// Who holds a grant: an extension, for one library.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Grantee {
	pub extension_id: String,
	pub library_id: Uuid,
}

/// A folder or file that an extension may read.
#[derive(Debug, Clone)]
pub(super) struct Root {
	/// The path as it was granted.
	pub given: PathBuf,
	/// The same place with its links resolved.
	pub real: PathBuf,
}

#[derive(Debug)]
pub(super) struct Grant {
	id: u64,
	roots: Vec<Root>,
}

impl Grant {
	pub(super) fn id(&self) -> u64 {
		self.id
	}

	/// Whether a path reads like one inside the grant. It may still lead out of it.
	pub(super) fn names(&self, path: &Path) -> bool {
		self.roots
			.iter()
			.any(|root| path.starts_with(&root.given) || path.starts_with(&root.real))
	}

	/// Whether a path whose links are resolved is inside the grant.
	pub(super) fn covers(&self, real: &Path) -> bool {
		self.roots.iter().any(|root| real.starts_with(&root.real))
	}
}

#[derive(Debug, Default)]
pub(super) struct Grants {
	held: RwLock<HashMap<Grantee, Arc<Grant>>>,
	last_id: AtomicU64,
}

impl Grants {
	/// Gives access to `roots`, instead of what the extension had for this library.
	pub(super) fn grant(&self, grantee: Grantee, roots: Vec<Root>) {
		let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
		self.held
			.write()
			.unwrap_or_else(PoisonError::into_inner)
			.insert(grantee, Arc::new(Grant { id, roots }));
	}

	/// Ends access. Once this returns, no guest receives anything read under the grant.
	pub(super) fn revoke(&self, grantee: &Grantee) -> bool {
		self.held
			.write()
			.unwrap_or_else(PoisonError::into_inner)
			.remove(grantee)
			.is_some()
	}

	pub(super) fn revoke_extension(&self, extension_id: &str) {
		self.held
			.write()
			.unwrap_or_else(PoisonError::into_inner)
			.retain(|grantee, _| grantee.extension_id != extension_id);
	}

	pub(super) fn current(&self, grantee: &Grantee) -> Option<Arc<Grant>> {
		self.held
			.read()
			.unwrap_or_else(PoisonError::into_inner)
			.get(grantee)
			.cloned()
	}

	/// Runs `deliver` if the grant is still held. A revocation waits for `deliver`, which
	/// therefore must only copy what was read before, and never wait for a disk.
	pub(super) fn while_held<T>(
		&self,
		grantee: &Grantee,
		grant_id: u64,
		deliver: impl FnOnce() -> T,
	) -> Option<T> {
		let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
		held.get(grantee)
			.is_some_and(|grant| grant.id == grant_id)
			.then(deliver)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn grantee(extension: &str, library: u128) -> Grantee {
		Grantee {
			extension_id: extension.into(),
			library_id: Uuid::from_u128(library),
		}
	}

	fn root(path: &str) -> Vec<Root> {
		vec![Root {
			given: path.into(),
			real: Path::new("/real").join(path.trim_start_matches('/')),
		}]
	}

	#[test]
	fn a_neighbour_with_the_same_prefix_is_outside() {
		let grants = Grants::default();
		let photos = grantee("photos", 1);
		grants.grant(photos.clone(), root("/a/b"));
		let grant = grants.current(&photos).unwrap();
		assert!(grant.names(Path::new("/a/b/c")) && grant.names(Path::new("/real/a/b")));
		assert!(!grant.names(Path::new("/a/bc")) && !grant.names(Path::new("/a")));
		assert!(grant.covers(Path::new("/real/a/b/c")));
		assert!(!grant.covers(Path::new("/a/b/c")) && !grant.covers(Path::new("/real/a/bc")));
	}

	#[test]
	fn a_new_grant_does_not_revive_what_the_old_one_opened() {
		let grants = Grants::default();
		let photos = grantee("photos", 1);
		assert!(grants.current(&photos).is_none());

		grants.grant(photos.clone(), root("/a"));
		let first = grants.current(&photos).unwrap().id();
		assert_eq!(grants.while_held(&photos, first, || 1), Some(1));
		// Neither another library nor another extension shares it.
		assert!(grants.current(&grantee("photos", 2)).is_none());
		assert!(grants.current(&grantee("finance", 1)).is_none());

		assert!(grants.revoke(&photos));
		assert!(!grants.revoke(&photos));
		assert_eq!(grants.while_held(&photos, first, || 1), None);
		grants.grant(photos.clone(), root("/a"));
		assert_eq!(grants.while_held(&photos, first, || 1), None);
	}

	#[test]
	fn unloading_an_extension_revokes_all_its_libraries() {
		let grants = Grants::default();
		for (extension, library) in [("photos", 1), ("photos", 2), ("finance", 1)] {
			grants.grant(grantee(extension, library), root("/a"));
		}
		grants.revoke_extension("photos");
		assert!(grants.current(&grantee("photos", 1)).is_none());
		assert!(grants.current(&grantee("photos", 2)).is_none());
		assert!(grants.current(&grantee("finance", 1)).is_some());
	}
}
