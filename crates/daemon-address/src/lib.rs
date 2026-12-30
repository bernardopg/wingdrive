//! # Where a daemon listens
//!
//! `wing_daemon_address` decides on which loopback port a daemon listens and tells its clients.
//! The daemon, `wing`, `wing-server` and the desktop app all use it, so they cannot disagree.
//!
//! The default instance keeps one fixed port. A named instance asks first for the port that
//! versions up to 3.20 derived from its name, so that an older client still finds it. That
//! number is the same for names with the same letters, such as `dev` and `ved`, so it is only
//! a wish: when somebody else has the port, the instance takes another one.
//!
//! The daemon writes its port to `daemon.lock` in its data folder and holds a lock of the
//! operating system on that file. A client trusts the port only while somebody has the lock.
//! After a crash the file still names a port, but another instance can have it by then.
//! The same lock keeps a second daemon away from the data folder.
//!
//! ## Example
//! ```rust,no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use wing_daemon_address::{client_address, instance_data_dir, Claim, Listen};
//!
//! let data_dir = instance_data_dir("/srv/wing".as_ref(), Some("dev"));
//! // The daemon, before it opens a library:
//! let claim = Claim::take(&data_dir, Listen::Instance("dev".into())).await?;
//! // A client:
//! assert_eq!(client_address(&data_dir, Some("dev")).await?.as_deref(), Some(claim.address()));
//! # Ok(())
//! # }
//! ```

mod claim;
mod find;
mod hold;
mod record;
mod reserve;
mod service;

use std::{
	path::{Path, PathBuf},
	time::Duration,
};

pub use claim::{Claim, ClaimError, Listen};
pub use find::{client_address, find_daemon};
pub use hold::{Hold, HoldError};
pub use record::recorded_address;
pub use reserve::{reserve, Guard, Reserved};
pub use service::{launch_agent_label, scheduled_task_name, systemd_unit_name};

/// Names the loopback port of the daemon that runs without an instance name. A
/// server that shares the network with a desktop daemon needs its own port.
pub const PORT_VARIABLE: &str = "WING_DAEMON_PORT";

const DEFAULT_PORT: u16 = 6969;

/// The file with the lock and the port of a daemon, in its data folder. Whoever clears that folder
/// leaves it there: a daemon that loses the file while it runs cannot be found any more.
pub const RECORD_FILE: &str = record::FILE_NAME;

/// The folder below the default instance's one that has the folders of the named instances.
pub const INSTANCES_DIR: &str = "instances";

/// Named instances listen on one of `INSTANCE_PORTS` ports from here up.
const FIRST_INSTANCE_PORT: u16 = 6970;
const INSTANCE_PORTS: u16 = 1000;

/// How long a lock or an address that is taken is tried again before it counts as in use.
///
/// Others can have it for a moment without being a daemon: a client that looks whether a record
/// is current, a virus scanner, or a child that a daemon had just forked when it ended.
const PATIENCE: Duration = Duration::from_millis(500);
const RETRY_INTERVAL: Duration = Duration::from_millis(25);

/// Whether `name` can be an instance.
///
/// The name becomes part of a path, of the names of services and of the port, so everything that
/// takes one asks here first. `../x` would leave the data folder.
pub fn check_instance_name(name: &str) -> Result<(), String> {
	const LONGEST: usize = 64;
	if name.is_empty() {
		return Err("The instance name is empty".into());
	}
	if name.len() > LONGEST {
		return Err(format!(
			"The instance name is too long (at most {LONGEST} characters)"
		));
	}
	if !name
		.chars()
		.all(|c| c.is_alphanumeric() || c == '-' || c == '_')
	{
		return Err(format!(
			"The instance name {name:?} may contain only letters, numbers, hyphens and underscores"
		));
	}
	Ok(())
}

/// The folder where the daemon of `instance` keeps its state, below the data folder it was
/// given. The default instance uses that folder itself.
pub fn instance_data_dir(base: &Path, instance: Option<&str>) -> PathBuf {
	match instance {
		Some(instance) => base.join(INSTANCES_DIR).join(instance),
		None => base.to_path_buf(),
	}
}

/// Where the daemon that runs without an instance name listens.
pub fn default_address() -> Result<String, String> {
	Ok(default_address_from(variable().as_deref())?.unwrap_or_else(|| loopback(DEFAULT_PORT)))
}

fn variable() -> Option<String> {
	std::env::var(PORT_VARIABLE).ok()
}

/// The address that `PORT_VARIABLE` asks for, if it is set.
fn default_address_from(port: Option<&str>) -> Result<Option<String>, String> {
	let Some(port) = port.map(str::trim).filter(|port| !port.is_empty()) else {
		return Ok(None);
	};
	port.parse()
		.ok()
		.filter(|port| *port != 0)
		.map(|port| Some(loopback(port)))
		.ok_or_else(|| format!("{PORT_VARIABLE} is not a port: {port:?}"))
}

/// The port that a named instance asks for first.
///
/// Do not change the result. Versions up to 3.20 know no other way to find an instance, and
/// neither do the test scripts that start a daemon in a new folder.
pub fn preferred_port(instance: &str) -> u16 {
	FIRST_INSTANCE_PORT + instance.bytes().map(u16::from).sum::<u16>() % INSTANCE_PORTS
}

pub(crate) fn loopback(port: u16) -> String {
	format!("127.0.0.1:{port}")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_port_of_the_default_instance_comes_from_the_environment() {
		assert_eq!(default_address_from(None), Ok(None));
		assert_eq!(default_address_from(Some("")), Ok(None));
		assert_eq!(
			default_address_from(Some("6979")),
			Ok(Some("127.0.0.1:6979".into()))
		);
		for wrong in ["0", "70000", "port"] {
			let error = default_address_from(Some(wrong)).unwrap_err();
			assert!(error.contains(PORT_VARIABLE), "{error}");
		}
	}

	#[test]
	fn an_instance_asks_first_for_the_port_that_older_clients_know() {
		for (instance, port) in [
			("dev", 7289),
			("ved", 7289),
			("desktop-dev", 7096),
			("a", 7067),
		] {
			assert_eq!(preferred_port(instance), port, "{instance}");
		}
		// The longest name must not overflow the sum.
		let longest = "\u{10ffff}".repeat(64);
		assert!((6970..7970).contains(&preferred_port(&longest)));
	}

	#[test]
	fn an_instance_name_is_one_plain_word() {
		let longest = "a".repeat(64);
		for name in ["dev", "wing-01", "my_test", "fotos-verão", &longest] {
			assert_eq!(check_instance_name(name), Ok(()));
		}
		let too_long = "a".repeat(65);
		for name in [
			"", ".", "..", "../x", "a/b", r"a\b", "a b", "a\0", "C:", "x.y", &too_long,
		] {
			assert!(check_instance_name(name).is_err(), "{name:?}");
		}
	}

	#[test]
	fn a_named_instance_has_a_folder_below_the_data_folder() {
		let base = Path::new("base");
		assert_eq!(instance_data_dir(base, None), base);
		assert_eq!(
			instance_data_dir(base, Some("dev")),
			base.join("instances").join("dev")
		);
	}
}
