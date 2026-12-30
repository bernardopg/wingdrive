//! # Hardware encoders
//!
//! FFmpeg lists every encoder that it was built with, also those of hardware that this device does
//! not have, and packages are built with all of them. An encoder that is on the list and does not
//! work would fail every proxy. So each candidate encodes a few frames, with the options of a real
//! proxy, before a video depends on it. That takes up to a second for each one, so the answer is
//! remembered until an encoder that worked fails with a video that the processor can encode.

use serde::{Deserialize, Serialize};
use std::{
	ffi::{OsStr, OsString},
	process::Stdio,
	time::Duration,
};
use tokio::{process::Command, sync::Mutex};
use tracing::{debug, info, warn};

use crate::common::process::hide_console_window_async;

/// A driver that hangs must not hold up a proxy that the processor can encode.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Supported hardware acceleration platforms
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub enum HardwareAccel {
	/// Apple VideoToolbox (macOS/iOS)
	VideoToolbox,
	/// NVIDIA NVENC
	NVENC,
	/// Intel QuickSync
	QuickSync,
	/// AMD AMF
	AMF,
	/// VA-API (Linux)
	VAAPI,
}

impl HardwareAccel {
	/// Get the FFmpeg encoder name for this acceleration platform
	pub fn encoder_name(&self) -> &'static str {
		match self {
			Self::VideoToolbox => "h264_videotoolbox",
			Self::NVENC => "h264_nvenc",
			Self::QuickSync => "h264_qsv",
			Self::AMF => "h264_amf",
			Self::VAAPI => "h264_vaapi",
		}
	}

	/// The options that make FFmpeg encode with this hardware at `kilobits` per second.
	pub(crate) fn encoder_args(&self, kilobits: u32) -> Vec<OsString> {
		let mut args = vec!["-c:v", self.encoder_name()];
		if let Some(preset) = self.preset() {
			args.extend(["-preset", preset]);
		}
		args.extend(self.extra_args());
		let mut args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
		// Hardware encoders take a bitrate where libx264 takes a quality.
		args.extend(["-b:v".into(), format!("{kilobits}k").into()]);
		args
	}

	/// Get recommended preset for this encoder
	pub fn preset(&self) -> Option<&'static str> {
		match self {
			Self::VideoToolbox => None, // VideoToolbox doesn't use presets
			Self::NVENC | Self::QuickSync | Self::AMF => Some("fast"),
			Self::VAAPI => None,
		}
	}

	/// Additional arguments for this encoder
	pub fn extra_args(&self) -> Vec<&'static str> {
		match self {
			Self::VideoToolbox => vec![],
			Self::NVENC => vec!["-rc", "vbr"],
			Self::QuickSync => vec!["-look_ahead", "0"],
			Self::AMF => vec![],
			Self::VAAPI => vec![],
		}
	}
}

/// The hardware encoders of this platform, the one to prefer first.
const CANDIDATES: &[HardwareAccel] = &[
	#[cfg(target_os = "macos")]
	HardwareAccel::VideoToolbox,
	HardwareAccel::NVENC,
	HardwareAccel::QuickSync,
	HardwareAccel::AMF,
	#[cfg(target_os = "linux")]
	HardwareAccel::VAAPI,
];

/// What is known about the hardware encoders of this device.
#[derive(Default)]
pub(crate) struct Encoders {
	/// `None` until a proxy asks, and again after the encoder that was found failed.
	found: Mutex<Option<Option<HardwareAccel>>>,
}

impl Encoders {
	/// The hardware encoder that works on this device, or `None` when the processor has to do it.
	///
	/// Proxies that ask at the same time wait for one check. Hardware that is added or repaired
	/// after a check that found nothing is used after a restart of the app.
	pub(crate) async fn working(&self) -> Option<HardwareAccel> {
		let mut found = self.found.lock().await;
		if let Some(known) = *found {
			return known;
		}
		match find_encoder(OsStr::new("ffmpeg")).await {
			Ok(encoder) => {
				*found = Some(encoder);
				encoder
			}
			// Without FFmpeg nothing was found out, so the next proxy looks again.
			Err(e) => {
				warn!("Cannot look for hardware encoders: {e}");
				None
			}
		}
	}

	/// Makes the next proxy look again, because `encoder` failed with a video that is not broken.
	pub(crate) async fn failed(&self, encoder: HardwareAccel) {
		let mut found = self.found.lock().await;
		if *found == Some(Some(encoder)) {
			*found = None;
		}
	}
}

async fn find_encoder(ffmpeg: &OsStr) -> std::io::Result<Option<HardwareAccel>> {
	let list = run(ffmpeg, &["-hide_banner", "-encoders"].map(OsString::from)).await?;
	let list = String::from_utf8_lossy(&list.stdout);
	for candidate in CANDIDATES {
		let name = candidate.encoder_name();
		if !list.split_whitespace().any(|word| word == name) {
			continue;
		}
		if encodes(ffmpeg, candidate).await {
			info!("Proxies are encoded with {name}");
			return Ok(Some(*candidate));
		}
	}
	info!("No hardware encoder works here. Proxies are encoded with libx264");
	Ok(None)
}

/// Whether `encoder` turns a few frames into video.
async fn encodes(ffmpeg: &OsStr, encoder: &HardwareAccel) -> bool {
	let mut args = [
		"-hide_banner",
		"-loglevel",
		"error",
		"-f",
		"lavfi",
		"-i",
		"color=size=320x180:rate=15:duration=0.4",
	]
	.map(OsString::from)
	.to_vec();
	args.extend(encoder.encoder_args(300));
	args.extend(["-f", "null", "-"].map(OsString::from));
	match run(ffmpeg, &args).await {
		Ok(output) if output.status.success() => true,
		Ok(output) => {
			let reason = String::from_utf8_lossy(&output.stderr);
			debug!("{} does not work here: {}", encoder.encoder_name(), reason);
			false
		}
		Err(e) => {
			debug!("{} does not work here: {e}", encoder.encoder_name());
			false
		}
	}
}

async fn run(ffmpeg: &OsStr, args: &[OsString]) -> std::io::Result<std::process::Output> {
	let mut command = Command::new(ffmpeg);
	hide_console_window_async(&mut command)
		.args(args)
		.stdin(Stdio::null())
		.kill_on_drop(true);
	tokio::time::timeout(PROBE_TIMEOUT, command.output()).await?
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_encoder_names() {
		assert_eq!(
			HardwareAccel::VideoToolbox.encoder_name(),
			"h264_videotoolbox"
		);
		assert_eq!(HardwareAccel::NVENC.encoder_name(), "h264_nvenc");
		assert_eq!(HardwareAccel::QuickSync.encoder_name(), "h264_qsv");
	}

	/// A stand-in for FFmpeg that was built with three encoders, on a machine where only the
	/// ones named in `working` find their hardware.
	#[cfg(unix)]
	fn ffmpeg(dir: &std::path::Path, working: &str) -> OsString {
		use std::os::unix::fs::PermissionsExt;

		let (written, program) = (dir.join("written"), dir.join("ffmpeg"));
		let script = format!(
			r#"#!/bin/sh
case "$*" in
	*-encoders*)
		echo " V....D libx264              H.264 encoder"
		echo " V....D h264_nvenc           NVIDIA NVENC H.264 encoder"
		echo " V....D h264_qsv             H.264 (Intel Quick Sync Video)"
		echo " V....D h264_amf_beta        something else"
		exit 0 ;;
esac
for encoder in {working}; do
	case " $* " in *" -c:v $encoder "*) exit 0 ;; esac
done
echo "Operation not permitted" >&2
exit 1
"#
		);
		std::fs::write(&written, script).unwrap();
		std::fs::set_permissions(&written, std::fs::Permissions::from_mode(0o755)).unwrap();
		// A child of another test can hold a file open that this process wrote, and Linux does
		// not run a file that is open for writing.
		let copied = std::process::Command::new("cp")
			.arg("-p")
			.args([&written, &program])
			.status()
			.unwrap();
		assert!(copied.success());
		program.into()
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn an_encoder_is_used_only_when_it_works_here() {
		for (working, expected) in [
			("h264_nvenc h264_qsv", Some(HardwareAccel::NVENC)),
			// FFmpeg lists NVENC first, but this machine has no such card.
			("h264_qsv", Some(HardwareAccel::QuickSync)),
			// This one works and is not on the list.
			("h264_amf", None),
			("libx264", None),
		] {
			let dir = tempfile::tempdir().unwrap();
			let ffmpeg = ffmpeg(dir.path(), working);
			let found = find_encoder(&ffmpeg).await.unwrap();
			assert_eq!(found, expected, "{working}");
		}
	}

	#[tokio::test]
	async fn without_ffmpeg_nothing_is_decided() {
		let dir = tempfile::tempdir().unwrap();
		let missing = dir.path().join("ffmpeg");
		assert!(find_encoder(missing.as_os_str()).await.is_err());
	}
}
