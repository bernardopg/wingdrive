//! # Child processes
//!
//! [`ChildGroup`] runs a program for a job, and takes it down with everything that it started
//! when nobody wants its result any more. The other helpers only keep console windows away.
//!
//! On Windows the daemon runs without a console (TAURI-019), and every console
//! program it starts (`git`, `ffmpeg`, `cmd`) would otherwise open a window of
//! its own on the user's desktop. Commands built here never do. Elsewhere this
//! changes nothing.
//!
//! ## Example
//! ```rust,ignore
//! let mut command = std::process::Command::new("git");
//! hide_console_window(&mut command);
//! ```

/// `CREATE_NO_WINDOW` from the Windows process creation flags.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Keeps a console program started by the daemon from opening a window.
pub fn hide_console_window(command: &mut std::process::Command) -> &mut std::process::Command {
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		command.creation_flags(CREATE_NO_WINDOW);
	}
	command
}

/// [`hide_console_window`] for Tokio commands.
pub fn hide_console_window_async(
	command: &mut tokio::process::Command,
) -> &mut tokio::process::Command {
	#[cfg(windows)]
	command.creation_flags(CREATE_NO_WINDOW);
	command
}

/// Stops programs started from now on from inheriting this program's standard handles.
///
/// Windows hands every inheritable handle of the parent to a child, not only the three
/// the child gets as its standard streams. A background daemon started by `wing start`
/// would keep the pipe a script reads `wing start` through, and the script would wait
/// for the daemon to exit. Elsewhere this does nothing: Unix closes what the child does
/// not use.
pub fn keep_standard_handles_from_children() {
	#[cfg(windows)]
	{
		use std::os::windows::io::AsRawHandle;
		use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};

		let handles = [
			std::io::stdin().as_raw_handle(),
			std::io::stdout().as_raw_handle(),
			std::io::stderr().as_raw_handle(),
		];
		for handle in handles {
			if handle.is_null() {
				continue;
			}
			// SAFETY: the handle belongs to this process and stays open; clearing a
			// flag on an invalid handle fails without side effects.
			unsafe {
				SetHandleInformation(handle as _, HANDLE_FLAG_INHERIT, 0);
			}
		}
	}
}

/// A child process that is gone, with every process that it started, when this is dropped.
///
/// For a program that works for a job. A cancelled job is dropped, and `kill_on_drop` of Tokio
/// alone would end the program and leave a helper of it running, with its files open. On Unix
/// the child leads a process group of its own and the whole group gets SIGKILL. Nobody is asked
/// to stop first, so use this only for programs whose unfinished output is thrown away.
///
/// Windows has no process groups. There only the child itself is ended, with
/// `TerminateProcess`. Its own children would need a job object, which nothing here uses yet.
///
/// A child that was waited for is over, and nothing is killed any more.
pub struct ChildGroup(tokio::process::Child);

impl ChildGroup {
	/// Starts `command` without a console window.
	pub fn spawn(command: &mut tokio::process::Command) -> std::io::Result<Self> {
		#[cfg(unix)]
		command.process_group(0);
		command.kill_on_drop(true);
		hide_console_window_async(command).spawn().map(Self)
	}

	/// Collects what the child writes to its piped standard error, and waits for its end.
	pub async fn wait_with_stderr(
		mut self,
	) -> std::io::Result<(std::process::ExitStatus, Vec<u8>)> {
		let mut text = Vec::new();
		if let Some(mut stderr) = self.stderr.take() {
			tokio::io::AsyncReadExt::read_to_end(&mut stderr, &mut text).await?;
		}
		Ok((self.wait().await?, text))
	}
}

impl std::ops::Deref for ChildGroup {
	type Target = tokio::process::Child;

	fn deref(&self) -> &Self::Target {
		&self.0
	}
}

impl std::ops::DerefMut for ChildGroup {
	fn deref_mut(&mut self) -> &mut Self::Target {
		&mut self.0
	}
}

impl Drop for ChildGroup {
	fn drop(&mut self) {
		// Without an ID the child was waited for, and its number can belong to someone else.
		#[cfg(unix)]
		if let Some(group) = self.0.id() {
			// SAFETY: sends a signal and touches no memory. The child is not waited for yet, so
			// its number still names its group.
			unsafe {
				libc::killpg(group as libc::pid_t, libc::SIGKILL);
			}
		}
	}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
	use std::{process::Stdio, time::Duration};

	use tokio::{
		io::{AsyncBufReadExt, BufReader},
		process::Command,
	};

	use super::*;

	/// A process that ended and that nobody collected yet does not run any more.
	fn is_running(pid: &str) -> bool {
		std::fs::read_to_string(format!("/proc/{pid}/stat"))
			.is_ok_and(|stat| !stat.contains(") Z ") && !stat.contains(") X "))
	}

	async fn both_ended(pids: &[String]) -> bool {
		tokio::time::timeout(Duration::from_secs(1), async {
			while pids.iter().any(|pid| is_running(pid)) {
				tokio::time::sleep(Duration::from_millis(5)).await;
			}
		})
		.await
		.is_ok()
	}

	#[tokio::test]
	async fn a_dropped_child_that_ignores_sigterm_ends_with_its_own_children() {
		let mut child = ChildGroup::spawn(
			Command::new("sh")
				.args(["-c", "trap '' TERM; sleep 60 & echo $$ $!; wait"])
				.stdout(Stdio::piped()),
		)
		.unwrap();
		let mut line = String::new();
		BufReader::new(child.stdout.take().unwrap())
			.read_line(&mut line)
			.await
			.unwrap();
		let pids: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
		assert_eq!(pids.len(), 2);
		// SAFETY: sends a signal and touches no memory.
		unsafe { libc::kill(pids[0].parse().unwrap(), libc::SIGTERM) };
		assert!(pids.iter().all(|pid| is_running(pid)));

		drop(child);
		assert!(both_ended(&pids).await, "{pids:?} outlived the group");
	}

	#[tokio::test]
	async fn a_child_that_ended_reports_its_status_and_errors() {
		let child = ChildGroup::spawn(
			Command::new("sh")
				.args(["-c", "echo out of paper >&2; exit 3"])
				.stderr(Stdio::piped()),
		)
		.unwrap();
		let (status, errors) = child.wait_with_stderr().await.unwrap();
		assert_eq!(status.code(), Some(3));
		assert_eq!(errors, b"out of paper\n");
	}
}
