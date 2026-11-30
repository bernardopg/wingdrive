//! `wing archive`: compress files into an archive and extract one, as daemon jobs.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Subcommand, ValueEnum};

use crate::context::Context;
use crate::domains::file::args::local_path;
use crate::util::prelude::*;

use wing_core::infra::job::handle::JobReceipt;
use wing_core::ops::archive::{ArchiveCompressInput, ArchiveExtractInput, ArchiveFormat};

#[derive(Subcommand, Debug)]
pub enum ArchiveCmd {
	/// Compress files and folders into one archive
	Compress(CompressArgs),
	/// Extract an archive into a folder
	Extract(ExtractArgs),
}

/// Archive formats WingDrive can write.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatArg {
	Zip,
	Tar,
	TarGz,
	TarBz2,
	TarXz,
	TarZst,
	#[value(name = "7z")]
	SevenZip,
}

impl From<FormatArg> for ArchiveFormat {
	fn from(arg: FormatArg) -> Self {
		match arg {
			FormatArg::Zip => Self::Zip,
			FormatArg::Tar => Self::Tar,
			FormatArg::TarGz => Self::TarGz,
			FormatArg::TarBz2 => Self::TarBz2,
			FormatArg::TarXz => Self::TarXz,
			FormatArg::TarZst => Self::TarZst,
			FormatArg::SevenZip => Self::SevenZip,
		}
	}
}

#[derive(Args, Debug)]
pub struct CompressArgs {
	/// Files and folders to put in the archive
	#[arg(required = true)]
	pub sources: Vec<PathBuf>,
	/// Archive name without the extension
	#[arg(long)]
	pub name: String,
	/// Folder to write the archive into; the current folder if left out
	#[arg(long)]
	pub to: Option<PathBuf>,
	#[arg(long, value_enum, default_value_t = FormatArg::Zip)]
	pub format: FormatArg,
}

impl From<CompressArgs> for ArchiveCompressInput {
	fn from(args: CompressArgs) -> Self {
		Self {
			sources: args.sources.into_iter().map(local_path).collect(),
			destination: local_path(args.to.unwrap_or_else(|| PathBuf::from("."))),
			name: args.name,
			format: args.format.into(),
		}
	}
}

#[derive(Args, Debug)]
pub struct ExtractArgs {
	pub archive: PathBuf,
	/// Folder to extract into; the current folder if left out
	#[arg(long)]
	pub to: Option<PathBuf>,
}

impl From<ExtractArgs> for ArchiveExtractInput {
	fn from(args: ExtractArgs) -> Self {
		Self {
			archive: local_path(args.archive),
			destination: local_path(args.to.unwrap_or_else(|| PathBuf::from("."))),
		}
	}
}

pub async fn run(ctx: &Context, cmd: ArchiveCmd) -> Result<()> {
	let receipt: JobReceipt = match cmd {
		ArchiveCmd::Compress(args) => execute_action!(ctx, ArchiveCompressInput::from(args)),
		ArchiveCmd::Extract(args) => execute_action!(ctx, ArchiveExtractInput::from(args)),
	};
	print_output!(ctx, &receipt, |r: &JobReceipt| {
		println!("Started {}, job {}", r.job_name, r.id);
	});
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(subcommand)]
		cmd: ArchiveCmd,
	}

	#[test]
	fn compress_defaults_to_zip_in_the_current_folder() {
		let Ok(Cli {
			cmd: ArchiveCmd::Compress(args),
		}) = Cli::try_parse_from(["wing", "compress", "a", "b", "--name", "out"])
		else {
			panic!("compress did not parse");
		};
		let input = ArchiveCompressInput::from(args);
		assert_eq!(input.sources.len(), 2);
		assert_eq!(input.format, ArchiveFormat::Zip);
		assert_eq!(
			input.destination.as_local_path().unwrap(),
			std::path::absolute(".").unwrap()
		);
	}

	#[test]
	fn formats_map_to_the_core_names() {
		for (name, format) in [
			("7z", ArchiveFormat::SevenZip),
			("tar-zst", ArchiveFormat::TarZst),
		] {
			let Ok(Cli {
				cmd: ArchiveCmd::Compress(args),
			}) = Cli::try_parse_from(["wing", "compress", "a", "--name", "o", "--format", name])
			else {
				panic!("{name} did not parse");
			};
			assert_eq!(ArchiveCompressInput::from(args).format, format);
		}
		assert!(
			Cli::try_parse_from(["wing", "compress", "a", "--name", "o", "--format", "rar"])
				.is_err()
		);
		assert!(Cli::try_parse_from(["wing", "compress", "--name", "o"]).is_err());
	}

	#[test]
	fn extract_takes_an_optional_destination() {
		let Ok(Cli {
			cmd: ArchiveCmd::Extract(args),
		}) = Cli::try_parse_from(["wing", "extract", "a.zip", "--to", "out"])
		else {
			panic!("extract did not parse");
		};
		let input = ArchiveExtractInput::from(args);
		assert_eq!(
			input.destination.as_local_path().unwrap(),
			std::path::absolute("out").unwrap()
		);
	}
}
