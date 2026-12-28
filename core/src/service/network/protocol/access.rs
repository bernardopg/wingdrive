//! # Access records between devices
//!
//! Two devices that both have access to a library compare their records when
//! they connect and after each change, and send each other what is missing. The
//! records prove themselves, so it does not matter who brings them. What a
//! device may learn does matter: records name devices, so they go only to
//! devices with access, and everybody else gets the same short answer.
//!
//! Large sets travel in parts. The records that end something go first, so that
//! somebody who signs a lot does not delay a revocation.
//!
//! A version without this message closes the stream. Nothing else depends on it.

use std::{collections::HashSet, sync::Arc};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
	context::CoreContext,
	library::{
		access::{
			authorize,
			record::{Record, RecordId},
			AccessError, Action, Resource, Role,
		},
		Library,
	},
	service::network::{
		device::{DeviceState, PairedPeer},
		NetworkingError, Result,
	},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AccessMessage {
	/// The root that the sender trusts, and digests of all its records.
	Offer {
		library_id: Uuid,
		root: Option<String>,
		have: Vec<RecordId>,
	},
	/// What the sender of the offer lacks, and what this device lacks.
	Answer {
		root: Option<String>,
		records: Vec<String>,
		lacks: Vec<RecordId>,
		/// There are more records than fit. Another offer gets the next ones.
		#[serde(default)]
		more: bool,
	},
	Records {
		library_id: Uuid,
		records: Vec<String>,
	},
	/// Says that the message arrived, and nothing about the library.
	Received,
}

impl From<AccessError> for NetworkingError {
	fn from(error: AccessError) -> Self {
		Self::Protocol(error.to_string())
	}
}

fn read(records: Vec<String>) -> Vec<Record> {
	records
		.iter()
		.filter_map(|text| Record::read(text))
		.collect()
}

/// Largest message about access. It holds one part of the records and the digests
/// of 80,000, which is ten keys that signed all they can.
pub(super) const MAX_ACCESS: usize = 12 * 1024 * 1024;

/// Text of records in one message. As JSON it takes at most twice as much, which
/// leaves room for the digests below [`MAX_ACCESS`].
const PART: usize = 2 * 1024 * 1024;

/// Offers to one device in a row. Each one moves at least one part.
const MAX_PARTS: usize = 64;

/// The wanted records in parts of about [`PART`] bytes, without an empty one.
fn parts(
	library: Uuid,
	records: &[Record],
	wanted: impl Fn(&RecordId) -> bool,
) -> Vec<Vec<String>> {
	let mut wanted: Vec<_> = records.iter().filter(|r| wanted(&r.digest())).collect();
	wanted.sort_by_key(|record| !record.ends_something(library));
	let mut parts: Vec<Vec<String>> = Vec::new();
	let mut size = PART;
	for record in wanted {
		let text = record.text();
		size += text.len();
		if size > PART {
			size = text.len();
			parts.push(Vec::new());
		}
		parts
			.last_mut()
			.expect("the first record opens a part")
			.push(text);
	}
	parts
}

/// Answers a message about access from a paired device.
pub async fn answer(
	context: &Arc<CoreContext>,
	who: &PairedPeer,
	message: AccessMessage,
) -> Result<AccessMessage> {
	let (library_id, records) = match &message {
		AccessMessage::Offer { library_id, .. } => (*library_id, false),
		AccessMessage::Records { library_id, .. } => (*library_id, true),
		AccessMessage::Answer { .. } | AccessMessage::Received => {
			return Ok(AccessMessage::Received)
		}
	};
	let Some(library) = context.libraries().await.get_library(library_id).await else {
		return Ok(AccessMessage::Received);
	};
	if records {
		if let AccessMessage::Records { records, .. } = message {
			learn(context, &library, who, read(records)).await?;
		}
		return Ok(AccessMessage::Received);
	}
	let AccessMessage::Offer { root, have, .. } = message else {
		return Ok(AccessMessage::Received);
	};
	let root = root.and_then(|text| Record::read(&text));
	let same = context.access.meet(&library, who, root).await?;
	let gate = library.sharing_gate();
	let resource = Resource::Library(library_id, &gate);
	if !same
		|| authorize(context, who, Action::Read, resource)
			.await
			.is_err()
	{
		return Ok(AccessMessage::Received);
	}
	meet(context, &library, who);
	let (root, records) = context.access.records(library_id).await?;
	let known: HashSet<_> = records.iter().map(Record::digest).collect();
	let have: HashSet<_> = have.into_iter().collect();
	let mut parts = parts(library_id, &records, |digest| !have.contains(digest)).into_iter();
	Ok(AccessMessage::Answer {
		root: root.map(|root| root.text()),
		records: parts.next().unwrap_or_default(),
		lacks: have.into_iter().filter(|d| !known.contains(d)).collect(),
		more: parts.next().is_some(),
	})
}

/// Takes records in, and acts when they change something.
async fn learn(
	context: &Arc<CoreContext>,
	library: &Arc<Library>,
	who: &PairedPeer,
	records: Vec<Record>,
) -> Result<()> {
	if context.access.take(library, who, records).await? {
		changed(context, library);
	}
	Ok(())
}

/// Compares the records of a library with one device, until each has seen all
/// records of the other one.
pub async fn exchange(
	context: &Arc<CoreContext>,
	library: &Arc<Library>,
	who: &PairedPeer,
) -> Result<()> {
	let mut seen = HashSet::new();
	for _ in 0..MAX_PARTS {
		match exchange_part(context, library, who, &mut seen).await? {
			None => return Ok(()),
			Some(More(true)) => {}
			Some(More(false)) => break,
		}
	}
	meet(context, library, who);
	Ok(())
}

/// Whether another offer gets more records.
struct More(bool);

/// Sends one offer with what follows from the answer. `None` when the two devices
/// do not use the library together.
///
/// `seen` has what came before. A record that found no place here would
/// otherwise come again, and hold up the ones behind it.
async fn exchange_part(
	context: &Arc<CoreContext>,
	library: &Arc<Library>,
	who: &PairedPeer,
	seen: &mut HashSet<RecordId>,
) -> Result<Option<More>> {
	let id = library.id();
	let gate = library.sharing_gate();
	// To a device from which this library came, also before its manager is known.
	let resource = Resource::Library(id, &gate);
	if authorize(context, who, Action::Register, resource)
		.await
		.is_err()
	{
		return Ok(None);
	}
	let (root, records) = context.access.records(id).await?;
	let had_root = root.is_some();
	let mut have = seen.clone();
	have.extend(records.iter().map(Record::digest));
	let offer = AccessMessage::Offer {
		library_id: id,
		root: root.map(|root| root.text()),
		have: have.into_iter().collect(),
	};
	let answer = send(context, who, offer).await;
	if answer.is_err() && had_root {
		// An older version, which lets every paired device in, or one that is gone.
		meet(context, library, who);
	}
	match answer? {
		AccessMessage::Answer {
			root,
			records: new,
			lacks,
			more,
		} => {
			let root = root.and_then(|text| Record::read(&text));
			if !context.access.meet(library, who, root).await? {
				return Ok(None);
			}
			let new = read(new);
			seen.extend(new.iter().map(Record::digest));
			learn(context, library, who, new).await?;
			let lacks: HashSet<_> = lacks.into_iter().collect();
			send_records(context, library, who, &records, |d| lacks.contains(d)).await?;
			if !had_root {
				changed(context, library);
			}
			Ok(Some(More(more)))
		}
		// The other device may not know yet that this one has access. The grant is
		// among the records.
		_ if had_root => {
			context.access.set_met(who, id, false);
			send_records(context, library, who, &records, |_| true).await?;
			Ok(None)
		}
		_ => Ok(None),
	}
}

async fn send_records(
	context: &CoreContext,
	library: &Library,
	who: &PairedPeer,
	records: &[Record],
	wanted: impl Fn(&RecordId) -> bool,
) -> Result<()> {
	for records in parts(library.id(), records, wanted) {
		let message = AccessMessage::Records {
			library_id: library.id(),
			records,
		};
		send(context, who, message).await?;
	}
	Ok(())
}

async fn send(
	context: &CoreContext,
	who: &PairedPeer,
	message: AccessMessage,
) -> Result<AccessMessage> {
	let networking = context
		.get_networking()
		.await
		.ok_or_else(|| NetworkingError::Protocol("Networking is off".into()))?;
	let registry = networking.protocol_registry();
	let handler = registry
		.read()
		.await
		.get_handler("messaging")
		.ok_or_else(|| NetworkingError::Protocol("Messaging is off".into()))?;
	let messaging = handler
		.as_any()
		.downcast_ref::<super::MessagingProtocolHandler>()
		.ok_or_else(|| NetworkingError::Protocol("Messaging is off".into()))?;
	messaging.send_access_message(who.node_id, message).await
}

async fn connected_peers(context: &CoreContext) -> Vec<PairedPeer> {
	let Some(networking) = context.get_networking().await else {
		return Vec::new();
	};
	let registry = networking.device_registry();
	let registry = registry.read().await;
	registry
		.paired_peers()
		.into_iter()
		.filter(|peer| registry.is_connected(peer.device_id))
		.collect()
}

/// Starts sync with a device that lets this one in as well.
///
/// The first time under these grants it fetches everything. Until then each
/// side refused the changes of the other one, and a catch-up that asks only for
/// newer ones would skip them. Later it asks for what is newer: the library may
/// have been closed or not shared since the devices connected.
fn meet(context: &Arc<CoreContext>, library: &Arc<Library>, who: &PairedPeer) {
	let (context, library, who) = (context.clone(), library.clone(), who.clone());
	tokio::spawn(async move {
		let Some(role) = context.access.role(&who, library.id()).await else {
			return;
		};
		context.access.set_met(&who, library.id(), true);
		let Some(sync) = library.sync_service() else {
			return;
		};
		if !context.access.set_fetching(&who, library.id(), true) {
			return;
		}
		let fetched = async {
			if context.access.has_fetched(&who, library.id()).await? {
				let peer_sync = sync.peer_sync();
				return peer_sync
					.exchange_watermarks_and_catchup(who.device_id)
					.await;
			}
			{
				// A viewer sends nothing. When it becomes an editor, that is another
				// grant, and this runs again.
				if role >= Role::Editor {
					sync.fetch_everything_from(who.device_id).await?;
				}
				context.access.set_fetched(&who, &library).await?;
			}
			anyhow::Ok(())
		};
		let fetched = fetched.await;
		context.access.set_fetching(&who, library.id(), false);
		if let Err(error) = fetched {
			tracing::debug!(device_id = %who.device_id, %error, "Could not fetch the earlier changes of a device; the next comparison tries again");
		}
	});
}

/// Tells a device that its access to a library ended, so that it stops asking.
pub(crate) fn tell_ended(context: &Arc<CoreContext>, library: Uuid, who: &PairedPeer) {
	let (context, who) = (context.clone(), who.clone());
	tokio::spawn(async move {
		let told = async {
			let records = context.access.revocations_of(&who, library).await?;
			for records in parts(library, &records, |_| true) {
				let message = AccessMessage::Records {
					library_id: library,
					records,
				};
				send(&context, &who, message).await?;
			}
			Result::Ok(())
		};
		if let Err(error) = told.await {
			tracing::debug!(device_id = %who.device_id, %error, "A device was not told that its access ended");
		}
	});
}

/// Compares the records of a library with the connected devices, because they
/// changed or because the library can be used only now. A device that connected
/// earlier has not met it, and without this both stay silent until they connect
/// again.
pub fn changed(context: &Arc<CoreContext>, library: &Arc<Library>) {
	let (context, library) = (context.clone(), library.clone());
	tokio::spawn(async move {
		for peer in connected_peers(&context).await {
			if let Err(error) = exchange(&context, &library, &peer).await {
				tracing::debug!(device_id = %peer.device_id, %error, "Access records did not reach a device");
			}
		}
	});
}

/// Compares the records of every open library with a device that connected.
///
/// Once per connection. The network reports a connection again for every stream,
/// and the comparison opens streams: without this, two devices would greet each
/// other forever.
pub async fn greet(context: &Arc<CoreContext>, device_id: Uuid) {
	let Some(networking) = context.get_networking().await else {
		return;
	};
	let (peer, since) = {
		let registry = networking.device_registry();
		let registry = registry.read().await;
		let since = match registry.get_device_state(device_id) {
			Some(DeviceState::Connected { connected_at, .. }) => *connected_at,
			_ => return,
		};
		(registry.paired_peer(device_id), since)
	};
	let Some(peer) = peer else { return };
	if !context.access.is_new_connection(device_id, since) {
		return;
	}
	for library in context.libraries().await.list().await {
		if let Err(error) = exchange(context, &library, &peer).await {
			tracing::debug!(%device_id, %error, "Access records were not compared");
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::library::access::record::{Key, Statement, Subject};

	const LIBRARY: Uuid = Uuid::from_u128(5);

	fn grant(name: String) -> Record {
		let base = Record::read(r#"{"version":7}"#).unwrap().id();
		let statement = Statement::Grant {
			base,
			subject: Subject::Device(Key::ed25519(&[1; 32])),
			resource: crate::library::access::record::Resource::Library,
			role: Role::Viewer,
			name,
			despite: Vec::new(),
		};
		Record::new(LIBRARY, statement)
	}

	#[test]
	fn a_large_set_goes_in_parts_that_fit_and_what_ends_access_goes_first() {
		// Quotes and backslashes take the most room in JSON.
		let mut records: Vec<_> = (0..45).map(|_| grant("\"\\".repeat(12_000))).collect();
		let base = records[0].id();
		let revoke = |grant: &Record| {
			let grant = grant.id();
			Record::new(LIBRARY, Statement::Revoke { base, grant })
		};
		let revocations: Vec<_> = records[..3].iter().map(revoke).collect();
		records.extend(revocations.iter().cloned());
		let parts = parts(LIBRARY, &records, |_| true);
		assert!(parts.len() > 1, "{} parts", parts.len());
		let texts = |records: &[Record]| records.iter().map(Record::text).collect::<HashSet<_>>();
		let first: HashSet<_> = parts[0][..3].iter().cloned().collect();
		assert_eq!(first, texts(&revocations));
		let all: Vec<_> = parts.concat();
		assert_eq!(all.len(), records.len());
		assert_eq!(all.into_iter().collect::<HashSet<_>>(), texts(&records));
		// With the digests of ten keys that signed all they can.
		let lacks = vec![base; 80_000];
		for records in parts {
			let message = AccessMessage::Answer {
				root: None,
				records,
				lacks: lacks.clone(),
				more: true,
			};
			let size = serde_json::to_vec(&message).unwrap().len();
			assert!(size < MAX_ACCESS, "{size} bytes");
		}
		assert!(super::parts(LIBRARY, &records, |_| false).is_empty());
	}
}
