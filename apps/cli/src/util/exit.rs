//! How a command ends when "it failed" says too little for a script.
//!
//! 1 is any error and 2 is a wrong argument, as clap has it. A command that
//! uses other codes documents them.

use std::fmt;

/// An ending with an exit code of its own.
#[derive(Debug)]
pub struct Ending {
	pub code: u8,
	pub message: String,
}

impl fmt::Display for Ending {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.message)
	}
}

impl std::error::Error for Ending {}

/// The exit code of a process that ends with `error`.
pub fn code_of(error: &anyhow::Error) -> u8 {
	error
		.downcast_ref::<Ending>()
		.map_or(1, |ending| ending.code)
}

/// Says on stderr why the process ends.
pub fn report(error: &anyhow::Error) {
	if error.is::<Ending>() {
		eprintln!("{error}");
	} else {
		eprintln!("Error: {error:?}");
	}
}
