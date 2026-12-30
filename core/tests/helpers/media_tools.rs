//! Stand-ins for the `sharp` and `ffmpeg` programs that make splats and proxies.
//!
//! Each one writes the first half of its file, waits while the test holds it, and then
//! writes the second half, so a test can look at or interrupt a generation in the middle.

use std::{
	ffi::OsString,
	os::unix::fs::PermissionsExt,
	path::{Path, PathBuf},
	time::Duration,
};

const FIRST_HALF: &str = "first half";
const SECOND_HALF: &str = "second half";

/// The first bytes of an MP4 file: enough for type detection, not for decoding.
pub const MP4_HEADER: &[u8] =
	b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2\x00\x00\x00\x08mdat";

pub struct MediaTools {
	dir: tempfile::TempDir,
}

impl MediaTools {
	pub fn new() -> std::io::Result<Self> {
		let tools = Self {
			dir: tempfile::tempdir()?,
		};
		// `sharp predict -i <image> -o <folder>` names the file after the image.
		tools.write(
			"sharp",
			"[ \"$1\" = --help ] && exit 0\nname=$(basename \"$3\")\nout=\"$5/${name%.*}.ply\"",
		)?;
		// `ffmpeg ... -c:v <encoder> ... <output>`, where a check writes to `-`, and
		// `ffmpeg -encoders` to see what it was built with.
		let dir = tools.dir.path().display();
		tools.write(
			"ffmpeg",
			&format!(
				r#"case "$*" in *-encoders*)
	echo list >> '{dir}/checks'
	cat '{dir}/listed' 2> /dev/null
	exit 0 ;;
esac
for arg; do [ "$out" = -c:v ] && encoder=$arg; out=$arg; done
if [ "$out" = - ]; then echo "$encoder" >> '{dir}/checks'; else echo "$encoder" >> '{dir}/encoders'; fi
if [ "$encoder" != libx264 ]; then
	grep -qx "$encoder" '{dir}/hardware' || {{ echo 'Operation not permitted' >&2; exit 1; }}
	[ "$out" = - ] && exit 0
	[ -e '{dir}/lose_hardware' ] && {{ : > '{dir}/hardware'; echo '{FIRST_HALF}' > "$out"; exit 3; }}
fi"#
			),
		)?;
		Ok(tools)
	}

	fn write(&self, name: &str, find_output: &str) -> std::io::Result<()> {
		let dir = self.dir.path().display();
		let script = format!(
			"#!/bin/sh\n{find_output}\n\
			 echo run >> '{dir}/{name}.runs'\n\
			 if [ -e '{dir}/stubborn' ]; then\n\
			 trap '' TERM\n\
			 sleep 60 > /dev/null 2>&1 &\n\
			 echo \"$$ $!\" > '{dir}/{name}.pids'\n\
			 fi\n\
			 echo '{FIRST_HALF}' > \"$out\"\n\
			 i=0\n\
			 while [ -e '{dir}/hold' ] && [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done\n\
			 [ -e '{dir}/fail' ] && exit 3\n\
			 echo '{SECOND_HALF}' >> \"$out\"\n"
		);
		let path = self.dir.path().join(name);
		std::fs::write(&path, script)?;
		std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
	}

	/// A search path where these programs come first.
	pub fn search_path(&self) -> OsString {
		let mut dirs = vec![self.dir.path().to_path_buf()];
		dirs.extend(std::env::split_paths(
			&std::env::var_os("PATH").unwrap_or_default(),
		));
		std::env::join_paths(dirs).unwrap()
	}

	fn set(&self, flag: &str, on: bool) {
		let path = self.dir.path().join(flag);
		if on {
			std::fs::write(path, "").unwrap();
		} else {
			let _ = std::fs::remove_file(path);
		}
	}

	/// While held, every program stops after the first half of its file.
	pub fn hold(&self, on: bool) {
		self.set("hold", on);
	}

	pub fn fail(&self, on: bool) {
		self.set("fail", on);
	}

	/// Makes FFmpeg list `listed`, on a computer that has the hardware of `working` only.
	pub fn hardware(&self, listed: &[&str], working: &[&str]) {
		let list = listed.iter().map(|name| format!(" V....D {name} H.264\n"));
		let write = |name: &str, text| std::fs::write(self.dir.path().join(name), text).unwrap();
		write("listed", list.collect::<String>());
		write("hardware", working.join("\n"));
	}

	/// The hardware fails in the middle of the next video, and does not work from then on.
	pub fn lose_hardware(&self) {
		self.set("lose_hardware", true);
	}

	/// What FFmpeg was asked to find out the encoder: `list`, or the encoder that was tried.
	pub fn checks(&self) -> Vec<String> {
		self.lines("checks")
	}

	/// The encoder of each video, in order.
	pub fn encoders(&self) -> Vec<String> {
		self.lines("encoders")
	}

	fn lines(&self, name: &str) -> Vec<String> {
		std::fs::read_to_string(self.dir.path().join(name))
			.unwrap_or_default()
			.lines()
			.map(str::to_owned)
			.collect()
	}

	/// A stubborn program ignores SIGTERM and starts a program of its own. Neither ends by
	/// itself while a test holds the first one.
	pub fn stubborn(&self, on: bool) {
		self.set("stubborn", on);
	}

	/// The stubborn program and the one it started, when they still run.
	pub fn stubborn_processes(&self, name: &str) -> Vec<u32> {
		std::fs::read_to_string(self.dir.path().join(format!("{name}.pids")))
			.unwrap_or_default()
			.split_whitespace()
			.map(|pid| pid.parse().unwrap())
			.filter(|pid| is_running(*pid))
			.collect()
	}

	/// How often a program made a file.
	pub fn runs(&self, name: &str) -> usize {
		std::fs::read_to_string(self.dir.path().join(format!("{name}.runs")))
			.map_or(0, |runs| runs.lines().count())
	}
}

/// Whether a process runs. One that ended and that nobody collected yet does not.
pub fn is_running(pid: u32) -> bool {
	std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
		let state = stat.rsplit_once(") ").map(|(_, rest)| rest.chars().next());
		!matches!(state, Some(Some('Z' | 'X')))
	})
}

/// Whether a program wrote its whole file.
pub fn is_whole(path: &Path) -> bool {
	std::fs::read_to_string(path).is_ok_and(|text| text == format!("{FIRST_HALF}\n{SECOND_HALF}\n"))
}

/// Every file below these folders that a program started and did not finish.
pub fn partial_files(folders: &[&Path]) -> Vec<PathBuf> {
	files_below(folders)
		.into_iter()
		.filter(|path| {
			std::fs::read_to_string(path).is_ok_and(|text| text == format!("{FIRST_HALF}\n"))
		})
		.collect()
}

pub fn files_below(folders: &[&Path]) -> Vec<PathBuf> {
	let mut pending: Vec<PathBuf> = folders.iter().map(|path| path.to_path_buf()).collect();
	let mut files = Vec::new();
	while let Some(folder) = pending.pop() {
		for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
			match entry.file_type() {
				Ok(kind) if kind.is_dir() => pending.push(entry.path()),
				Ok(kind) if kind.is_file() => files.push(entry.path()),
				_ => {}
			}
		}
	}
	files
}

/// Waits for a condition, and fails the test instead of hanging it.
pub async fn eventually(what: &str, mut condition: impl AsyncFnMut() -> bool) {
	let waiting = async {
		while !condition().await {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	};
	if tokio::time::timeout(Duration::from_secs(60), waiting)
		.await
		.is_err()
	{
		panic!("timed out waiting until {what}");
	}
}
