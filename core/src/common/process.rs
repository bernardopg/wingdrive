//! # Child processes without a console window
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
