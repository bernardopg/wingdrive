//! `adapters.store.restore`: installs the adapters of a lockfile from another machine.
//!
//! The daemon fetches every configured registry, plans the restore with
//! [`wing_archive::store::plan_restore`] and installs what the plan allows. Installed adapters are
//! never replaced. Adapters that ask for permissions need `accept_permissions`, and a version newer
//! than the locked one needs `allow_newer`. `dry_run` returns the plan without installing, so a
//! client can show the permissions before asking.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use wing_archive::store::{self, RestorePlan};

use super::{fetch_all, install::install_from_index, open, reload_libraries, StorePermissions};
use crate::{
	context::CoreContext,
	infra::action::{error::ActionError, CoreAction},
};

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RestoreAdaptersInput {
	/// The text of an `adapters.lock.json`, as `adapters.store.lock` returns it.
	pub lockfile: String,
	/// The user saw and accepted the permissions of the adapters this restore installs.
	#[serde(default)]
	pub accept_permissions: bool,
	/// Install the published version when the locked one is no longer served.
	#[serde(default)]
	pub allow_newer: bool,
	/// Only report what would happen.
	#[serde(default)]
	pub dry_run: bool,
}

/// What happened to one locked adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RestoreOutcome {
	Installed,
	/// `dry_run`: it would be installed.
	WouldInstall,
	/// Already installed here; left alone.
	AlreadyInstalled,
	/// Only a newer version is published and `allow_newer` was not set.
	NewerAvailable,
	/// It cannot be restored; `message` says why.
	Unavailable,
	/// The install failed; `message` has the error.
	Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RestoreResult {
	pub id: String,
	pub locked_version: String,
	pub outcome: RestoreOutcome,
	/// The version installed or about to be, or the one already installed.
	pub version: Option<String>,
	pub message: Option<String>,
	/// What the adapter asks for, for the consent prompt.
	pub permissions: StorePermissions,
	/// The extra registry it comes from, or `None` for the official one.
	pub registry: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct RestoreAdaptersOutput {
	pub results: Vec<RestoreResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreAdaptersAction {
	input: RestoreAdaptersInput,
}

impl CoreAction for RestoreAdaptersAction {
	type Input = RestoreAdaptersInput;
	type Output = RestoreAdaptersOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		store::parse_lockfile(input.lockfile.as_bytes()).map_err(|e| e.to_string())?;
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let input = self.input;
		let locked = store::parse_lockfile(input.lockfile.as_bytes())
			.map_err(|e| ActionError::Internal(e.to_string()))?;
		let store = open(&context).map_err(ActionError::Internal)?;
		let index = fetch_all(&store).await.map_err(ActionError::Internal)?;
		let installed = store
			.installed()
			.map_err(|e| ActionError::Internal(e.to_string()))?;
		let steps = store::plan_restore(&locked, &installed, Some(&index));

		// What would be installed, and whether any of it needs consent.
		let to_install = |plan: &RestorePlan| {
			matches!(plan, RestorePlan::Install)
				|| (input.allow_newer && matches!(plan, RestorePlan::Newer { .. }))
		};
		let permissions_of = |id: &str| {
			index
				.adapter(id)
				.map(|a| StorePermissions::from(&a.permissions))
				.unwrap_or_default()
		};
		if !input.dry_run && !input.accept_permissions {
			let asking: Vec<&str> = steps
				.iter()
				.filter(|s| to_install(&s.plan) && !permissions_of(&s.id).is_empty())
				.map(|s| s.id.as_str())
				.collect();
			if !asking.is_empty() {
				return Err(ActionError::Validation {
					field: "accept_permissions".to_string(),
					message: format!(
						"{} ask for permissions; review them with a dry run and accept them to restore",
						asking.join(", ")
					),
				});
			}
		}

		let mut results = Vec::new();
		let mut changed = false;
		for step in steps {
			let published = index.adapter(&step.id);
			let mut result = RestoreResult {
				id: step.id.clone(),
				locked_version: step.locked.version.clone(),
				outcome: RestoreOutcome::Unavailable,
				version: None,
				message: None,
				permissions: permissions_of(&step.id),
				registry: published
					.map(|a| a.registry.clone())
					.unwrap_or(step.locked.registry.clone()),
			};
			match &step.plan {
				RestorePlan::Installed { version } => {
					result.outcome = RestoreOutcome::AlreadyInstalled;
					result.version = Some(version.clone());
				}
				RestorePlan::Unavailable { reason } => result.message = Some(reason.clone()),
				RestorePlan::Newer { published } if !input.allow_newer => {
					result.outcome = RestoreOutcome::NewerAvailable;
					result.version = Some(published.clone());
					result.message = Some(format!(
						"{} is no longer published; {published} is",
						step.locked.version
					));
				}
				plan => {
					result.version = published.map(|a| a.version.clone());
					if let RestorePlan::Newer { published } = plan {
						result.message =
							Some(format!("{} replaced by {published}", step.locked.version));
					}
					if input.dry_run {
						result.outcome = RestoreOutcome::WouldInstall;
					} else {
						match install_from_index(&store, &index, &step.id, input.accept_permissions)
							.await
						{
							Ok(output) => {
								changed = true;
								result.outcome = RestoreOutcome::Installed;
								result.version = Some(output.version);
							}
							Err(error) => {
								result.outcome = RestoreOutcome::Failed;
								result.message = Some(error.to_string());
							}
						}
					}
				}
			}
			results.push(result);
		}
		if changed {
			reload_libraries(&context, None).await;
		}
		Ok(RestoreAdaptersOutput { results })
	}

	fn action_kind(&self) -> &'static str {
		"adapters.store.restore"
	}
}

crate::register_core_action!(RestoreAdaptersAction, "adapters.store.restore");
