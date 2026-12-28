//! # Output that ends quietly
//!
//! The standard `println!` panics when stdout cannot be written, so `wing location list | head -1`
//! ended with a panic and, in builds that abort, a core dump. The macros here take its place in the
//! whole crate, which is why `main.rs` declares this module before the others.
//!
//! A closed pipe is not an error: the reader has what it wanted. The command stops at once, because
//! commands such as `wing events monitor` never end by themselves, and says so only with its exit
//! code. Every other failure, such as a full disk, is an error with a message.

use std::{
	fmt,
	io::{self, Write},
};

use crate::util::exit::{self, Ending};

/// 128 plus the number of `SIGPIPE`: what a shell reports for `ls | head`. It is not 0 because the
/// command may have stopped before its work was done.
pub const PIPE_CLOSED: u8 = 141;

// The test harness captures only the standard macros.
#[cfg(not(test))]
macro_rules! print {
	($($arg:tt)*) => { $crate::stdio::print(format_args!($($arg)*)) };
}

#[cfg(not(test))]
macro_rules! println {
	() => { $crate::stdio::print(format_args!("\n")) };
	($($arg:tt)*) => {
		$crate::stdio::print(format_args!("{}\n", format_args!($($arg)*)))
	};
}

/// Nobody is left to tell when stderr is closed, and the exit code still says how it ended.
#[cfg(not(test))]
macro_rules! eprintln {
	() => { $crate::stdio::print_error(format_args!("\n")) };
	($($arg:tt)*) => {
		$crate::stdio::print_error(format_args!("{}\n", format_args!($($arg)*)))
	};
}

/// Writes to stdout, or ends the process.
pub fn print(text: fmt::Arguments<'_>) {
	end_unless(write(text));
}

/// Shows what `print!` left without a newline, or ends the process.
pub fn flush() {
	end_unless(io::stdout().flush().map_err(ending));
}

/// Writes to stdout, for a command that has to clean up before it ends.
pub fn write(text: fmt::Arguments<'_>) -> Result<(), Ending> {
	io::stdout().write_fmt(text).map_err(ending)
}

pub fn print_error(text: fmt::Arguments<'_>) {
	let _ = io::stderr().write_fmt(text);
}

fn end_unless(written: Result<(), Ending>) {
	if let Err(ending) = written {
		let code = ending.code;
		exit::report(&ending.into());
		std::process::exit(code.into());
	}
}

fn ending(error: io::Error) -> Ending {
	if error.kind() == io::ErrorKind::BrokenPipe {
		Ending {
			code: PIPE_CLOSED,
			message: String::new(),
		}
	} else {
		Ending {
			code: 1,
			message: format!("Error: cannot write the output: {error}"),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_a_closed_pipe_ends_without_a_message() {
		let closed = ending(io::ErrorKind::BrokenPipe.into());
		assert_eq!((closed.code, closed.message.as_str()), (PIPE_CLOSED, ""));

		let full = ending(io::ErrorKind::StorageFull.into());
		assert_eq!(full.code, 1);
		assert!(
			full.message.contains("cannot write the output"),
			"{}",
			full.message
		);
	}
}
