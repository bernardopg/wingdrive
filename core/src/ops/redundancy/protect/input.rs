//! Input types for the second copies

use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;
use uuid::Uuid;

/// Which files to protect
///
/// Files that already have a second copy are never copied again, whatever the selection says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ProtectSelection {
	/// Every file that only one disk holds
	#[default]
	AtRisk,
	/// Those stored on this volume
	Volume(Uuid),
	/// These files, by the UUID of their entry
	Files(Vec<Uuid>),
	/// The files that an earlier run left without a verified copy
	Run(Uuid),
}

/// Input for the list of folders that can receive copies
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct ProtectTargetsInput {
	/// The files to protect. A folder on their own disk is reported as such.
	#[serde(default)]
	pub selection: ProtectSelection,
}

/// Input for the preview of a protect run
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectPreviewInput {
	pub selection: ProtectSelection,
	/// Folder that receives the copies: a location of this device or a folder below one. It does
	/// not have to exist yet.
	pub target: PathBuf,
	/// How many files to list in each part of the answer. The totals always cover all of them.
	/// Defaults to 100, with a maximum of 1,000.
	#[serde(default)]
	pub limit: Option<u32>,
}

/// Input for the action that starts a protect run
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectInput {
	pub selection: ProtectSelection,
	pub target: PathBuf,
	/// `plan` of the preview that was shown. The run is refused when the same input gives another
	/// plan now, so nothing is copied that nobody saw.
	pub plan: String,
}

/// Input for the list of protect runs
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct ProtectRunsInput {
	/// Only this run
	#[serde(default)]
	pub run_id: Option<Uuid>,
	/// How many runs to return, newest first. Defaults to 10, with a maximum of 100.
	#[serde(default)]
	pub limit: Option<u32>,
}
