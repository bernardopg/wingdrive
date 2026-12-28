//! # Signed access records
//!
//! One statement about who controls a library or who may use it, signed by the
//! keys that vouch for it. Records travel through devices that are not trusted
//! to decide, so everything that matters is inside the signed text, and that
//! text is kept exactly as it was signed.
//!
//! The format outlives this version. A record with a version or a kind that is
//! not known here is stored and passed on as it came, and never decides
//! anything. The same holds for a known kind with a field that is not known:
//! the field may be a limit. Only the two kinds that take access away count
//! with fields this version does not know.
//!
//! `docs/design/library-access-and-shared-editing.md` has the rules. What a set
//! of records means is decided in `decide`.

use std::{
	collections::{BTreeMap, BTreeSet},
	fmt,
	str::FromStr,
};

use ed25519_dalek::Signer;
use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

/// The version of the envelope and of the rules in `decide`.
const VERSION: u64 = 1;

/// Keeps a signature on a record from meaning anything elsewhere, and the
/// other way round. The network key of a device also signs pairing challenges,
/// which are 32 bytes long, so a message that starts with this is never one.
const SIGNING_CONTEXT: &str = "wingdrive.org 2026-12-28 library access record v1\n";
const ID_CONTEXT: &str = "wingdrive.org 2026-12-28 library access record id v1";
const WAY_CONTEXT: &str = "wingdrive.org 2026-12-28 library recovery way id v1";

/// Longest record that is read. A recovery that lists 1,000 grants fits twice.
pub const MAX_RECORD: usize = 128 * 1024;

/// Signatures that a record may collect before those of strangers go.
const MAX_SIGNATURES: usize = 64;

macro_rules! hash_id {
	($(#[$doc:meta])* $name:ident) => {
		$(#[$doc])*
		#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
		#[serde(into = "String", try_from = "String")]
		pub struct $name([u8; 32]);

		impl fmt::Display for $name {
			fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
				f.write_str(&hex::encode(self.0))
			}
		}

		impl fmt::Debug for $name {
			fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
				f.write_str(&hex::encode(&self.0[..4]))
			}
		}

		impl From<$name> for String {
			fn from(id: $name) -> Self {
				id.to_string()
			}
		}

		impl TryFrom<String> for $name {
			type Error = hex::FromHexError;

			fn try_from(text: String) -> Result<Self, Self::Error> {
				let mut id = [0; 32];
				hex::decode_to_slice(text, &mut id)?;
				Ok(Self(id))
			}
		}
	};
}

hash_id! {
	/// Names a record by what it says. Signatures are not part of it, so a second
	/// one can be added without a new name.
	RecordId
}
hash_id! {
	/// Names a recovery way by its kind, its keys and how many must sign.
	WayId
}

/// A public key with its kind, as `ed25519:<hex>` or `p256:<hex>`.
///
/// A P-256 key is the compressed point, and its signatures are the 64 bytes of
/// `r` and `s`. The Secure Enclave of an iPhone has no other kind. A key of
/// another kind can be named in a record and proves nothing here.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
pub struct Key(String);

impl fmt::Debug for Key {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.0.get(..16).unwrap_or(&self.0))
	}
}

impl Key {
	pub fn ed25519(public: &[u8; 32]) -> Self {
		Self(format!("ed25519:{}", hex::encode(public)))
	}

	/// The key a device proves with every connection.
	pub fn of_node(node: &iroh::EndpointId) -> Self {
		Self::ed25519(node.as_bytes())
	}

	/// Whether `signature` is one of this key on `message`.
	///
	/// Two spellings of one key would be two keys to everybody who compares
	/// them, so only the lower-case one counts.
	fn verifies(&self, message: &[u8], signature: &str) -> bool {
		let Some((kind, public)) = self.0.split_once(':') else {
			return false;
		};
		let (Ok(bytes), Ok(signature)) = (hex::decode(public), hex::decode(signature)) else {
			return false;
		};
		if hex::encode(&bytes) != public {
			return false;
		}
		match kind {
			"ed25519" => {
				let Ok(bytes) = <[u8; 32]>::try_from(bytes) else {
					return false;
				};
				let key = ed25519_dalek::VerifyingKey::from_bytes(&bytes);
				let signature = ed25519_dalek::Signature::from_slice(&signature);
				matches!((key, signature), (Ok(key), Ok(signature))
					if key.verify_strict(message, &signature).is_ok())
			}
			"p256" => {
				use p256::ecdsa::signature::Verifier;
				let compressed = bytes.len() == 33;
				let key = p256::ecdsa::VerifyingKey::from_sec1_bytes(&bytes);
				let signature = p256::ecdsa::Signature::from_slice(&signature);
				compressed
					&& matches!((key, signature), (Ok(key), Ok(signature))
						if key.verify(message, &signature).is_ok())
			}
			_ => false,
		}
	}
}

/// What somebody may do. Each role includes the ones before it.
#[derive(
	Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
	/// Reads files and the index.
	Viewer,
	/// Also adds, changes and deletes files and metadata.
	Editor,
	/// Also decides who has access.
	Manager,
}

impl fmt::Display for Role {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::Viewer => "viewer",
			Self::Editor => "editor",
			Self::Manager => "manager",
		})
	}
}

impl FromStr for Role {
	type Err = String;

	fn from_str(text: &str) -> Result<Self, String> {
		serde_json::from_value(text.to_lowercase().into())
			.map_err(|_| format!("'{text}' is not a role. Use viewer, editor or manager"))
	}
}

/// Who a grant is for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
	/// The device with this key.
	Device(Key),
	/// Every device that is paired with the one that is asked.
	EveryPaired,
	/// A person with several devices or a browser account (SEC-015). Nobody is one
	/// yet, so it opens nothing.
	Person(Uuid),
}

/// What a grant is about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
	Library,
	/// A folder of a location with everything below it (SEC-015). `path` is
	/// relative to the location, with `/`.
	Folder {
		location: Uuid,
		path: String,
	},
}

/// A set of keys and how many of them must sign to take over a library.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Way {
	pub form: String,
	pub keys: BTreeSet<Key>,
	pub needed: usize,
}

impl Way {
	/// Forms in the order in which they win when two are used at the same time.
	const FORMS: [&'static str; 4] = ["phrase", "file", "approvals", "security_key"];

	/// Its place in that order, or `None` when it cannot be used here.
	pub fn rank(&self) -> Option<usize> {
		let usable = self.needed > 0 && self.needed <= self.keys.len();
		Self::FORMS
			.iter()
			.position(|form| usable && *form == self.form)
	}

	pub fn id(&self) -> WayId {
		let mut hash = blake3::Hasher::new_derive_key(WAY_CONTEXT);
		hash.update(format!("{}\n{}\n", self.form, self.needed).as_bytes());
		for key in &self.keys {
			hash.update(format!("{}\n", key.0).as_bytes());
		}
		WayId(*hash.finalize().as_bytes())
	}
}

/// What a record says. `base` names the root or the recovery that it builds on:
/// a recovery starts anew, and what was said before it counts only when the
/// recovery lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Statement {
	/// Names the first manager. Everything else goes back to this record.
	Root {
		manager: Key,
		/// Must sign the first recovery way, next to the manager. The device
		/// destroys its private half when it does. Without it, two "first" ways of
		/// one manager look alike, and a thief could add a second one with an old
		/// date.
		first_way: Key,
		/// For people to read. Proves nothing.
		#[serde(default, skip_serializing_if = "String::is_empty")]
		name: String,
	},
	Grant {
		base: RecordId,
		subject: Subject,
		resource: Resource,
		role: Role,
		/// For people to read. Proves nothing.
		#[serde(default, skip_serializing_if = "String::is_empty")]
		name: String,
		/// Removals of the subject as a manager that this grant knows about. A grant
		/// that does not know one may be older, so it does not outlive it.
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		despite: Vec<RecordId>,
	},
	/// Ends one grant for good.
	Revoke {
		base: RecordId,
		grant: RecordId,
	},
	/// Ends the rights of a manager and everything it signed that is not in `keeps`.
	RemoveManager {
		base: RecordId,
		manager: Key,
		keeps: BTreeSet<RecordId>,
	},
	AddWay {
		base: RecordId,
		way: Way,
	},
	/// Ends a recovery way and everything it signed that is not in `keeps`.
	EndWay {
		base: RecordId,
		way: WayId,
		keeps: BTreeSet<RecordId>,
	},
	/// Starts anew after `base`, signed by the keys of `way`.
	Recover {
		base: RecordId,
		way: WayId,
		managers: BTreeSet<Key>,
		ways: Vec<Way>,
		/// Grants from before that stay.
		keeps: BTreeSet<RecordId>,
	},
}

impl Statement {
	/// Whether it only takes access away.
	fn only_takes(&self) -> bool {
		matches!(self, Self::Revoke { .. } | Self::RemoveManager { .. })
	}

	/// Whether something from before does not count after it.
	fn ends_something(&self) -> bool {
		self.only_takes() || matches!(self, Self::EndWay { .. } | Self::Recover { .. })
	}
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Body {
	library: Uuid,
	/// Two equal statements are two records, so that the second can be ended alone.
	nonce: Uuid,
	/// Seconds since 1970 by the clock of the signer. For people to read.
	at: i64,
	#[serde(flatten)]
	statement: Statement,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Envelope {
	version: u64,
	/// The text that is signed, byte by byte.
	body: String,
	signatures: BTreeMap<Key, String>,
}

impl Envelope {
	/// One key can sign twice with different bytes. Every device keeps the same.
	fn keep_signature(&mut self, key: Key, signature: String) {
		let known = self
			.signatures
			.entry(key)
			.or_insert_with(|| signature.clone());
		if signature < *known {
			*known = signature;
		}
	}
}

/// A record as it is stored and sent. Its signatures were checked.
#[derive(Clone, Debug)]
pub struct Record {
	id: RecordId,
	content: Content,
}

#[derive(Clone, Debug)]
enum Content {
	/// `body` is `None` when this version does not know what it says.
	Signed {
		envelope: Envelope,
		body: Option<Body>,
	},
	/// Written by a later version.
	Unknown(String),
}

fn hash(context: &str, bytes: &[u8]) -> RecordId {
	RecordId(blake3::derive_key(context, bytes))
}

fn message(body: &str) -> Vec<u8> {
	[SIGNING_CONTEXT.as_bytes(), body.as_bytes()].concat()
}

/// Reads a body, unless it has something that this version would overlook.
fn read_body(text: &str) -> Option<Body> {
	let body: Body = serde_json::from_str(text).ok()?;
	let all: serde_json::Value = serde_json::from_str(text).ok()?;
	let complete = serde_json::to_value(&body).ok()? == all;
	(complete || body.statement.only_takes()).then_some(body)
}

impl Record {
	/// A new record. It counts for nothing until enough keys have signed it.
	pub fn new(library: Uuid, statement: Statement) -> Self {
		let body = Body {
			library,
			nonce: Uuid::new_v4(),
			at: crate::timestamp::Timestamp::now().timestamp(),
			statement,
		};
		let text = serde_json::to_string(&body).expect("a record has only text and numbers");
		Self {
			id: hash(ID_CONTEXT, text.as_bytes()),
			content: Content::Signed {
				envelope: Envelope {
					version: VERSION,
					body: text,
					signatures: BTreeMap::new(),
				},
				body: Some(body),
			},
		}
	}

	pub fn signed(mut self, key: &ed25519_dalek::SigningKey) -> Self {
		if let Content::Signed { envelope, .. } = &mut self.content {
			let signature = key.sign(&message(&envelope.body));
			envelope.signatures.insert(
				Key::ed25519(key.verifying_key().as_bytes()),
				hex::encode(signature.to_bytes()),
			);
		}
		self
	}

	/// What a key that is not here has to sign.
	pub fn to_sign(&self) -> Option<Vec<u8>> {
		match &self.content {
			Content::Signed { envelope, .. } => Some(message(&envelope.body)),
			Content::Unknown(_) => None,
		}
	}

	/// Adds a signature that was made elsewhere. A wrong one changes nothing.
	pub fn add_signature(&mut self, key: Key, signature: String) {
		if let Content::Signed { envelope, .. } = &mut self.content {
			if key.verifies(&message(&envelope.body), &signature) {
				envelope.keep_signature(key, signature);
			}
		}
	}

	/// Reads a record from another device or from storage and checks its
	/// signatures. `None` when it is no record at all.
	pub fn read(text: &str) -> Option<Self> {
		if text.len() > MAX_RECORD {
			return None;
		}
		let any: serde_json::Value = serde_json::from_str(text).ok()?;
		if any.get("version")?.as_u64()? != VERSION {
			return Some(Self {
				id: hash(ID_CONTEXT, text.as_bytes()),
				content: Content::Unknown(text.to_string()),
			});
		}
		let Envelope {
			body, signatures, ..
		} = serde_json::from_value(any).ok()?;
		let mut record = Self {
			id: hash(ID_CONTEXT, body.as_bytes()),
			content: Content::Signed {
				body: read_body(&body),
				envelope: Envelope {
					version: VERSION,
					body,
					signatures: BTreeMap::new(),
				},
			},
		};
		for (key, signature) in signatures {
			record.add_signature(key, signature);
		}
		Some(record)
	}

	/// The record as another device reads it.
	pub fn text(&self) -> String {
		match &self.content {
			Content::Signed { envelope, .. } => {
				serde_json::to_string(envelope).expect("an envelope has only text")
			}
			Content::Unknown(text) => text.clone(),
		}
	}

	pub fn id(&self) -> RecordId {
		self.id
	}

	/// Differs from `id` when a signature was added, so that two devices notice.
	pub fn digest(&self) -> RecordId {
		hash(ID_CONTEXT, self.text().as_bytes())
	}

	/// What it says about `library`, or `None` when it is about another library
	/// or this version does not understand it.
	pub fn statement(&self, library: Uuid) -> Option<&Statement> {
		match &self.content {
			Content::Signed {
				body: Some(body), ..
			} if body.library == library => Some(&body.statement),
			_ => None,
		}
	}

	/// Whether something from before does not count after it.
	pub fn ends_something(&self, library: Uuid) -> bool {
		self.statement(library)
			.is_some_and(Statement::ends_something)
	}

	/// The records that it lists to stay when it ends others.
	pub(super) fn keeps(&self, library: Uuid) -> impl Iterator<Item = &RecordId> {
		match self.statement(library) {
			Some(
				Statement::RemoveManager { keeps, .. }
				| Statement::EndWay { keeps, .. }
				| Statement::Recover { keeps, .. },
			) => Some(keeps),
			_ => None,
		}
		.into_iter()
		.flatten()
	}

	/// When it was made, by the clock of its signer. Never decides anything.
	pub fn at(&self) -> Option<i64> {
		match &self.content {
			Content::Signed { body, .. } => body.as_ref().map(|body| body.at),
			Content::Unknown(_) => None,
		}
	}

	pub fn signers(&self) -> impl Iterator<Item = &Key> {
		match &self.content {
			Content::Signed { envelope, .. } => Some(envelope.signatures.keys()),
			Content::Unknown(_) => None,
		}
		.into_iter()
		.flatten()
	}

	pub fn is_signed_by(&self, key: &Key) -> bool {
		self.signers().any(|signer| signer == key)
	}

	/// Leaves out the signatures of strangers when there are too many. Anybody can
	/// sign a record, and only the signatures of `known` keys can matter.
	pub fn shed_signatures(&mut self, known: impl Fn(&Key) -> bool) {
		if let Content::Signed { envelope, .. } = &mut self.content {
			if envelope.signatures.len() > MAX_SIGNATURES {
				envelope.signatures.retain(|key, _| known(key));
			}
		}
	}

	/// Takes over the signatures of another copy.
	pub fn join(&mut self, other: &Self) {
		if self.id != other.id {
			return;
		}
		if let (
			Content::Signed { envelope, .. },
			Content::Signed {
				envelope: other, ..
			},
		) = (&mut self.content, &other.content)
		{
			for (key, signature) in &other.signatures {
				envelope.keep_signature(key.clone(), signature.clone());
			}
		}
	}
}
