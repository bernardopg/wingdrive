//! # Extension Permissions
//!
//! What the manifest of an extension allows. It is a request by whoever wrote the extension,
//! so it can only narrow what a grant gives; see [`super::grants`] for the access itself.

use std::{
	collections::VecDeque,
	sync::{Arc, Mutex, PoisonError},
	time::{Duration, Instant},
};

use uuid::Uuid;

use super::types::ManifestPermissions;

/// The most reading calls that a manifest can ask for, per minute.
const MAX_REQUESTS_PER_MINUTE: usize = 60_000;

/// Counts events in a sliding window of one minute.
pub(super) struct CallRate {
	per_minute: usize,
	recent: VecDeque<Instant>,
}

impl CallRate {
	pub(super) fn new(per_minute: usize) -> Self {
		Self {
			per_minute,
			recent: VecDeque::new(),
		}
	}

	/// Counts one more event. `false` when the limit for this minute is reached.
	pub(super) fn take(&mut self) -> bool {
		self.take_at(Instant::now())
	}

	fn take_at(&mut self, now: Instant) -> bool {
		while self
			.recent
			.front()
			.is_some_and(|event| now.duration_since(*event) >= Duration::from_secs(60))
		{
			self.recent.pop_front();
		}
		if self.recent.len() >= self.per_minute {
			return false;
		}
		self.recent.push_back(now);
		true
	}
}

/// The permissions of one loaded extension. Clones share the call rate, so an extension
/// does not get more calls by running more jobs.
#[derive(Clone)]
pub struct ExtensionPermissions {
	allowed_methods: Vec<String>,

	/// Libraries this extension can access ("*" or specific UUIDs)
	allowed_libraries: Vec<String>,

	requests_per_minute: usize,
	calls: Arc<Mutex<CallRate>>,
}

impl ExtensionPermissions {
	/// Create permissions from manifest
	pub fn from_manifest(manifest_perms: &ManifestPermissions) -> Self {
		let requests_per_minute = manifest_perms
			.rate_limits
			.requests_per_minute
			.min(MAX_REQUESTS_PER_MINUTE);
		Self {
			allowed_methods: manifest_perms.methods.clone(),
			allowed_libraries: manifest_perms.libraries.clone(),
			requests_per_minute,
			calls: Arc::new(Mutex::new(CallRate::new(requests_per_minute))),
		}
	}

	/// Whether the manifest names this method, or a group of methods that holds it.
	///
	/// Only an entry that ends with a separator is a group. Otherwise `vdfs.read` would
	/// also allow a later `vdfs.read_secrets`.
	pub fn can_call(&self, method: &str) -> bool {
		self.allowed_methods.iter().any(|allowed| {
			method == allowed || (allowed.ends_with([':', '.']) && method.starts_with(allowed))
		})
	}

	/// Check if extension can access this library
	pub fn can_access_library(&self, library_id: Uuid) -> bool {
		self.allowed_libraries
			.iter()
			.any(|id| id == "*" || id.parse() == Ok(library_id))
	}

	/// Counts a call. Fails with the limit when it is over it.
	pub(super) fn count_call(&self) -> Result<(), usize> {
		let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
		if calls.take() {
			Ok(())
		} else {
			Err(self.requests_per_minute)
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::extension::types::RateLimits;

	fn permissions(
		methods: &[&str],
		libraries: &[&str],
		requests_per_minute: usize,
	) -> ExtensionPermissions {
		ExtensionPermissions::from_manifest(&ManifestPermissions {
			methods: methods.iter().map(|m| m.to_string()).collect(),
			libraries: libraries.iter().map(|l| l.to_string()).collect(),
			rate_limits: RateLimits {
				requests_per_minute,
				..Default::default()
			},
			..Default::default()
		})
	}

	#[test]
	fn a_method_matches_whole_or_by_its_group() {
		let perms = permissions(&["vdfs.", "query:files.directory_listing"], &["*"], 10);
		assert!(perms.can_call("vdfs.read"));
		assert!(perms.can_call("query:files.directory_listing"));
		assert!(!perms.can_call("query:files.directory_listing_of_others"));
		assert!(!perms.can_call("query:files"));
		assert!(!perms.can_call("credentials.delete"));
		assert!(!permissions(&[], &["*"], 10).can_call("vdfs.read"));
		assert!(!permissions(&[""], &["*"], 10).can_call("vdfs.read"));
	}

	#[test]
	fn a_library_matches_by_its_id_or_the_wildcard() {
		let library = Uuid::from_u128(1);
		assert!(permissions(&[], &["*"], 10).can_access_library(library));
		let perms = permissions(&[], &[&library.to_string(), "not-a-uuid"], 10);
		assert!(perms.can_access_library(library));
		assert!(!perms.can_access_library(Uuid::from_u128(2)));
	}

	#[test]
	fn clones_share_the_call_rate_and_a_manifest_cannot_raise_the_highest() {
		let perms = permissions(&[], &[], 2);
		assert_eq!(perms.count_call(), Ok(()));
		assert_eq!(perms.clone().count_call(), Ok(()));
		assert_eq!(perms.count_call(), Err(2));
		assert_eq!(
			permissions(&[], &[], usize::MAX).requests_per_minute,
			MAX_REQUESTS_PER_MINUTE
		);
	}

	#[test]
	fn the_rate_recovers_after_a_minute() {
		let mut rate = CallRate::new(1);
		let start = Instant::now();
		assert!(rate.take_at(start));
		assert!(!rate.take_at(start + Duration::from_secs(59)));
		assert!(rate.take_at(start + Duration::from_secs(60)));
	}
}
