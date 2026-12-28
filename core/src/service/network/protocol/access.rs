//! # Access records between devices
//!
//! Two devices that both have access to a library compare their records when
//! they connect and after each change, and send each other what is missing. The
//! records prove themselves, so it does not matter who brings them. What a
//! device may learn does matter: records name devices, so they go only to
//! devices with access, and everybody else gets the same short answer.
//!
//! A version without this message closes the stream. Nothing else depends on it.

use std::sync::Arc;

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

fn texts(records: &[Record], wanted: impl Fn(&RecordId) -> bool) -> Vec<String> {
	records
		.iter()
		.filter(|record| wanted(&record.digest()))
		.map(Record::text)
		.collect()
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
	let known: Vec<_> = records.iter().map(Record::digest).collect();
	Ok(AccessMessage::Answer {
		root: root.map(|root| root.text()),
		records: texts(&records, |digest| !have.contains(digest)),
		lacks: have.into_iter().filter(|d| !known.contains(d)).collect(),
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

/// Compares the records of a library with one device.
pub async fn exchange(
	context: &Arc<CoreContext>,
	library: &Arc<Library>,
	who: &PairedPeer,
) -> Result<()> {
	let id = library.id();
	let gate = library.sharing_gate();
	// To a device from which this library came, also before its manager is known.
	let resource = Resource::Library(id, &gate);
	if authorize(context, who, Action::Register, resource)
		.await
		.is_err()
	{
		return Ok(());
	}
	let (root, records) = context.access.records(id).await?;
	let had_root = root.is_some();
	let offer = AccessMessage::Offer {
		library_id: id,
		root: root.map(|root| root.text()),
		have: records.iter().map(Record::digest).collect(),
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
		} => {
			let root = root.and_then(|text| Record::read(&text));
			if !context.access.meet(library, who, root).await? {
				return Ok(());
			}
			learn(context, library, who, read(new)).await?;
			if !lacks.is_empty() {
				let records = texts(&records, |digest| lacks.contains(digest));
				let message = AccessMessage::Records {
					library_id: id,
					records,
				};
				send(context, who, message).await?;
			}
			if !had_root {
				changed(context, library);
			}
			meet(context, library, who);
			Ok(())
		}
		// The other device may not know yet that this one has access. The grant is
		// among the records.
		_ if had_root => {
			context.access.set_met(who, id, false);
			let message = AccessMessage::Records {
				library_id: id,
				records: texts(&records, |_| true),
			};
			send(context, who, message).await.map(|_| ())
		}
		_ => Ok(()),
	}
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
/// newer ones would skip them.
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
			if !context.access.has_fetched(&who, library.id()).await? {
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
			tracing::debug!(device_id = %who.device_id, %error, "Could not fetch the earlier changes of a device; the next connection tries again");
		}
	});
}

/// Tells a device that its access to a library ended, so that it stops asking.
pub(crate) fn tell_ended(context: &Arc<CoreContext>, library: Uuid, who: &PairedPeer) {
	let (context, who) = (context.clone(), who.clone());
	tokio::spawn(async move {
		let told = async {
			let records = context.access.revocations_of(&who, library).await?;
			let message = AccessMessage::Records {
				library_id: library,
				records: texts(&records, |_| true),
			};
			send(&context, &who, message).await
		};
		if let Err(error) = told.await {
			tracing::debug!(device_id = %who.device_id, %error, "A device was not told that its access ended");
		}
	});
}

/// Tells the connected devices about a change.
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
