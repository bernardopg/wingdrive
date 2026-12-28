use std::path::PathBuf;

use clap::Args;
use uuid::Uuid;

use wing_core::ops::redundancy::{
	copies::RedundancyStatus, protect::ProtectSelection, summary::RedundancySummaryInput,
};

#[derive(Args, Debug)]
pub struct SummaryArgs {
	/// Restrict summary to specific volume UUIDs (can be specified multiple times).
	/// Omit to summarize the entire library.
	#[arg(long = "volume", value_name = "VOLUME_UUID")]
	pub volumes: Option<Vec<Uuid>>,
}

impl From<SummaryArgs> for RedundancySummaryInput {
	fn from(args: SummaryArgs) -> Self {
		Self {
			volume_uuids: args.volumes,
		}
	}
}

#[derive(Args, Debug)]
pub struct AtRiskArgs {
	/// Only return files stored on this volume (UUID)
	#[arg(long, value_name = "VOLUME_UUID")]
	pub volume: Option<Uuid>,

	/// Show redundant files (content on 2+ connected disks). Same as --status redundant
	#[arg(long, conflicts_with = "status")]
	pub redundant: bool,

	/// Which files to show
	#[arg(long, value_enum, default_value = "at-risk")]
	pub status: Status,

	/// Max number of files to show
	#[arg(long, default_value = "50")]
	pub limit: u32,

	/// Pagination offset
	#[arg(long, default_value = "0")]
	pub offset: u32,
}

impl AtRiskArgs {
	pub fn status(&self) -> Status {
		if self.redundant {
			Status::Redundant
		} else {
			self.status
		}
	}
}

/// A line of the redundancy summary.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
	/// Every copy on record is on one physical disk
	AtRisk,
	/// Copies on 2+ physical disks that are connected
	Redundant,
	/// Copies on 2+ physical disks, but fewer than 2 are connected
	OfflineCopy,
	/// Copies on 2+ volumes, and the physical disk of at least one is unknown
	UnknownDisk,
	/// No content hash, so copies cannot be found
	Unhashed,
}

impl Status {
	/// Text for "No ... files found."
	pub fn label(self) -> &'static str {
		match self {
			Self::AtRisk => "at-risk",
			Self::Redundant => "redundant",
			Self::OfflineCopy => "offline-copy",
			Self::UnknownDisk => "unknown-disk",
			Self::Unhashed => "unhashed",
		}
	}
}

impl From<Status> for RedundancyStatus {
	fn from(status: Status) -> Self {
		match status {
			Status::AtRisk => Self::AtRisk,
			Status::Redundant => Self::Redundant,
			Status::OfflineCopy => Self::OfflineCopy,
			Status::UnknownDisk => Self::UnknownDisk,
			Status::Unhashed => Self::Unhashed,
		}
	}
}

#[derive(Args, Debug)]
pub struct CompareArgs {
	/// First volume UUID
	pub volume_a: Uuid,

	/// Second volume UUID
	pub volume_b: Uuid,

	/// What to compare
	#[arg(long, value_enum, default_value = "unique-a")]
	pub mode: CompareMode,

	/// Max number of files to show
	#[arg(long, default_value = "50")]
	pub limit: u32,

	/// Pagination offset
	#[arg(long, default_value = "0")]
	pub offset: u32,
}

#[derive(clap::ValueEnum, Clone, Debug)]
pub enum CompareMode {
	/// Files present on volume A but not on volume B
	UniqueA,
	/// Files present on volume B but not on volume A
	UniqueB,
	/// Files present on both volumes
	Shared,
}

#[derive(Args, Debug)]
pub struct ProtectArgs {
	/// Folder on another physical disk that receives the copies. It has to be in a location of
	/// this device, and it is created when it does not exist
	#[arg(long = "to", value_name = "FOLDER")]
	pub target: PathBuf,

	/// Only at-risk files stored on this volume (UUID). Without a selection, every at-risk file
	#[arg(long, value_name = "VOLUME_UUID", conflicts_with_all = ["files", "retry"])]
	pub volume: Option<Uuid>,

	/// Only this file (UUID, can be specified multiple times)
	#[arg(long = "file", value_name = "FILE_UUID", conflicts_with = "retry")]
	pub files: Vec<Uuid>,

	/// Only the files that this earlier run left at risk
	#[arg(long, value_name = "RUN_UUID")]
	pub retry: Option<Uuid>,

	/// Show what would be copied, and what cannot be copied and why, and stop
	#[arg(long)]
	pub dry_run: bool,

	/// Start without asking
	#[arg(long, short = 'y')]
	pub yes: bool,

	/// Max number of files to list for each part of the preview
	#[arg(long, default_value = "20")]
	pub limit: u32,
}

impl ProtectArgs {
	pub fn selection(&self) -> ProtectSelection {
		if let Some(run) = self.retry {
			ProtectSelection::Run(run)
		} else if !self.files.is_empty() {
			ProtectSelection::Files(self.files.clone())
		} else if let Some(volume) = self.volume {
			ProtectSelection::Volume(volume)
		} else {
			ProtectSelection::AtRisk
		}
	}
}

#[derive(Args, Debug)]
pub struct RunsArgs {
	/// Only this run
	#[arg(long, value_name = "RUN_UUID")]
	pub run: Option<Uuid>,

	/// Max number of runs to show
	#[arg(long, default_value = "10")]
	pub limit: u32,
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;
	#[derive(Parser)]
	struct Protect {
		#[command(flatten)]
		args: ProtectArgs,
	}
	#[derive(Parser)]
	struct Summary {
		#[command(flatten)]
		args: SummaryArgs,
	}
	#[derive(Parser)]
	struct Risk {
		#[command(flatten)]
		args: AtRiskArgs,
	}
	#[derive(Parser)]
	struct Compare {
		#[command(flatten)]
		args: CompareArgs,
	}
	const A: &str = "550e8400-e29b-41d4-a716-446655440000";
	const B: &str = "550e8400-e29b-41d4-a716-446655440001";

	#[test]
	fn protect_takes_one_selection_and_defaults_to_every_at_risk_file() {
		let selection = |more: &[&str]| {
			let args = ["wing", "--to", "/mnt/backup"].iter().chain(more);
			Protect::try_parse_from(args).map(|cli| cli.args.selection())
		};
		let (a, b) = (Uuid::parse_str(A).unwrap(), Uuid::parse_str(B).unwrap());
		assert_eq!(selection(&[]).unwrap(), ProtectSelection::AtRisk);
		assert_eq!(
			selection(&["--volume", A]).unwrap(),
			ProtectSelection::Volume(a)
		);
		assert_eq!(
			selection(&["--file", A, "--file", B]).unwrap(),
			ProtectSelection::Files(vec![a, b])
		);
		assert_eq!(
			selection(&["--retry", B]).unwrap(),
			ProtectSelection::Run(b)
		);
		for two in [
			["--volume", A, "--file", B],
			["--volume", A, "--retry", B],
			["--file", A, "--retry", B],
		] {
			assert!(selection(&two).is_err(), "{two:?}");
		}
		assert!(
			Protect::try_parse_from(["wing"]).is_err(),
			"nothing chooses a folder for the person"
		);
	}
	#[test]
	fn summary_default_covers_library() {
		let input: RedundancySummaryInput = Summary::try_parse_from(["wing"]).unwrap().args.into();
		assert!(input.volume_uuids.is_none());
	}
	#[test]
	fn summary_preserves_multiple_volumes() {
		let input: RedundancySummaryInput =
			Summary::try_parse_from(["wing", "--volume", A, "--volume", B])
				.unwrap()
				.args
				.into();
		assert_eq!(
			input.volume_uuids.unwrap(),
			[Uuid::parse_str(A).unwrap(), Uuid::parse_str(B).unwrap()]
		);
	}
	#[test]
	fn summary_rejects_bad_uuid() {
		assert!(Summary::try_parse_from(["wing", "--volume", "bad"]).is_err());
	}
	#[test]
	fn risk_defaults_to_first_page() {
		let a = Risk::try_parse_from(["wing"]).unwrap().args;
		assert!(a.volume.is_none());
		assert_eq!(a.status(), Status::AtRisk);
		assert_eq!((a.limit, a.offset), (50, 0));
	}
	#[test]
	fn risk_preserves_filters() {
		let a = Risk::try_parse_from([
			"wing",
			"--volume",
			A,
			"--redundant",
			"--limit",
			"3",
			"--offset",
			"2",
		])
		.unwrap()
		.args;
		assert_eq!(a.volume, Some(Uuid::parse_str(A).unwrap()));
		assert_eq!(a.status(), Status::Redundant);
		assert_eq!((a.limit, a.offset), (3, 2));
	}
	#[test]
	fn risk_accepts_every_status_and_one_at_a_time() {
		use clap::ValueEnum;
		for status in Status::value_variants() {
			let a = Risk::try_parse_from(["wing", "--status", status.label()])
				.unwrap()
				.args;
			assert_eq!(a.status(), *status);
			assert_eq!(
				format!("{:?}", RedundancyStatus::from(*status)),
				format!("{status:?}")
			);
		}
		assert!(
			Risk::try_parse_from(["wing", "--redundant", "--status", "unhashed"]).is_err(),
			"two different answers to one question"
		);
	}
	#[test]
	fn risk_rejects_negative_pagination() {
		assert!(Risk::try_parse_from(["wing", "--limit", "-1"]).is_err());
	}
	#[test]
	fn compare_defaults_to_unique_a() {
		let a = Compare::try_parse_from(["wing", A, B]).unwrap().args;
		assert!(matches!(a.mode, CompareMode::UniqueA));
		assert_eq!((a.limit, a.offset), (50, 0));
	}
	#[test]
	fn compare_accepts_shared_mode_and_pagination() {
		let a = Compare::try_parse_from([
			"wing", A, B, "--mode", "shared", "--limit", "2", "--offset", "8",
		])
		.unwrap()
		.args;
		assert_eq!(a.volume_a, Uuid::parse_str(A).unwrap());
		assert_eq!(a.volume_b, Uuid::parse_str(B).unwrap());
		assert!(matches!(a.mode, CompareMode::Shared));
		assert_eq!((a.limit, a.offset), (2, 8));
	}
	#[test]
	fn compare_accepts_unique_b() {
		assert!(matches!(
			Compare::try_parse_from(["wing", A, B, "--mode", "unique-b"])
				.unwrap()
				.args
				.mode,
			CompareMode::UniqueB
		));
	}
	#[test]
	fn compare_rejects_missing_or_invalid_volumes_and_mode() {
		for args in [
			vec!["wing", A],
			vec!["wing", A, "bad"],
			vec!["wing", A, B, "--mode", "invalid"],
		] {
			assert!(Compare::try_parse_from(args).is_err());
		}
	}
}

#[cfg(test)]
#[path = "args/matrix.rs"]
mod matrix;
