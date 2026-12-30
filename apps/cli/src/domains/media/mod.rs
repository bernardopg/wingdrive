//! `wing media`: run the media processors on one file, and manage the speech models.
//!
//! Each command takes a path to an indexed file or its file ID. Thumbnails and
//! thumbstrips need a daemon built with FFmpeg, transcription one built with speech to
//! text; the daemon answers with an error when its build lacks the feature.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Subcommand};

use crate::context::Context;
use crate::domains::file::{
	args::{plain_path, shell_path},
	more::resolve_entry,
};
use crate::util::prelude::*;

use wing_core::infra::job::handle::JobReceipt;
use wing_core::ops::media::{
	ocr::{ExtractTextInput, ExtractTextOutput},
	proxy::action::{GenerateProxyInput, GenerateProxyOutput},
	speech::{TranscribeAudioInput, TranscribeAudioOutput},
	splat::{GenerateSplatInput, GenerateSplatOutput},
	thumbnail::action::{RegenerateThumbnailInput, RegenerateThumbnailOutput, ThumbnailInput},
	thumbstrip::action::{GenerateThumbstripInput, GenerateThumbstripOutput},
};
use wing_core::ops::models::{
	action::{
		DeleteWhisperModelInput, DeleteWhisperModelOutput, DownloadWhisperModelInput,
		DownloadWhisperModelOutput,
	},
	query::{ListWhisperModelsInput, ListWhisperModelsOutput},
};

#[derive(Subcommand, Debug)]
pub enum MediaCmd {
	/// Generate a file's thumbnails again
	Thumbnail(VariantArgs),
	/// Generate thumbnails for files that are not indexed yet
	Thumbnails(ThumbnailsArgs),
	/// Generate a video's scrub strip
	Thumbstrip(VariantArgs),
	/// Generate a low resolution copy of a video for smooth playback
	Proxy(ProxyArgs),
	/// Read the text in an image (not available yet)
	Ocr(OcrArgs),
	/// Transcribe the speech in an audio or video file
	Transcribe(TranscribeArgs),
	/// Build a 3D Gaussian splat from an image
	Splat(SplatArgs),
	/// List, download and delete the speech-to-text models
	#[command(subcommand)]
	Models(ModelsCmd),
}

#[derive(Args, Debug)]
pub struct VariantArgs {
	/// Path to an indexed file, or its file ID
	pub file: String,
	/// Only these variants (repeat the flag for more)
	#[arg(long = "variant")]
	pub variants: Vec<String>,
	/// Generate even when the output already exists
	#[arg(long)]
	pub force: bool,
}

impl VariantArgs {
	fn variants(&self) -> Option<Vec<String>> {
		(!self.variants.is_empty()).then(|| self.variants.clone())
	}
}

#[derive(Args, Debug)]
pub struct ThumbnailsArgs {
	#[arg(required = true)]
	pub paths: Vec<PathBuf>,
	/// Longest side in pixels
	#[arg(long, default_value_t = 256)]
	pub size: u32,
	/// Quality, 1 to 100 [default: the setting of the library]
	#[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
	pub quality: Option<u8>,
	/// Generate even when the output already exists
	#[arg(long)]
	pub force: bool,
}

impl From<ThumbnailsArgs> for ThumbnailInput {
	fn from(args: ThumbnailsArgs) -> Self {
		Self {
			paths: args.paths.into_iter().map(plain_path).collect(),
			size: args.size,
			quality: args.quality,
			force: args.force,
		}
	}
}

#[derive(Args, Debug)]
pub struct ProxyArgs {
	/// Path to an indexed video, or its file ID
	pub file: String,
	/// Resolution: scrubbing, ultra_low, quick or editing
	#[arg(long)]
	pub resolution: Option<String>,
	#[arg(long)]
	pub force: bool,
	/// Use the GPU encoder when one is available
	#[arg(long)]
	pub hardware_accel: Option<bool>,
}

#[derive(Args, Debug)]
pub struct OcrArgs {
	/// Path to an indexed image, or its file ID
	pub file: String,
	/// Languages to read, such as eng or por (repeat the flag for more)
	#[arg(long = "language")]
	pub languages: Vec<String>,
	#[arg(long)]
	pub force: bool,
}

#[derive(Args, Debug)]
pub struct TranscribeArgs {
	/// Path to an indexed audio or video file, or its file ID
	pub file: String,
	/// Whisper model: tiny, base, small, medium or large
	#[arg(long)]
	pub model: Option<String>,
	/// Spoken language code; detected when left out
	#[arg(long)]
	pub language: Option<String>,
}

#[derive(Args, Debug)]
pub struct SplatArgs {
	/// Path to an indexed image, or its file ID
	pub file: String,
	/// Model checkpoint; downloaded on first use when left out
	#[arg(long)]
	pub model_path: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum ModelsCmd {
	/// List the speech-to-text models and which ones are downloaded
	List,
	/// Download a model: tiny, base, small, medium or large
	Download { model: String },
	/// Delete a downloaded model
	Delete { model: String },
}

pub async fn run(ctx: &Context, cmd: MediaCmd) -> Result<()> {
	match cmd {
		MediaCmd::Thumbnail(args) => {
			let input = RegenerateThumbnailInput {
				entry_uuid: resolve_entry(ctx, &args.file).await?,
				variants: args.variants(),
				force: args.force,
			};
			let out: RegenerateThumbnailOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &RegenerateThumbnailOutput| {
				println!(
					"Generated {} thumbnail(s): {}",
					o.generated_count,
					o.variants.join(", ")
				);
			});
		}
		MediaCmd::Thumbnails(args) => {
			let receipt: JobReceipt = execute_action!(ctx, ThumbnailInput::from(args));
			print_output!(ctx, &receipt, print_job);
		}
		MediaCmd::Thumbstrip(args) => {
			let input = GenerateThumbstripInput {
				entry_uuid: resolve_entry(ctx, &args.file).await?,
				variants: args.variants(),
				force: args.force,
			};
			let out: GenerateThumbstripOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &GenerateThumbstripOutput| {
				println!(
					"Generated {} thumbstrip(s): {}",
					o.generated_count,
					o.variants.join(", ")
				);
			});
		}
		MediaCmd::Proxy(args) => {
			let input = GenerateProxyInput {
				entry_uuid: resolve_entry(ctx, &args.file).await?,
				resolution: args.resolution,
				force: args.force,
				use_hardware_accel: args.hardware_accel,
			};
			let out: GenerateProxyOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &GenerateProxyOutput| {
				println!(
					"Generated {} proxy file(s) in {} s: {}",
					o.generated_count,
					o.encoding_time_secs,
					o.variants.join(", ")
				);
			});
		}
		MediaCmd::Ocr(args) => {
			let input = ExtractTextInput {
				entry_uuid: resolve_entry(ctx, &args.file).await?,
				languages: (!args.languages.is_empty()).then_some(args.languages),
				force: args.force,
			};
			let out: ExtractTextOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &ExtractTextOutput| {
				println!("Reading text, job {}", o.job_id);
			});
		}
		MediaCmd::Transcribe(args) => {
			let input = TranscribeAudioInput {
				entry_uuid: resolve_entry(ctx, &args.file).await?,
				model: args.model,
				language: args.language,
			};
			let out: TranscribeAudioOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &TranscribeAudioOutput| {
				println!("Transcribing, job {}", o.job_id);
			});
		}
		MediaCmd::Splat(args) => {
			let input = GenerateSplatInput {
				entry_uuid: resolve_entry(ctx, &args.file).await?,
				model_path: args
					.model_path
					.map(|path| shell_path(path.as_ref()).display().to_string()),
			};
			let out: GenerateSplatOutput = execute_action!(ctx, input);
			print_output!(ctx, &out, |o: &GenerateSplatOutput| {
				println!("Building splat, job {}", o.job_id);
			});
		}
		MediaCmd::Models(cmd) => run_models(ctx, cmd).await?,
	}
	Ok(())
}

async fn run_models(ctx: &Context, cmd: ModelsCmd) -> Result<()> {
	match cmd {
		ModelsCmd::List => {
			let out: ListWhisperModelsOutput = execute_core_query!(ctx, ListWhisperModelsInput {});
			print_output!(ctx, &out, |o: &ListWhisperModelsOutput| {
				for model in &o.models {
					println!(
						"{:<8} {:>6} MB  {}",
						model.id,
						model.size_bytes / 1_000_000,
						if model.downloaded { "downloaded" } else { "" }
					);
				}
				println!("{} MB downloaded", o.total_downloaded_size / 1_000_000);
			});
		}
		ModelsCmd::Download { model } => {
			let out: DownloadWhisperModelOutput =
				execute_core_action!(ctx, DownloadWhisperModelInput { model });
			print_output!(ctx, &out, |o: &DownloadWhisperModelOutput| {
				println!("Downloading, job {}", o.job_id);
			});
		}
		ModelsCmd::Delete { model } => {
			let out: DeleteWhisperModelOutput =
				execute_core_action!(ctx, DeleteWhisperModelInput { model });
			print_output!(ctx, &out, |o: &DeleteWhisperModelOutput| {
				println!(
					"{}",
					if o.deleted {
						"Deleted"
					} else {
						"Not downloaded"
					}
				);
			});
		}
	}
	Ok(())
}

fn print_job(r: &JobReceipt) {
	println!("Started {}, job {}", r.job_name, r.id);
}

#[cfg(test)]
mod tests {
	use super::*;
	use clap::Parser;

	#[derive(Parser)]
	struct Cli {
		#[command(subcommand)]
		cmd: MediaCmd,
	}

	fn parse(args: &[&str]) -> Result<MediaCmd, clap::Error> {
		let mut argv = vec!["media"];
		argv.extend_from_slice(args);
		Cli::try_parse_from(argv).map(|c| c.cmd)
	}

	#[test]
	fn variants_are_optional_and_repeatable() {
		let Ok(MediaCmd::Thumbnail(args)) = parse(&["thumbnail", "f"]) else {
			panic!("thumbnail did not parse");
		};
		assert!(args.variants().is_none());
		let Ok(MediaCmd::Thumbstrip(args)) = parse(&[
			"thumbstrip",
			"f",
			"--variant",
			"a",
			"--variant",
			"b",
			"--force",
		]) else {
			panic!("thumbstrip did not parse");
		};
		assert_eq!(args.variants().unwrap(), ["a", "b"]);
		assert!(args.force);
	}

	#[test]
	fn batch_thumbnails_take_absolute_paths_and_check_quality() {
		let Ok(MediaCmd::Thumbnails(args)) = parse(&["thumbnails", "x.jpg"]) else {
			panic!("thumbnails did not parse");
		};
		let input = ThumbnailInput::from(args);
		assert!(input.paths[0].is_absolute());
		assert_eq!((input.size, input.quality), (256, None));
		assert!(!input.force);
		let Ok(MediaCmd::Thumbnails(args)) =
			parse(&["thumbnails", "x.jpg", "--quality", "40", "--force"])
		else {
			panic!("thumbnails did not parse");
		};
		let input = ThumbnailInput::from(args);
		assert_eq!((input.quality, input.force), (Some(40), true));
		assert!(parse(&["thumbnails", "x", "--quality", "0"]).is_err());
		assert!(parse(&["thumbnails"]).is_err());
	}

	#[test]
	fn models_subcommands_need_a_model_name() {
		assert!(matches!(
			parse(&["models", "list"]),
			Ok(MediaCmd::Models(ModelsCmd::List))
		));
		assert!(parse(&["models", "download"]).is_err());
		assert!(matches!(
			parse(&["models", "delete", "base"]),
			Ok(MediaCmd::Models(ModelsCmd::Delete { model })) if model == "base"
		));
	}
}
