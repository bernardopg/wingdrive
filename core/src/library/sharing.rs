//! # Library sharing policy
//!
//! A library password protects the databases on disk. It says nothing about
//! what the running daemon may send elsewhere while the library is open, so
//! that is a separate choice: the sharing policy. It is one of the settings in
//! `library.json` and stays with the library folder and its backups.
//!
//! A protected library whose owner has not chosen a policy shares nothing. A
//! library without a password keeps sharing as it did before policies existed.
//!
//! Every route that sends content out asks here, so a new route needs one call
//! and cannot disagree with the others.

use std::{
	path::{Path, PathBuf},
	sync::Arc,
};

use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::RwLock;
use uuid::Uuid;

use super::{config::LibraryConfig, Library};
use crate::{
	context::CoreContext,
	domain::addressing::WingPath,
	infra::{action::error::ActionError, db::entities},
	ops::indexing::path_resolver::PathResolver,
};

/// Where the content of a library may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SharingPolicy {
	/// Nothing leaves this device.
	Off,
	/// Paired devices get copies, Wingdrops and library sync.
	PairedDevices,
	/// Also cloud services, unencrypted exports and public links.
	Unrestricted,
}

impl std::fmt::Display for SharingPolicy {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(match self {
			Self::Off => "off",
			Self::PairedDevices => "paired_devices",
			Self::Unrestricted => "unrestricted",
		})
	}
}

/// A way for content to leave a library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareTarget {
	/// Another device this one is paired with.
	PairedDevice,
	/// A cloud service.
	Cloud,
	/// A file outside the library that holds decrypted index data or previews.
	PlainExport,
	/// Anyone who holds a public link.
	PublicLink,
}

impl std::fmt::Display for ShareTarget {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(match self {
			Self::PairedDevice => "sending content to paired devices",
			Self::Cloud => "sending content to a cloud service",
			Self::PlainExport => "writing unencrypted copies outside the library",
			Self::PublicLink => "opening content with a public link",
		})
	}
}

impl SharingPolicy {
	pub fn allows(self, target: ShareTarget) -> bool {
		match self {
			Self::Off => false,
			Self::PairedDevices => target == ShareTarget::PairedDevice,
			Self::Unrestricted => true,
		}
	}

	/// What applies until the owner chooses.
	fn default_for(protected: bool) -> Self {
		if protected {
			Self::Off
		} else {
			Self::Unrestricted
		}
	}
}

/// A library refused to send content out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharingDenied {
	pub library: String,
	pub policy: SharingPolicy,
	/// The owner picked this policy; it is not the default of a protected library.
	pub chosen: bool,
	pub target: ShareTarget,
}

impl std::fmt::Display for SharingDenied {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		let Self {
			library,
			policy,
			target,
			..
		} = self;
		let why = if self.chosen {
			""
		} else {
			" because its owner has not chosen one yet"
		};
		write!(
			f,
			"The sharing policy of library \"{library}\" is \"{policy}\"{why}, which does not allow \
			 {target}. Change it in the library settings or with `wing library sharing`."
		)
	}
}

impl std::error::Error for SharingDenied {}

impl SharingDenied {
	/// The reason another device may read. The name of the library stays here.
	pub fn for_peer(&self) -> String {
		format!(
			"The sharing policy of the library on the other device is \"{}\"",
			self.policy
		)
	}
}

impl From<SharingDenied> for ActionError {
	fn from(denied: SharingDenied) -> Self {
		Self::PermissionDenied {
			action: "share".to_string(),
			reason: denied.to_string(),
		}
	}
}

/// Answers for one library, also from services that must not hold it open.
#[derive(Clone)]
pub struct SharingGate {
	protected: bool,
	config: Arc<RwLock<LibraryConfig>>,
}

impl SharingGate {
	pub(super) fn new(protected: bool, config: Arc<RwLock<LibraryConfig>>) -> Self {
		Self { protected, config }
	}

	#[cfg(test)]
	pub(crate) fn for_tests(protected: bool, sharing: Option<SharingPolicy>) -> Self {
		let config = LibraryConfig {
			version: super::LIBRARY_CONFIG_VERSION,
			id: Uuid::new_v4(),
			name: "Taxes".into(),
			description: None,
			created_at: crate::timestamp::Timestamp::now(),
			updated_at: crate::timestamp::Timestamp::now(),
			settings: super::LibrarySettings {
				sharing,
				..Default::default()
			},
			statistics: Default::default(),
		};
		Self::new(protected, Arc::new(RwLock::new(config)))
	}

	pub async fn library_id(&self) -> Uuid {
		self.config.read().await.id
	}

	/// The policy in force and whether the owner chose it.
	pub async fn policy(&self) -> (SharingPolicy, bool) {
		effective(self.protected, self.config.read().await.settings.sharing)
	}

	pub async fn check(&self, target: ShareTarget) -> Result<(), SharingDenied> {
		let config = self.config.read().await;
		let (policy, chosen) = effective(self.protected, config.settings.sharing);
		if policy.allows(target) {
			return Ok(());
		}
		Err(SharingDenied {
			library: config.name.clone(),
			policy,
			chosen,
			target,
		})
	}
}

/// The policy in force for a stored choice, and whether it is a choice.
pub(super) fn effective(protected: bool, stored: Option<SharingPolicy>) -> (SharingPolicy, bool) {
	(
		stored.unwrap_or_else(|| SharingPolicy::default_for(protected)),
		stored.is_some(),
	)
}

/// Whether a library is encrypted on disk, whether it is open now, and what it
/// may share. The first two are independent: unlocking a library decrypts
/// nothing on disk, and an unprotected library is never locked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LibraryProtection {
	pub library_id: Uuid,
	pub name: String,
	pub path: PathBuf,
	/// The databases on disk need the library password.
	pub encrypted_at_rest: bool,
	/// The library is open in this daemon, so its clients can read it.
	pub unlocked: bool,
	/// The policy in force.
	pub sharing_policy: SharingPolicy,
	/// The owner chose the policy. When false it is the default.
	pub sharing_chosen: bool,
}

/// How a copy or move sends content out, or `None` when it does not.
///
/// Moving something inside the cloud volume or the remote device that already
/// holds it sends nothing new.
pub fn copy_target(sources: &[WingPath], destination: &WingPath) -> Option<ShareTarget> {
	match destination {
		WingPath::Cloud {
			service,
			identifier,
			..
		} => sources
			.iter()
			.any(|source| {
				source
					.as_cloud()
					.is_none_or(|(from, account, _)| from != *service || account != identifier)
			})
			.then_some(ShareTarget::Cloud),
		WingPath::Physical { device_slug, .. } if !destination.is_local() => sources
			.iter()
			.any(|source| source.device_slug() != Some(device_slug.as_str()))
			.then_some(ShareTarget::PairedDevice),
		_ => None,
	}
}

/// Refuses a copy that a library does not allow to leave this device.
pub async fn check_copy(
	context: &CoreContext,
	session: &Library,
	sources: &[WingPath],
	destination: &WingPath,
) -> Result<(), SharingDenied> {
	let Some(target) = copy_target(sources, destination) else {
		return Ok(());
	};
	let local: Vec<PathBuf> = sources
		.iter()
		.filter_map(|source| source.as_local_path().map(Path::to_path_buf))
		.collect();
	check_paths(context, Some(session), &local, target).await
}

/// Refuses to send local files that belong to a library which forbids it.
///
/// `session` answers for everything it sends. Every other open library answers
/// for the files inside its locations; otherwise switching to a library without
/// a password would be a way around the policy of a protected one.
pub async fn check_paths(
	context: &CoreContext,
	session: Option<&Library>,
	paths: &[PathBuf],
	target: ShareTarget,
) -> Result<(), SharingDenied> {
	if let Some(session) = session {
		session.sharing_gate().check(target).await?;
	}
	let Some(manager) = context.library_manager.read().await.clone() else {
		return Ok(());
	};
	let mut resolved = None;
	for library in manager.list().await {
		if session.is_some_and(|session| session.id() == library.id()) {
			continue;
		}
		let Err(denied) = library.sharing_gate().check(target).await else {
			continue;
		};
		let paths = match &resolved {
			Some(paths) => paths,
			None => {
				let mut all = Vec::with_capacity(paths.len());
				for path in paths {
					all.push(canonical(path).await);
				}
				resolved.insert(all)
			}
		};
		match local_location_roots(&library).await {
			Ok(roots) => {
				if paths.iter().any(|path| {
					roots
						.iter()
						.any(|root| path.starts_with(root) || root.starts_with(path))
				}) {
					return Err(denied);
				}
			}
			Err(error) => {
				// Without its locations nobody can say the files are not its own.
				tracing::warn!(library_id = %library.id(), %error, "Could not read the locations of a library that restricts sharing");
				return Err(denied);
			}
		}
	}
	Ok(())
}

/// Resolves links, so that a link outside a location does not hide its target.
async fn canonical(path: &Path) -> PathBuf {
	tokio::fs::canonicalize(path)
		.await
		.unwrap_or_else(|_| path.to_path_buf())
}

/// The folders of the locations this device holds for a library.
pub(crate) async fn local_location_roots(
	library: &Library,
) -> Result<Vec<PathBuf>, sea_orm::DbErr> {
	let db = library.db().conn();
	let own = library.core_context().device_manager.device_id();
	let own = own.map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;
	let Some(device) = entities::device::Entity::find()
		.filter(entities::device::Column::Uuid.eq(own))
		.one(db)
		.await?
	else {
		return Ok(Vec::new());
	};
	let locations = entities::location::Entity::find()
		.filter(entities::location::Column::DeviceId.eq(device.id))
		.all(db)
		.await?;
	let mut roots = Vec::with_capacity(locations.len());
	for entry in locations.into_iter().filter_map(|l| l.entry_id) {
		roots.push(canonical(&PathResolver::get_full_path(db, entry).await?).await);
	}
	Ok(roots)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::backend::CloudServiceType;

	#[test]
	fn each_policy_allows_only_its_routes() {
		use ShareTarget::*;
		let allowed = |policy: SharingPolicy| {
			[PairedDevice, Cloud, PlainExport, PublicLink].map(|target| policy.allows(target))
		};
		assert_eq!(allowed(SharingPolicy::Off), [false; 4]);
		assert_eq!(
			allowed(SharingPolicy::PairedDevices),
			[true, false, false, false]
		);
		assert_eq!(allowed(SharingPolicy::Unrestricted), [true; 4]);
	}

	#[test]
	fn only_a_protected_library_starts_closed() {
		assert_eq!(effective(true, None), (SharingPolicy::Off, false));
		assert_eq!(effective(false, None), (SharingPolicy::Unrestricted, false));
		for protected in [true, false] {
			let chosen = Some(SharingPolicy::PairedDevices);
			assert_eq!(
				effective(protected, chosen),
				(SharingPolicy::PairedDevices, true)
			);
		}
	}

	#[test]
	fn the_error_names_the_policy_and_the_peer_never_reads_the_library_name() {
		let mut denied = SharingDenied {
			library: "Taxes".into(),
			policy: SharingPolicy::Off,
			chosen: false,
			target: ShareTarget::Cloud,
		};
		let message = denied.to_string();
		assert!(message.contains("\"Taxes\" is \"off\" because its owner has not chosen one yet"));
		assert!(message.contains("wing library sharing"));
		denied.chosen = true;
		assert!(!denied.to_string().contains("has not chosen"));
		assert!(denied.for_peer().contains("\"off\""));
		assert!(!denied.for_peer().contains("Taxes"));
		assert!(matches!(
			ActionError::from(denied),
			ActionError::PermissionDenied { reason, .. } if reason.contains("\"off\"")
		));
	}

	#[test]
	fn stored_names_match_the_ones_in_messages() {
		for policy in [
			SharingPolicy::Off,
			SharingPolicy::PairedDevices,
			SharingPolicy::Unrestricted,
		] {
			assert_eq!(
				serde_json::to_value(policy).unwrap(),
				serde_json::Value::String(policy.to_string())
			);
		}
	}

	#[test]
	fn only_copies_that_send_something_new_count() {
		let here = |path: &str| WingPath::local(path);
		let there = |path: &str| WingPath::new("other-laptop".to_string(), path);
		let drive = |account: &str, path: &str| WingPath::Cloud {
			service: CloudServiceType::GoogleDrive,
			identifier: account.into(),
			path: path.into(),
		};
		let content = WingPath::Content {
			content_id: Uuid::nil(),
		};
		let target = |from: &WingPath, to: &WingPath| copy_target(&[from.clone()], to);

		assert_eq!(target(&here("/a"), &here("/b")), None);
		assert_eq!(target(&there("/a"), &here("/b")), None);
		assert_eq!(target(&drive("me", "a"), &here("/b")), None);
		assert_eq!(target(&there("/a"), &there("/b")), None);
		assert_eq!(target(&drive("me", "a"), &drive("me", "b")), None);
		assert_eq!(
			target(&here("/a"), &there("/b")),
			Some(ShareTarget::PairedDevice)
		);
		assert_eq!(
			target(&content, &there("/b")),
			Some(ShareTarget::PairedDevice)
		);
		assert_eq!(
			target(&here("/a"), &drive("me", "b")),
			Some(ShareTarget::Cloud)
		);
		assert_eq!(
			target(&drive("me", "a"), &drive("you", "b")),
			Some(ShareTarget::Cloud)
		);
		assert_eq!(
			target(&content, &drive("me", "b")),
			Some(ShareTarget::Cloud)
		);
		assert_eq!(
			copy_target(&[there("/a"), here("/a")], &there("/b")),
			Some(ShareTarget::PairedDevice)
		);
	}
}
