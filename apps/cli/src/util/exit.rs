//! How a command ends when "it failed" says too little for a script.
//!
//! 1 is any error and 2 is a wrong argument, as clap has it. A command that
//! uses other codes documents them. 141 is a closed pipe (`stdio.rs`).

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

/// Says on stderr why the process ends. An ending without a message is a quiet one.
pub fn report(error: &anyhow::Error) {
	if let Some(ending) = error.downcast_ref::<Ending>() {
		if !ending.message.is_empty() {
			eprintln!("{ending}");
		}
	} else {
		eprintln!("Error: {error:?}");
	}
}
