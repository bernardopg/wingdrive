use std::fmt;

use wing_core::infra::daemon::client::ClientError;

/// Custom error type for CLI operations
#[derive(Debug)]
pub enum CliError {
	/// No active library selected
	NoActiveLibrary,
	/// Library not found
	LibraryNotFound(uuid::Uuid),
	/// Location not found
	LocationNotFound(uuid::Uuid),
	/// Multiple libraries exist but no specific one selected
	MultipleLibraries,
	/// Daemon is not running
	DaemonNotRunning,
	/// Core operation failed
	CoreError(String),
	/// Serialization/deserialization error
	SerializationError(String),
	/// Other error
	Other(String),
}

impl fmt::Display for CliError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
            Self::NoActiveLibrary => write!(f, "No active library selected"),
            Self::LibraryNotFound(id) => write!(f, "Library not found: {}", id),
            Self::LocationNotFound(id) => write!(f, "Location not found: {}", id),
            Self::MultipleLibraries => write!(
                f,
                "Multiple libraries exist. Please specify one with --library or switch to it with 'library switch'"
            ),
            Self::DaemonNotRunning => {
                write!(f, "WingDrive daemon is not running\n\n")?;
                write!(f, "To start the daemon, run:\n")?;
                write!(f, "   wing start\n\n")?;
                write!(f, "   Or start with networking enabled:\n")?;
                write!(f, "   wing start")
            },
            Self::CoreError(msg) => write!(f, "Core operation failed: {}", msg),
            Self::SerializationError(msg) => write!(f, "Serialization error: {}", msg),
            Self::Other(msg) => write!(f, "{}", msg),
        }
	}
}

impl std::error::Error for CliError {}

impl From<anyhow::Error> for CliError {
	fn from(err: anyhow::Error) -> Self {
		Self::Other(err.to_string())
	}
}

/// Result type for CLI operations
pub type CliResult<T> = Result<T, CliError>;

/// Turns the error of a request into the one that `wing` shows.
pub fn improve_core_error(error: anyhow::Error) -> CliError {
	match error.downcast_ref::<ClientError>() {
		Some(error) if error.is_daemon_absent() => CliError::DaemonNotRunning,
		_ => CliError::CoreError(error.to_string()),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn cli_error_display_formats_all_variants() {
		let id = uuid::Uuid::nil();
		let cases: Vec<(CliError, &[&str])> = vec![
			(CliError::NoActiveLibrary, &["No active library selected"]),
			(
				CliError::LibraryNotFound(id),
				&["Library not found:", "00000000-0000-0000-0000-000000000000"],
			),
			(
				CliError::LocationNotFound(id),
				&[
					"Location not found:",
					"00000000-0000-0000-0000-000000000000",
				],
			),
			(
				CliError::MultipleLibraries,
				&["Multiple libraries exist", "library switch"],
			),
			(
				CliError::DaemonNotRunning,
				&["daemon is not running", "wing start"],
			),
			(
				CliError::CoreError("boom".to_string()),
				&["Core operation failed: boom"],
			),
			(
				CliError::SerializationError("bad json".to_string()),
				&["Serialization error: bad json"],
			),
			(CliError::Other("plain".to_string()), &["plain"]),
		];

		for (error, needles) in cases {
			let message = error.to_string();
			for needle in needles {
				assert!(
					message.contains(needle),
					"message {message:?} did not contain {needle:?}"
				);
			}
		}
	}

	/// Windows says it in other words than Linux, and in the language of the system.
	#[test]
	fn a_refused_connection_means_that_the_daemon_is_not_running() {
		let refused = |error| {
			let address = "127.0.0.1:6969".to_string();
			improve_core_error(ClientError::Connect { address, error }.into())
		};
		let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
		let address = free.local_addr().unwrap();
		drop(free);
		for error in [
			std::net::TcpStream::connect(address).unwrap_err(),
			std::io::Error::new(
				std::io::ErrorKind::ConnectionRefused,
				"No connection could be made because the target machine actively refused it. (os error 10061)",
			),
			std::io::Error::new(
				std::io::ErrorKind::ConnectionRefused,
				"Es konnte keine Verbindung hergestellt werden, da der Zielcomputer die Verbindung verweigerte.",
			),
		] {
			let error = refused(error);
			assert!(matches!(error, CliError::DaemonNotRunning), "{error:?}");
		}
		let other = refused(std::io::ErrorKind::PermissionDenied.into());
		assert!(matches!(other, CliError::CoreError(_)), "{other:?}");
	}

	/// The daemon runs and has a problem with a file.
	#[test]
	fn an_answer_of_the_daemon_keeps_its_text() {
		for message in [
			"validation failed",
			"No such file or directory (os error 2)",
			"Connection refused (os error 111)",
		] {
			match improve_core_error(anyhow::anyhow!(message)) {
				CliError::CoreError(text) => assert_eq!(text, message),
				other => panic!("expected CoreError, got {other:?}"),
			}
		}
	}

	#[test]
	fn anyhow_error_converts_to_other() {
		let error = CliError::from(anyhow::anyhow!("something went wrong"));
		match error {
			CliError::Other(message) => assert!(message.contains("something went wrong")),
			other => panic!("expected Other, got {other:?}"),
		}
	}
}
