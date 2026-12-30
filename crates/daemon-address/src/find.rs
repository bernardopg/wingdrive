//! # The client's side
//!
//! A client first reads the record of the daemon it wants. A daemon of version 3.20 or earlier
//! has none. It listens on the port of its name, where another instance can be as well, so a
//! client asks who is there before it sends anything else.

use std::{path::Path, time::Duration};

use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpStream,
};

use crate::{
	default_address, default_address_from, loopback, preferred_port,
	record::{self, Writer},
	variable,
};

/// How long a daemon may take to say who it is.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Where a client reaches the daemon of `data_dir`, the folder of `instance` itself.
///
/// `None` says that no daemon of a named instance runs. The default instance always has an
/// address, because it does not move: `PORT_VARIABLE` names it when it is set, then the record
/// of its daemon, which finds one that the desktop app started beside another installation.
pub async fn client_address(
	data_dir: &Path,
	instance: Option<&str>,
) -> Result<Option<String>, String> {
	if instance.is_some() {
		return find_daemon(data_dir, instance).await;
	}
	if let Some(address) = default_address_from(variable().as_deref())? {
		return Ok(Some(address));
	}
	if let Some(address) = follow_record(data_dir).await {
		return Ok(Some(address));
	}
	default_address().map(Some)
}

/// Where the daemon of this very folder listens, if it runs.
///
/// For the default instance too, unlike `client_address`: whoever stops a daemon must not reach
/// one of another folder that has the usual port.
pub async fn find_daemon(
	data_dir: &Path,
	instance: Option<&str>,
) -> Result<Option<String>, String> {
	if let Some(address) = follow_record(data_dir).await {
		return Ok(Some(address));
	}
	// Without a record it is a daemon of an earlier version, or one that could not write it.
	let address = match instance {
		Some(instance) => loopback(preferred_port(instance)),
		None => default_address()?,
	};
	Ok(serves(&address, data_dir).await.then_some(address))
}

/// The address in the record, when the daemon that wrote it still runs.
async fn follow_record(data_dir: &Path) -> Option<String> {
	let (record, writer) = {
		let data_dir = data_dir.to_path_buf();
		// A network filesystem can take its time.
		tokio::task::spawn_blocking(move || record::read(&data_dir))
			.await
			.ok()??
	};
	let address = record.taken_port().map(loopback)?;
	match writer {
		Writer::Runs => Some(address),
		Writer::Unknown => serves(&address, data_dir).await.then_some(address),
		Writer::Gone => None,
	}
}

/// Whether the daemon of `data_dir` is the one that answers at `address`.
///
/// Every data folder has a random device ID in `device.json`, written before its daemon listens.
/// The paths would not do: a container and its host can use the same path for different folders.
async fn serves(address: &str, data_dir: &Path) -> bool {
	let Some(own) = own_device_id(data_dir) else {
		return false;
	};
	matches!(answer_of(address).await, Answer::Device(id) if id == own)
}

pub(crate) fn own_device_id(data_dir: &Path) -> Option<String> {
	let config = std::fs::read(data_dir.join("device.json")).ok()?;
	let config: serde_json::Value = serde_json::from_slice(&config).ok()?;
	Some(config["id"].as_str()?.to_string())
}

/// What a client hears at an address.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Answer {
	/// A daemon with this device ID.
	Device(String),
	/// A program that is no daemon.
	Stranger,
	/// Something accepts the connection and says nothing.
	Silence,
	/// Nothing listens there.
	Nobody,
}

pub(crate) async fn answer_of(address: &str) -> Answer {
	let request = serde_json::json!({
		"Query": {"method": "query:core.status", "library_id": null, "payload": null}
	});
	let Ok(Ok(mut stream)) =
		tokio::time::timeout(ANSWER_TIMEOUT, TcpStream::connect(address)).await
	else {
		return Answer::Nobody;
	};
	let answer = async {
		stream
			.write_all(format!("{request}\n").as_bytes())
			.await
			.ok()?;
		let mut line = Vec::new();
		BufReader::new(stream)
			.read_until(b'\n', &mut line)
			.await
			.ok()?;
		(!line.is_empty()).then_some(line)
	};
	let Ok(Some(line)) = tokio::time::timeout(ANSWER_TIMEOUT, answer).await else {
		return Answer::Silence;
	};
	serde_json::from_slice::<serde_json::Value>(&line)
		.ok()
		.and_then(|status| {
			let id = &status["JsonOk"]["device_info"]["id"];
			Some(Answer::Device(id.as_str()?.to_string()))
		})
		.unwrap_or(Answer::Stranger)
}
