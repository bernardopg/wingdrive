//! Proxy generation engine using FFmpeg command wrapper

use super::{
	error::{ProxyError, ProxyResult},
	hardware::{detect_hardware_accel, HardwareAccel},
	ProxyVariantConfig,
};
use serde::{Deserialize, Serialize};
use std::{
	ffi::OsString,
	path::Path,
	process::Stdio,
	time::{Duration, Instant},
};
use tokio::{
	io::{AsyncBufReadExt, BufReader},
	process::Command,
};
use tracing::{debug, info, warn};

/// Information about a generated proxy
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyInfo {
	pub size_bytes: u64,
	pub encoding_time_secs: u64,
	pub average_speed_multiplier: f32,
}

/// Progress information during proxy generation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyProgress {
	pub frame: u32,
	pub fps: f32,
	pub speed_multiplier: f32,
	pub time_secs: f32,
	pub percent: f32,
}

/// Proxy generator using FFmpeg
pub struct ProxyGenerator {
	config: ProxyVariantConfig,
	preset: String,
	use_hardware_accel: bool,
	hardware_accel: Option<HardwareAccel>,
}

impl ProxyGenerator {
	/// Create a new proxy generator
	pub fn new(config: ProxyVariantConfig, preset: String, use_hardware_accel: bool) -> Self {
		let hardware_accel = if use_hardware_accel {
			detect_hardware_accel()
		} else {
			None
		};

		if let Some(ref hw) = hardware_accel {
			info!("Using hardware acceleration: {:?}", hw);
		} else {
			info!("Using software encoding (libx264)");
		}

		Self {
			config,
			preset,
			use_hardware_accel,
			hardware_accel,
		}
	}

	/// Generate a proxy video
	pub async fn generate(
		&self,
		input: impl AsRef<Path>,
		output: impl AsRef<Path>,
	) -> ProxyResult<ProxyInfo> {
		let input = input.as_ref();
		let output = output.as_ref();

		debug!(
			"Generating {} proxy: {} -> {}",
			self.config.resolution.as_str(),
			input.display(),
			output.display()
		);

		let (Some(parent), Some(file_name)) = (output.parent(), output.file_name()) else {
			return Err(ProxyError::other("The proxy path has no folder"));
		};
		tokio::fs::create_dir_all(parent).await?;

		// Encoding takes minutes, and any file at the final path counts as a finished
		// proxy: clients cache it for a year. Encode beside it and move it at the end.
		// The scratch folder deletes itself when the encode fails or is cancelled.
		let scratch = tempfile::Builder::new()
			.prefix(".encoding-")
			.tempdir_in(parent)?;
		let encoded = scratch.path().join(file_name);

		// Build FFmpeg command
		let args = self.build_ffmpeg_args(input, &encoded)?;

		// Spawn FFmpeg process
		let mut cmd = Command::new("ffmpeg");
		crate::common::process::hide_console_window_async(&mut cmd);
		cmd.args(args)
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::piped())
			// Otherwise a cancelled proxy keeps encoding, with the source file open.
			.kill_on_drop(true);

		debug!("Executing FFmpeg command: {:?}", cmd);

		let mut child = cmd.spawn().map_err(|e| ProxyError::FFmpegNotFound)?;

		let start_time = Instant::now();
		let mut last_speed = 0.0f32;

		// Monitor progress from stderr
		if let Some(stderr) = child.stderr.take() {
			let reader = BufReader::new(stderr);
			let mut lines = reader.lines();

			while let Ok(Some(line)) = lines.next_line().await {
				if let Some(speed) = self.parse_speed_from_line(&line) {
					last_speed = speed;
					debug!("Encoding speed: {:.1}× realtime", speed);
				}
			}
		}

		// Wait for completion
		let status = child
			.wait()
			.await
			.map_err(|e| ProxyError::Other(format!("Failed to wait for ffmpeg: {}", e)))?;

		if !status.success() {
			let code = status.code().unwrap_or(-1);
			return Err(ProxyError::FFmpegProcessFailed(code));
		}

		tokio::fs::rename(&encoded, output).await?;
		let encoding_time = start_time.elapsed();

		// Get output file size
		let metadata = tokio::fs::metadata(output).await?;
		let size_bytes = metadata.len();

		info!(
			"✓ Generated proxy: {} MB in {:.1}s ({:.1}× realtime)",
			size_bytes / (1024 * 1024),
			encoding_time.as_secs_f32(),
			last_speed
		);

		Ok(ProxyInfo {
			size_bytes,
			encoding_time_secs: encoding_time.as_secs(),
			average_speed_multiplier: last_speed,
		})
	}

	/// Build FFmpeg command arguments safely
	fn build_ffmpeg_args(&self, input: &Path, output: &Path) -> ProxyResult<Vec<OsString>> {
		let mut args = Vec::new();

		// Overwrite output file without prompting
		args.push(OsString::from("-y"));

		// Input file
		args.push(OsString::from("-i"));
		args.push(input.as_os_str().to_owned());

		// Build video filter
		let mut vf_parts = Vec::new();

		// Scale to target resolution
		vf_parts.push(format!("scale=-2:{}", self.config.resolution.height()));

		// Add framerate reduction if needed
		if let Some(fps) = self.config.resolution.framerate() {
			vf_parts.push(format!("fps={}", fps));
		}

		let vf = vf_parts.join(",");
		args.push(OsString::from("-vf"));
		args.push(OsString::from(vf));

		// Video codec settings
		if let Some(hw) = &self.hardware_accel {
			// Hardware acceleration
			args.push(OsString::from("-c:v"));
			args.push(OsString::from(hw.encoder_name()));

			// Add hardware-specific preset if supported
			if let Some(preset) = hw.preset() {
				args.push(OsString::from("-preset"));
				args.push(OsString::from(preset));
			}

			// Add extra hardware-specific args
			for arg in hw.extra_args() {
				args.push(OsString::from(arg));
			}

			// Use bitrate mode for hardware encoders (not CRF)
			let target_bitrate = self.calculate_target_bitrate();
			args.push(OsString::from("-b:v"));
			args.push(OsString::from(format!("{}k", target_bitrate)));
		} else {
			// Software encoding (libx264)
			args.push(OsString::from("-c:v"));
			args.push(OsString::from("libx264"));

			args.push(OsString::from("-preset"));
			args.push(OsString::from(&self.preset));

			// CRF mode for software
			args.push(OsString::from("-crf"));
			args.push(OsString::from(self.config.resolution.crf().to_string()));
		}

		// Audio codec settings
		args.push(OsString::from("-c:a"));
		args.push(OsString::from("aac"));
		args.push(OsString::from("-b:a"));
		args.push(OsString::from(format!(
			"{}k",
			self.config.resolution.audio_bitrate()
		)));
		args.push(OsString::from("-ar"));
		args.push(OsString::from(
			self.config.resolution.audio_sample_rate().to_string(),
		));

		// Optimize for streaming (moov atom at start)
		args.push(OsString::from("-movflags"));
		args.push(OsString::from("+faststart"));

		// Output file
		args.push(output.as_os_str().to_owned());

		Ok(args)
	}

	/// Calculate target bitrate for hardware encoders
	fn calculate_target_bitrate(&self) -> u32 {
		// Approximate bitrate based on resolution
		match self.config.resolution.height() {
			180 => 300, // kbps
			240 => 500,
			480 => 1000,
			720 => 2000,
			1080 => 4000,
			_ => 2000,
		}
	}

	/// Parse encoding speed from FFmpeg output line
	fn parse_speed_from_line(&self, line: &str) -> Option<f32> {
		// FFmpeg progress format: "... speed=51.2x ..."
		if let Some(speed_idx) = line.find("speed=") {
			let speed_str = &line[speed_idx + 6..];
			if let Some(x_idx) = speed_str.find('x') {
				let speed_num = &speed_str[..x_idx];
				return speed_num.trim().parse::<f32>().ok();
			}
		}
		None
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::ops::media::proxy::ProxyResolution;

	#[test]
	fn test_speed_parsing() {
		let gen = ProxyGenerator::new(
			ProxyVariantConfig::new(super::super::ProxyResolution::Quick),
			"veryfast".to_string(),
			false,
		);

		let line = "frame= 1234 fps=42 q=28.0 size= 1024kB time=00:00:10.00 bitrate= 839.7kbits/s speed=51.2x";
		assert_eq!(gen.parse_speed_from_line(line), Some(51.2));

		let line2 = "frame=  100 fps=99 speed= 155x";
		assert_eq!(gen.parse_speed_from_line(line2), Some(155.0));
	}

	#[test]
	fn test_bitrate_calculation() {
		let gen = ProxyGenerator::new(
			ProxyVariantConfig::new(super::super::ProxyResolution::Quick),
			"veryfast".to_string(),
			false,
		);

		assert_eq!(gen.calculate_target_bitrate(), 1000); // 480p
	}

	fn args_of(gen: &ProxyGenerator) -> Vec<String> {
		gen.build_ffmpeg_args(Path::new("/in/clip.mov"), Path::new("/out/proxy.mp4"))
			.unwrap()
			.into_iter()
			.map(|arg| arg.to_string_lossy().into_owned())
			.collect()
	}

	#[test]
	fn software_encoding_uses_crf_and_reduces_the_scrubbing_framerate() {
		let gen = ProxyGenerator::new(
			ProxyVariantConfig::new(ProxyResolution::Scrubbing),
			"ultrafast".to_string(),
			false,
		);
		assert_eq!(
			args_of(&gen),
			[
				"-y",
				"-i",
				"/in/clip.mov",
				"-vf",
				"scale=-2:180,fps=15",
				"-c:v",
				"libx264",
				"-preset",
				"ultrafast",
				"-crf",
				"33",
				"-c:a",
				"aac",
				"-b:a",
				"32k",
				"-ar",
				"22050",
				"-movflags",
				"+faststart",
				"/out/proxy.mp4",
			]
		);
		assert_eq!(gen.calculate_target_bitrate(), 300);
		assert_eq!(gen.parse_speed_from_line("frame=1 fps=0.0 q=0.0"), None);
		assert_eq!(gen.parse_speed_from_line("speed=N/A"), None);
	}

	#[test]
	fn hardware_encoding_uses_the_encoder_preset_and_a_bitrate() {
		for (hardware, resolution, expected) in [
			(
				HardwareAccel::NVENC,
				ProxyResolution::Editing,
				vec![
					"-c:v",
					"h264_nvenc",
					"-preset",
					"fast",
					"-rc",
					"vbr",
					"-b:v",
					"2000k",
				],
			),
			(
				HardwareAccel::QuickSync,
				ProxyResolution::UltraLow,
				vec![
					"-c:v",
					"h264_qsv",
					"-preset",
					"fast",
					"-look_ahead",
					"0",
					"-b:v",
					"500k",
				],
			),
			(
				HardwareAccel::VAAPI,
				ProxyResolution::Quick,
				vec!["-c:v", "h264_vaapi", "-b:v", "1000k"],
			),
			(
				HardwareAccel::VideoToolbox,
				ProxyResolution::Scrubbing,
				vec!["-c:v", "h264_videotoolbox", "-b:v", "300k"],
			),
			(
				HardwareAccel::AMF,
				ProxyResolution::Editing,
				vec!["-c:v", "h264_amf", "-preset", "fast", "-b:v", "2000k"],
			),
		] {
			let mut gen =
				ProxyGenerator::new(ProxyVariantConfig::new(resolution), "medium".into(), false);
			gen.hardware_accel = Some(hardware);
			let args = args_of(&gen);
			let start = args.iter().position(|arg| arg == "-c:v").unwrap();
			assert_eq!(
				args[start..start + expected.len()],
				expected[..],
				"{hardware:?}"
			);
			assert!(!args.contains(&"-crf".to_string()));
		}
	}

	#[tokio::test]
	async fn a_missing_input_fails_without_writing_a_proxy() {
		let dir = tempfile::tempdir().unwrap();
		let output = dir.path().join("nested/proxy.mp4");
		let gen = ProxyGenerator::new(
			ProxyVariantConfig::new(ProxyResolution::Scrubbing),
			"ultrafast".into(),
			false,
		);
		let error = gen
			.generate(dir.path().join("missing.mov"), &output)
			.await
			.unwrap_err();
		assert!(
			matches!(
				error,
				ProxyError::FFmpegProcessFailed(_) | ProxyError::FFmpegNotFound
			),
			"{error}"
		);
		// The output folder is prepared before the encoder runs.
		assert!(output.parent().unwrap().is_dir());
		assert!(!output.exists());
	}

	#[tokio::test]
	async fn a_short_clip_becomes_a_scrubbing_proxy_when_ffmpeg_is_installed() {
		let dir = tempfile::tempdir().unwrap();
		let input = dir.path().join("clip.mp4");
		let made = tokio::process::Command::new("ffmpeg")
			.args([
				"-hide_banner",
				"-loglevel",
				"error",
				"-y",
				"-f",
				"lavfi",
				"-i",
			])
			.arg("testsrc=size=96x64:rate=10:duration=1")
			.args(["-pix_fmt", "yuv420p"])
			.arg(&input)
			.status()
			.await;
		if !matches!(made, Ok(status) if status.success()) {
			// No ffmpeg on this machine: the failure path is covered above.
			return;
		}
		let output = dir.path().join("proxy.mp4");
		let gen = ProxyGenerator::new(
			ProxyVariantConfig::new(ProxyResolution::Scrubbing),
			"ultrafast".into(),
			false,
		);
		let info = gen.generate(&input, &output).await.unwrap();
		assert_eq!(info.size_bytes, std::fs::metadata(&output).unwrap().len());
		assert!(info.size_bytes > 0);
	}

	/// Cancelling a job drops the future that encodes the proxy. The encoder must go
	/// with it, and nothing may sit at the final path before the encode ends.
	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn a_cancelled_proxy_stops_the_encoder_and_leaves_nothing_behind() {
		use std::io::Write;

		let dir = tempfile::tempdir().unwrap();
		let clip = dir.path().join("clip.ts");
		let made = tokio::process::Command::new("ffmpeg")
			.args(["-loglevel", "error", "-f", "lavfi", "-i"])
			.arg("testsrc=size=320x240:rate=30:duration=20")
			.args(["-pix_fmt", "yuv420p", "-f", "mpegts"])
			.arg(&clip)
			.status()
			.await;
		if !matches!(made, Ok(status) if status.success()) {
			// No ffmpeg on this machine: there is no encoder to stop.
			return;
		}
		let clip = std::fs::read(clip).unwrap();

		// The source is a pipe that never ends, so the encoder stays busy.
		let source = dir.path().join("endless.ts");
		assert!(std::process::Command::new("mkfifo")
			.arg(&source)
			.status()
			.unwrap()
			.success());
		let folder = dir.path().join("proxies");
		let output = folder.join("scrubbing.mp4");
		let encoders = || {
			std::fs::read_dir("/proc")
				.unwrap()
				.flatten()
				.filter_map(|process| std::fs::read(process.path().join("cmdline")).ok())
				.filter(|cmdline| {
					String::from_utf8_lossy(cmdline).contains(source.to_str().unwrap())
				})
				.count()
		};
		let scratch_file = || {
			let scratch = std::fs::read_dir(&folder).ok()?.flatten().next()?.path();
			std::fs::read_dir(scratch).ok()?.flatten().next()
		};

		let (task_source, task_output) = (source.clone(), output.clone());
		let encode = tokio::spawn(async move {
			ProxyGenerator::new(
				ProxyVariantConfig::new(ProxyResolution::Scrubbing),
				"ultrafast".into(),
				false,
			)
			.generate(task_source, task_output)
			.await
		});
		let pipe_path = source.clone();
		let pipe = tokio::task::spawn_blocking(move || {
			let mut pipe = std::fs::OpenOptions::new()
				.write(true)
				.open(pipe_path)
				.unwrap();
			pipe.write_all(&clip).unwrap();
			pipe
		})
		.await
		.unwrap();
		tokio::time::timeout(Duration::from_secs(30), async {
			while scratch_file().is_none() && !output.exists() {
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		})
		.await
		.expect("the encoder never wrote its output");
		assert!(!output.exists(), "a partial proxy is visible");
		assert_eq!(encoders(), 1);

		encode.abort();
		assert!(encode.await.unwrap_err().is_cancelled());
		tokio::time::timeout(Duration::from_secs(10), async {
			while encoders() > 0 {
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		})
		.await
		.expect("the encoder outlived the cancelled proxy");
		drop(pipe);
		assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
	}
}
