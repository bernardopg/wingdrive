//! Output types for the second copies

use crate::infra::job::types::JobStatus;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::PathBuf;
use uuid::Uuid;

/// Why a file has no verified second copy
///
/// The preview reports those that the index shows. The others come up when the job looks at the
/// disks. In every case the file keeps the status that it had.
#[derive(
	Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
pub enum ProtectProblem {
	/// The content is on two connected disks already
	AlreadyProtected,
	/// A second copy is on record, on a disk that is disconnected
	OfflineCopy,
	/// A second copy is on record, on a volume whose physical disk is unknown
	UnknownDisk,
	/// The file has no content hash, so a copy could not be found again
	Unhashed,
	/// The file is on another device. Only that device can copy it
	OtherDevice,
	/// The disk of the file is disconnected
	SourceOffline,
	/// The physical disk of the file is unknown, so no other disk is known to be independent
	SourceDiskUnknown,
	/// The file is on the same physical disk as the target folder
	SameDisk,
	/// The rules of the target location keep a file with this name or folder out of the index
	ExcludedByRules,
	/// The file is not where the index says
	SourceMissing,
	/// The file could not be read
	SourceUnreadable,
	/// The file is not the one in the index anymore, or it changed while it was copied
	SourceChanged,
	/// The target disk would keep less than the reserve
	NoSpace,
	/// The target disk was disconnected, or another one took its place
	TargetUnavailable,
	/// A file or a link has the name of a folder that the copy needs
	FolderTaken,
	/// The target disk cannot store the name of the file or of a folder above it
	NameRefused,
	/// The target disk did not accept the copy
	WriteFailed,
	/// What was read back from the target disk is not what was written. The copy was deleted
	VerificationFailed,
	/// The copy is there and verified, but it did not get into the index
	NotIndexed,
}

impl ProtectProblem {
	/// The problem in a few English words, for the log, the job and the command line.
	pub fn message(self) -> &'static str {
		match self {
			Self::AlreadyProtected => "already on two connected disks",
			Self::OfflineCopy => "its second copy is on a disconnected disk",
			Self::UnknownDisk => "its second copy is on a volume whose disk is unknown",
			Self::Unhashed => "no content hash yet",
			Self::OtherDevice => "stored on another device",
			Self::SourceOffline => "its disk is disconnected",
			Self::SourceDiskUnknown => "its physical disk is unknown",
			Self::SameDisk => "on the same physical disk as the target",
			Self::ExcludedByRules => "the rules of the target location exclude it",
			Self::SourceMissing => "not found where the index says",
			Self::SourceUnreadable => "could not be read",
			Self::SourceChanged => "changed since it was indexed",
			Self::NoSpace => "not enough free space on the target disk",
			Self::TargetUnavailable => "the target disk is not connected",
			Self::FolderTaken => "something else has the name of a folder it needs",
			Self::NameRefused => "the target disk does not accept this name",
			Self::WriteFailed => "the target disk did not accept the copy",
			Self::VerificationFailed => "the copy did not match the file and was deleted",
			Self::NotIndexed => "copied and verified, but not in the index yet",
		}
	}
}

/// Why a folder cannot receive any copy
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum TargetProblem {
	/// The folder is in no location of this device, so a copy there would never count
	NotInLocation,
	/// The location is not indexed
	NotIndexed,
	/// The disk is disconnected
	Offline,
	/// The physical disk is unknown. An unknown disk is never counted as independent
	DiskUnknown,
	/// The folder is on another disk than its location, through a mount or a link
	OtherDisk,
	/// Something that is not a folder has this name
	NotAFolder,
	/// Every selected file is on this physical disk
	SameDisk,
	/// The copies and the reserve need more than the free space
	NoSpace,
}

impl TargetProblem {
	/// The problem in a few English words, for errors and the command line.
	pub fn message(self) -> &'static str {
		match self {
			Self::NotInLocation => {
				"the target folder is in no location of this device, so copies there would not count"
			}
			Self::NotIndexed => "the location of the target folder is not indexed",
			Self::Offline => "the target disk is not connected",
			Self::DiskUnknown => {
				"the physical disk of the target folder is unknown, and an unknown disk is never counted as independent"
			}
			Self::OtherDisk => "the target folder is on another disk than its location",
			Self::NotAFolder => "the target is not a folder",
			Self::SameDisk => "the files are on the same physical disk as the target folder",
			Self::NoSpace => "not enough free space on the target disk",
		}
	}
}

/// Folders that can receive copies, and why the others cannot
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectTargetsOutput {
	/// Every location of this device
	pub targets: Vec<ProtectTarget>,
}

/// A location of this device as a place for copies
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectTarget {
	pub location_id: Uuid,
	pub name: String,
	pub path: PathBuf,
	pub volume_name: Option<String>,
	/// Free bytes, unless the system does not say
	pub available_bytes: Option<u64>,
	/// None when the folder can receive copies
	pub problem: Option<TargetProblem>,
}

/// What a protect run would do
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectPreviewOutput {
	/// Names this plan. `redundancy.protect` needs it.
	pub plan: String,
	/// Whether a run can start: the target has no problem and there is a file to copy
	pub can_start: bool,
	/// Why the target folder cannot receive the copies
	pub problem: Option<TargetProblem>,
	pub target: PathBuf,
	/// Copies to make, one for each content
	pub file_count: u32,
	/// Bytes of those copies
	pub total_bytes: u64,
	/// Other selected files with the same content as one of the copies. They leave the at-risk
	/// list with it
	pub covered_count: u32,
	/// Files over the limit of one run. Start another one for them
	pub left_out_count: u32,
	/// Free bytes on the target disk, unless the system does not say
	pub available_bytes: Option<u64>,
	/// Bytes that a run leaves free
	pub reserve_bytes: u64,
	/// The first copies
	pub files: Vec<PlannedCopy>,
	/// Files without a copy, by reason
	pub blocked: Vec<BlockedFiles>,
}

/// A copy that a run would make
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PlannedCopy {
	pub file_id: Uuid,
	pub source: PathBuf,
	/// Where the copy goes if the name is free
	pub destination: PathBuf,
	/// Something has that name now. An equal file counts as the copy, and next to anything else the
	/// copy gets a new name
	pub is_name_taken: bool,
	pub size: u64,
}

/// Files that a run would not copy for one reason
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BlockedFiles {
	pub problem: ProtectProblem,
	pub file_count: u32,
	pub total_bytes: u64,
	/// The first of them
	pub files: Vec<BlockedFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct BlockedFile {
	pub file_id: Uuid,
	pub path: PathBuf,
	pub size: u64,
}

/// A protect run that was started
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectOutput {
	pub run_id: Uuid,
	pub job_id: Uuid,
	pub file_count: u32,
	pub total_bytes: u64,
}

/// Protect runs of this device, newest first
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectRunsOutput {
	pub runs: Vec<ProtectRun>,
}

/// A protect run and how far it got
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectRun {
	pub run_id: Uuid,
	/// None when the run stopped before its job existed
	pub job_id: Option<Uuid>,
	/// Status of the job. None when the job is not on record anymore
	pub job_status: Option<JobStatus>,
	pub target: PathBuf,
	pub created_at: crate::timestamp::Timestamp,
	pub finished_at: Option<crate::timestamp::Timestamp>,
	pub file_count: u32,
	pub total_bytes: u64,
	/// Files whose copy was verified and counted
	pub protected_count: u32,
	pub protected_bytes: u64,
	/// Files that the job did not get to
	pub waiting_count: u32,
	/// Files still at risk, with a reason in `failures`
	pub failed_count: u32,
	/// Files that were left at risk and that another run took over or protected
	pub retried_count: u32,
	/// The first files that are still at risk
	pub failures: Vec<ProtectFailure>,
}

/// A file that a run could not protect
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ProtectFailure {
	pub file_id: Uuid,
	pub path: PathBuf,
	pub size: u64,
	pub problem: ProtectProblem,
	/// What the system said, in English
	pub detail: Option<String>,
}
