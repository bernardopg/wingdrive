//! # The daemon's side
//!
//! A daemon claims its data folder and then its address, both before it opens a library. A
//! second daemon therefore ends without having touched anything.

use std::{
	collections::HashSet,
	io,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

use thiserror::Error;
use tracing::info;

use crate::{
	check_instance_name,
	find::{answer_of, own_device_id, Answer},
	hold::{process, Hold},
	loopback, preferred_port,
	record::{self, Lock, LockError},
	reserve::{reserve, Reserved},
	FIRST_INSTANCE_PORT, INSTANCE_PORTS,
};

/// How long the first start waits for the port of its name while something holds it without
/// answering.
///
/// `wing restart` starts the new daemon while the old one still closes its libraries, and one of
/// version 3.20 or earlier has no lock on the data folder. Another port would let both run.
const PREDECESSOR_PATIENCE: Duration = Duration::from_secs(10);

/// Where a daemon listens.
#[derive(Debug, Clone)]
pub enum Listen {
	/// At this address or not at all.
	At(String),
	/// As the instance with this name, on a port that no other instance has.
	Instance(String),
}

impl From<String> for Listen {
	fn from(address: String) -> Self {
		Self::At(address)
	}
}

#[derive(Debug, Error)]
pub enum ClaimError {
	#[error("{0}")]
	Name(String),
	#[error("Another WingDrive daemon{} already uses {}", process(.process_id), .data_dir.display())]
	DataDirInUse {
		data_dir: PathBuf,
		process_id: Option<u32>,
	},
	#[error("The daemon of {} already runs on {address}", .data_dir.display())]
	AlreadyRunning { data_dir: PathBuf, address: String },
	#[error("Cannot listen on {address}: {}", in_use_or(.source))]
	Address { address: String, source: io::Error },
	#[error("Cannot listen: all ports from {FIRST_INSTANCE_PORT} to {} are in use", FIRST_INSTANCE_PORT + INSTANCE_PORTS - 1)]
	NoFreePort,
	#[error("Cannot use {}: {source}", .data_dir.display())]
	DataDir {
		data_dir: PathBuf,
		source: io::Error,
	},
}

fn in_use_or(error: &io::Error) -> String {
	if error.kind() == io::ErrorKind::AddrInUse {
		format!("another daemon or program uses it ({error})")
	} else {
		error.to_string()
	}
}

/// A data folder and an address that belong to this daemon.
pub struct Claim {
	address: String,
	reserved: Reserved,
	lock: Lock,
}

impl Claim {
	/// Claims `data_dir`, which is the folder of the instance itself, and an address.
	pub async fn take(data_dir: &Path, listen: impl Into<Listen>) -> Result<Self, ClaimError> {
		let listen = listen.into();
		let instance = match &listen {
			Listen::At(_) => None,
			Listen::Instance(name) => {
				check_instance_name(name).map_err(ClaimError::Name)?;
				Some(name.clone())
			}
		};
		let mut lock = tokio::task::spawn_blocking({
			let (data_dir, instance) = (data_dir.to_path_buf(), instance.clone());
			move || Lock::take(&data_dir, instance.as_deref())
		})
		.await
		.unwrap_or_else(|error| Err(LockError::Io(io::Error::other(error))))
		.map_err(|error| match error {
			LockError::Taken(process_id) => ClaimError::DataDirInUse {
				data_dir: data_dir.to_path_buf(),
				process_id,
			},
			LockError::Io(source) => ClaimError::DataDir {
				data_dir: data_dir.to_path_buf(),
				source,
			},
		})?;

		let reserved = match listen {
			Listen::At(address) => reserve(&address)
				.await
				.map_err(|source| ClaimError::Address { address, source })?,
			Listen::Instance(name) => choose_port(data_dir, &name, lock.last_port()).await?,
		};
		let address = reserved
			.address()
			.and_then(|address| {
				lock.publish(address.port())?;
				Ok(address.to_string())
			})
			.map_err(|source| ClaimError::DataDir {
				data_dir: data_dir.to_path_buf(),
				source,
			})?;
		Ok(Self {
			address,
			reserved,
			lock,
		})
	}

	pub fn address(&self) -> &str {
		&self.address
	}

	/// The address to listen on, and what to keep until the libraries are closed again.
	pub fn split(self) -> (Reserved, Hold) {
		(self.reserved, Hold(self.lock))
	}

	/// The name of the instance, unless it is the default one.
	pub fn instance(&self) -> Option<&str> {
		self.lock.instance()
	}
}

/// Takes the port of the last start, else the one that older clients expect, else the next one
/// that is free and that no other instance had.
async fn choose_port(
	data_dir: &Path,
	name: &str,
	last_port: Option<u16>,
) -> Result<Reserved, ClaimError> {
	let preferred = preferred_port(name);
	let others = ports_of_other_instances(data_dir);
	let is_first_start = last_port.is_none();

	for port in last_port
		.filter(|port| *port != preferred)
		.into_iter()
		.chain([preferred])
	{
		let is_free = !others.contains(&port);
		if let Some(reserved) = take_known_port(data_dir, port, is_free, is_first_start).await? {
			return Ok(reserved);
		}
	}
	let next = (1..INSTANCE_PORTS)
		.map(|step| FIRST_INSTANCE_PORT + (preferred - FIRST_INSTANCE_PORT + step) % INSTANCE_PORTS)
		.filter(|port| !others.contains(port));
	for port in next {
		if let Ok(reserved) = reserve(&loopback(port)).await {
			info!("Port {preferred} belongs to another instance or program, using {port}");
			return Ok(reserved);
		}
	}
	Err(ClaimError::NoFreePort)
}

/// Takes a port that this instance has or had, unless somebody else keeps it. `is_free` says that
/// no other instance had it.
///
/// A daemon of this very folder can be there: one of version 3.20 or earlier, which has no lock
/// on the folder, or any daemon where the filesystem has no locks. It must not get a second one
/// beside it. On the first start with this version, silence at the port can be such a daemon
/// that shuts down, so it is waited for.
async fn take_known_port(
	data_dir: &Path,
	port: u16,
	is_free: bool,
	is_first_start: bool,
) -> Result<Option<Reserved>, ClaimError> {
	let address = loopback(port);
	let deadline = Instant::now() + PREDECESSOR_PATIENCE;
	loop {
		let taken = if is_free {
			reserve(&address).await
		} else {
			Err(io::ErrorKind::AddrInUse.into())
		};
		let source = match taken {
			Ok(reserved) => return Ok(Some(reserved)),
			Err(source) => source,
		};
		// Without a device ID the folder never had a daemon.
		let Some(own) = own_device_id(data_dir) else {
			return Ok(None);
		};
		match answer_of(&address).await {
			Answer::Device(id) if id == own => {
				return Err(ClaimError::AlreadyRunning {
					data_dir: data_dir.to_path_buf(),
					address,
				});
			}
			Answer::Silence if is_free && is_first_start => {
				if Instant::now() >= deadline {
					return Err(ClaimError::Address { address, source });
				}
				tokio::time::sleep(Duration::from_millis(100)).await;
			}
			_ => return Ok(None),
		}
	}
}

/// The ports that the instances beside `data_dir` had last. They stay theirs while they are
/// stopped, so that two instances never take turns on one port.
fn ports_of_other_instances(data_dir: &Path) -> HashSet<u16> {
	let Some(folders) = data_dir
		.parent()
		.and_then(|dir| std::fs::read_dir(dir).ok())
	else {
		return HashSet::new();
	};
	folders
		.flatten()
		.filter(|folder| Some(folder.file_name().as_os_str()) != data_dir.file_name())
		.filter_map(|folder| record::last_port(&folder.path()))
		.collect()
}

#[cfg(test)]
#[path = "claim/tests.rs"]
mod tests;
