//! # What this device knows and decides about access
//!
//! One book per library: the records, the root that the user of this device
//! trusts, and the key that is left for the first recovery way. A book is kept in
//! the key store, which is in no backup, and its records also in the library.
//! Both are read when a library opens, so a backup from before a revocation
//! brings nothing back.
//!
//! Next to the books are the answers to "What may this device see?". An answer
//! belongs to one pairing, so a device that is paired again is asked about again.
//! Grants belong to its key and stay.

use std::{
	collections::{BTreeMap, BTreeSet, HashMap, HashSet},
	sync::{
		atomic::{AtomicU64, Ordering},
		Arc, Mutex,
	},
};

use ed25519_dalek::SigningKey;
use sea_orm::{ConnectionTrait, DbBackend, Statement as Sql, TransactionTrait};
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::{OnceCell, RwLock};
use uuid::Uuid;

use super::{
	decide::Decision,
	ledger::{manager_of, Ledger, Stored},
	record::{Key, Record, RecordId, Resource, Role, Statement, Subject},
};
use crate::{
	crypto::key_manager::{KeyManager, KeyManagerError},
	infra::{
		action::error::ActionError,
		event::{Event, EventBus},
	},
	library::Library,
	service::network::{device::PairedPeer, utils::NetworkIdentity},
	timestamp::Timestamp,
};

const CHOICES: &str = "library_access/choices";

/// Requests that wait at the same time, in all and from one device.
const MAX_REQUESTS: usize = 64;
const MAX_REQUESTS_OF_ONE: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum AccessError {
	#[error("Only the computer that manages this library can change who has access{}", by(.0))]
	NotManager(String),
	#[error(
		"This library is also on other devices and nobody manages it yet. Name this computer as \
		 its manager first, with `wing access manage`"
	)]
	NoManagerYet,
	#[error("This library is still joining. Wait for the managing device to send its records")]
	Joining,
	#[error("This device can see everything of its own libraries")]
	OwnDevice,
	#[error("The key store does not answer: {0}")]
	KeyStore(#[from] KeyManagerError),
	#[error("The key of this device cannot be used: {0}")]
	Identity(String),
	#[error("Database error: {0}")]
	Database(#[from] sea_orm::DbErr),
	#[error("This request is no longer open")]
	RequestGone,
	#[error("This computer changed the access to this library too often. No more changes fit")]
	Full,
}

fn by(name: &str) -> String {
	if name.is_empty() {
		String::new()
	} else {
		format!(": {name}")
	}
}

impl From<AccessError> for ActionError {
	fn from(error: AccessError) -> Self {
		match error {
			AccessError::KeyStore(_) | AccessError::Identity(_) | AccessError::Database(_) => {
				Self::Internal(error.to_string())
			}
			_ => Self::PermissionDenied {
				action: "access".into(),
				reason: error.to_string(),
			},
		}
	}
}

/// The answer to "What may this device see?".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StandingChoice {
	/// Every library of this device with this role, also a later one.
	Everything(Role),
	/// The libraries that were picked.
	Chosen,
	/// Nothing, whatever a library says. Wingdrops still ask.
	Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Choice {
	pairing_id: String,
	choice: StandingChoice,
}

type Choices = HashMap<Uuid, Choice>;

/// A question that only the user of this device can answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AccessRequest {
	pub id: Uuid,
	pub device_id: Uuid,
	pub device_name: String,
	pub at: Timestamp,
	pub question: AccessQuestion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AccessQuestion {
	/// The device asked for libraries and has none. Answered by choosing what it
	/// may see.
	Look,
	/// The device says that it manages this library. Both screens show the code.
	Manager {
		library_id: Uuid,
		library_name: String,
		code: String,
		/// Another computer manages the library so far.
		replaces: bool,
	},
	/// The device wants this one to have a copy of its library.
	Library {
		library_id: Uuid,
		library_name: String,
	},
}

struct Waiting {
	request: AccessRequest,
	/// The key of the device that asks.
	from: Key,
	/// What is trusted after a yes.
	root: Option<Record>,
}

#[derive(Default)]
struct Requests {
	waiting: Vec<Waiting>,
	/// Roots that the user refused. Asked again only after a restart.
	refused: HashSet<RecordId>,
}

/// The grants that let two devices use a library together: the one of the other
/// device and the own one.
type Bond = (Option<RecordId>, Option<RecordId>);

#[derive(Clone, Default, Serialize, Deserialize)]
struct Memory {
	access: Stored,
	joined_from: Option<Key>,
	first_way: Option<String>,
	#[serde(default)]
	fetched: BTreeMap<Key, Bond>,
}

#[derive(Clone, Default)]
struct Book {
	ledger: Ledger,
	/// The device this library came from. Its root is trusted without a question,
	/// because the user of this device joined the library there.
	joined_from: Option<Key>,
	/// Private half of the key that the root set aside for the first recovery way.
	first_way: Option<String>,
	/// Devices whose whole state was fetched since both got access. What one of
	/// them changed before that was refused, so it has to be asked for once.
	fetched: BTreeMap<Key, Bond>,
}

impl Book {
	fn from_memory(library: Uuid, memory: Memory) -> Self {
		Self {
			ledger: Ledger::load(library, &memory.access),
			joined_from: memory.joined_from,
			first_way: memory.first_way,
			fetched: memory.fetched,
		}
	}

	fn to_memory(&self) -> Memory {
		Memory {
			access: self.ledger.store(),
			joined_from: self.joined_from.clone(),
			first_way: self.first_way.clone(),
			fetched: self.fetched.clone(),
		}
	}

	/// The decision, when `own` may change it.
	fn managed_by(&self, own: &Key) -> Result<&Decision, AccessError> {
		match self.ledger.decision() {
			Some(decision) if decision.managers.contains(own) => Ok(decision),
			_ => Err(AccessError::NotManager(self.manager_name())),
		}
	}

	fn manager_name(&self) -> String {
		self.ledger.manager_name().unwrap_or_default().to_string()
	}
}

/// Where a role comes from. The larger one counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Given {
	/// The library names this device.
	pub by_name: Option<Role>,
	/// The library has a role for every paired device, and that covers this one.
	pub by_switch: Option<Role>,
}

/// What one library looks like for the screens.
#[derive(Clone, Debug, Default)]
pub struct Overview {
	pub decision: Option<Decision>,
	pub manager_name: String,
	pub code: Option<String>,
	/// When each record was made, by the clock of its signer.
	pub made_at: HashMap<RecordId, i64>,
}

pub struct AccessControl {
	key_manager: Arc<KeyManager>,
	events: Arc<EventBus>,
	signer: OnceCell<SigningKey>,
	books: RwLock<HashMap<Uuid, Book>>,
	choices: RwLock<Option<Choices>>,
	requests: Mutex<Requests>,
	/// The connection of each device on which the records were compared.
	greeted: Mutex<HashMap<Uuid, Timestamp>>,
	/// Library and device, when that device lets this one in as well.
	met: Mutex<HashSet<(Uuid, Uuid)>>,
	/// The same pairs, while everything is fetched from that device.
	fetching: Mutex<HashSet<(Uuid, Uuid)>>,
	pub(super) asked: AtomicU64,
}

/// The digits that both screens show. They come from the root, so a device that
/// claims to be the manager with a root of its own shows other ones.
pub fn code_of(root: RecordId) -> String {
	let hash = blake3::derive_key(
		"wingdrive.org 2026-12-28 library manager code v1",
		root.to_string().as_bytes(),
	);
	let number = u64::from_be_bytes(hash[..8].try_into().expect("eight bytes")) % 1_000_000_000_000;
	let digits = format!("{number:012}");
	format!("{} {} {}", &digits[..4], &digits[4..8], &digits[8..])
}

/// Whether the library already lists `device`.
pub(super) async fn is_registered(library: &Library, device: Uuid) -> Result<bool, sea_orm::DbErr> {
	use crate::infra::db::entities::device;
	use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
	let count = device::Entity::find()
		.filter(device::Column::Uuid.eq(device))
		.count(library.db().conn())
		.await?;
	Ok(count > 0)
}

impl AccessControl {
	pub fn new(key_manager: Arc<KeyManager>, events: Arc<EventBus>) -> Self {
		Self {
			key_manager,
			events,
			signer: OnceCell::new(),
			books: RwLock::default(),
			choices: RwLock::default(),
			requests: Mutex::default(),
			greeted: Mutex::default(),
			met: Mutex::default(),
			fetching: Mutex::default(),
			asked: AtomicU64::new(0),
		}
	}

	/// How often an entry of the network asked. A test sends each message and
	/// checks that this grows, so an entry that forgets to ask is found.
	pub fn times_asked(&self) -> u64 {
		self.asked.load(Ordering::SeqCst)
	}

	/// Notes a connection, and says whether it is another one than before.
	pub(crate) fn is_new_connection(&self, device: Uuid, since: Timestamp) -> bool {
		self.greeted.lock().unwrap().insert(device, since) != Some(since)
	}

	/// The network key of this device, which also signs its records.
	async fn signer(&self) -> Result<&SigningKey, AccessError> {
		self.signer
			.get_or_try_init(|| async {
				let device_key = self.key_manager.get_device_key().await?;
				let identity = NetworkIdentity::from_device_key(&device_key)
					.await
					.map_err(|error| AccessError::Identity(error.to_string()))?;
				Ok(SigningKey::from_bytes(identity.keypair_bytes()))
			})
			.await
	}

	pub async fn own_key(&self) -> Result<Key, AccessError> {
		let signer = self.signer().await?;
		Ok(Key::ed25519(signer.verifying_key().as_bytes()))
	}

	fn book_name(library: Uuid) -> String {
		format!("library_access/book/{library}")
	}

	async fn read_book(&self, library: Uuid) -> Result<Book, AccessError> {
		if let Some(book) = self.books.read().await.get(&library) {
			return Ok(book.clone());
		}
		let mut books = self.books.write().await;
		self.load(&mut books, library).await.cloned()
	}

	async fn load<'a>(
		&self,
		books: &'a mut HashMap<Uuid, Book>,
		library: Uuid,
	) -> Result<&'a mut Book, AccessError> {
		if !books.contains_key(&library) {
			let memory = match self.key_manager.get_secret(&Self::book_name(library)).await {
				Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
					tracing::error!(%library, %error, "The access records of a library are damaged");
					Memory::default()
				}),
				Err(KeyManagerError::KeyNotFound(_)) => Memory::default(),
				Err(error) => return Err(error.into()),
			};
			books.insert(library, Book::from_memory(library, memory));
		}
		Ok(books.get_mut(&library).expect("it was just inserted"))
	}

	/// Changes a book. It is stored before it counts, and the library gets a copy.
	async fn change<T>(
		&self,
		library: &Library,
		change: impl FnOnce(&mut Book) -> Result<T, AccessError>,
	) -> Result<(T, bool), AccessError> {
		let id = library.id();
		let mut books = self.books.write().await;
		let book = self.load(&mut books, id).await?;
		let mut next = book.clone();
		let decided = book.ledger.decision().cloned();
		let result = change(&mut next)?;
		let before = serde_json::to_vec(&book.to_memory()).unwrap_or_default();
		let after = serde_json::to_vec(&next.to_memory())
			.map_err(|error| AccessError::Identity(error.to_string()))?;
		if before == after {
			return Ok((result, false));
		}
		self.key_manager
			.set_secret(&Self::book_name(id), &after)
			.await?;
		*book = next;
		if let Err(error) = copy_to_library(library, &book.ledger).await {
			// The next start writes it again.
			tracing::warn!(library_id = %id, %error, "The library has no copy of its access records");
		}
		let decided_anew = book.ledger.decision().cloned() != decided;
		drop(books);
		if decided_anew {
			self.events.emit(Event::AccessChanged {
				library_id: Some(id),
				device_id: None,
			});
		}
		Ok((result, true))
	}

	/// Brings together what the device and the library know. Runs before a library
	/// that opens can be asked about.
	pub(in crate::library) async fn open(&self, library: &Library) -> Result<(), AccessError> {
		let rows = library
			.db()
			.conn()
			.query_all_raw(Sql::from_string(
				DbBackend::Sqlite,
				"SELECT record, is_root FROM library_access_records",
			))
			.await?;
		let mut records = Vec::new();
		let mut roots = Vec::new();
		for row in rows {
			let text: String = row.try_get("", "record")?;
			if let Some(record) = Record::read(&text) {
				if row.try_get::<bool>("", "is_root")? {
					roots.push(record.clone());
				}
				records.push(record);
			}
		}
		self.change(library, |book| {
			// The device never saw this library: its folder came from elsewhere.
			if let (None, [root]) = (book.ledger.root(), roots.as_slice()) {
				if manager_of(library.id(), root).is_some() {
					book.ledger.trust(root.clone());
				}
			}
			book.ledger.take(records, true);
			Ok(())
		})
		.await?;
		// A backup that is older than the book lacks some, which changes no book.
		let book = self.read_book(library.id()).await?;
		copy_to_library(library, &book.ledger).await?;
		self.apply_standing_choices(library).await
	}

	async fn load_choices(&self) -> Result<Choices, AccessError> {
		if let Some(choices) = self.choices.read().await.as_ref() {
			return Ok(choices.clone());
		}
		let mut slot = self.choices.write().await;
		if slot.is_none() {
			*slot = Some(match self.key_manager.get_secret(CHOICES).await {
				Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
				Err(KeyManagerError::KeyNotFound(_)) => Choices::default(),
				Err(error) => return Err(error.into()),
			});
		}
		Ok(slot.clone().unwrap_or_default())
	}

	async fn store_choice(&self, device: Uuid, choice: Option<Choice>) -> Result<(), AccessError> {
		self.load_choices().await?;
		let mut slot = self.choices.write().await;
		let mut next = slot.clone().unwrap_or_default();
		match choice {
			Some(choice) => next.insert(device, choice),
			None => next.remove(&device),
		};
		if Some(&next) != slot.as_ref() {
			let bytes = serde_json::to_vec(&next)
				.map_err(|error| AccessError::Identity(error.to_string()))?;
			self.key_manager.set_secret(CHOICES, &bytes).await?;
			*slot = Some(next);
		}
		Ok(())
	}

	/// What the user of this device answered about `who`, or `None` before that.
	pub async fn choice(&self, who: &PairedPeer) -> Result<Option<StandingChoice>, AccessError> {
		Ok(self
			.load_choices()
			.await?
			.get(&who.device_id)
			.filter(|choice| choice.pairing_id == who.pairing_id)
			.map(|choice| choice.choice))
	}

	pub async fn choose(
		&self,
		who: &PairedPeer,
		choice: StandingChoice,
	) -> Result<(), AccessError> {
		let stored = Choice {
			pairing_id: who.pairing_id.clone(),
			choice,
		};
		self.store_choice(who.device_id, Some(stored)).await?;
		self.requests
			.lock()
			.unwrap()
			.waiting
			.retain(|w| w.request.device_id != who.device_id || w.root.is_some());
		self.events.emit(Event::AccessChanged {
			library_id: None,
			device_id: Some(who.device_id),
		});
		Ok(())
	}

	/// Forgets what was said about a device whose pairing ended.
	pub async fn forget_device(&self, device: Uuid) {
		if let Err(error) = self.store_choice(device, None).await {
			// It named the old pairing, so it says nothing about a new one.
			tracing::warn!(%device, %error, "The access choice of an unpaired device stays stored");
		}
		self.requests
			.lock()
			.unwrap()
			.waiting
			.retain(|w| w.request.device_id != device);
	}

	/// The role of a paired device in a library, on this device.
	///
	/// A device that has no access itself, like a computer with a restored backup,
	/// gives none: its records may lack the latest revocations. A key store that
	/// does not answer gives none either.
	pub async fn role(&self, who: &PairedPeer, library: Uuid) -> Option<Role> {
		match self.try_role(who, library).await {
			Ok(role) => role,
			Err(error) => {
				tracing::error!(%library, %error, "Refused a device: its access cannot be read");
				None
			}
		}
	}

	/// Notes whether `who` lets this device use a library. Sync skips a device
	/// that still waits for its user: it would refuse every request, and the
	/// failures would hold up the others.
	pub(crate) fn set_met(&self, who: &PairedPeer, library: Uuid, met: bool) {
		let pair = (library, who.device_id);
		let mut all = self.met.lock().unwrap();
		if met {
			all.insert(pair);
		} else {
			all.remove(&pair);
		}
	}

	pub(crate) fn has_met(&self, device: Uuid, library: Uuid) -> bool {
		self.met.lock().unwrap().contains(&(library, device))
	}

	/// Marks that everything is being fetched from `who`, or no longer. Returns
	/// whether that is new.
	pub(crate) fn set_fetching(&self, who: &PairedPeer, library: Uuid, fetching: bool) -> bool {
		let pair = (library, who.device_id);
		let mut all = self.fetching.lock().unwrap();
		if fetching {
			all.insert(pair)
		} else {
			all.remove(&pair)
		}
	}

	/// The grants that `who` and this device have in a library now.
	async fn bond(&self, who: &PairedPeer, library: Uuid) -> Result<Option<Bond>, AccessError> {
		let own = self.own_key().await?;
		let covered = !who.introduced || self.choice(who).await?.is_some();
		let book = self.read_book(library).await?;
		Ok(book.ledger.decision().and_then(|decision| {
			let (_, theirs) = decision.role_and_grant(&Key::of_node(&who.node_id), covered)?;
			let (_, ours) = decision.role_and_grant(&own, true)?;
			Some((theirs, ours))
		}))
	}

	/// Whether everything that `who` changed before it had access was fetched.
	pub(crate) async fn has_fetched(
		&self,
		who: &PairedPeer,
		library: Uuid,
	) -> Result<bool, AccessError> {
		let bond = self.bond(who, library).await?;
		let book = self.read_book(library).await?;
		Ok(bond.is_none() || book.fetched.get(&Key::of_node(&who.node_id)) == bond.as_ref())
	}

	pub(crate) async fn set_fetched(
		&self,
		who: &PairedPeer,
		library: &Library,
	) -> Result<(), AccessError> {
		let bond = self.bond(who, library.id()).await?;
		self.change(library, |book| {
			if let Some(bond) = bond {
				book.fetched.insert(Key::of_node(&who.node_id), bond);
			}
			Ok(())
		})
		.await?;
		Ok(())
	}

	async fn try_role(&self, who: &PairedPeer, library: Uuid) -> Result<Option<Role>, AccessError> {
		let choice = self.choice(who).await?;
		if choice == Some(StandingChoice::Nothing) {
			return Ok(None);
		}
		let own = self.own_key().await?;
		let books = self.books.read().await;
		let loaded;
		let book = match books.get(&library) {
			Some(book) => book,
			None => {
				drop(books);
				loaded = self.read_book(library).await?;
				&loaded
			}
		};
		let Some(decision) = book.ledger.decision() else {
			return Ok(None);
		};
		if decision.role(&own, true).is_none() {
			return Ok(None);
		}
		// An introduction says who a device is, and not that it may see anything.
		let covered = !who.introduced || choice.is_some();
		Ok(decision.role(&Key::of_node(&who.node_id), covered))
	}

	/// Whether this library came from `who`, or `who` was accepted as its manager,
	/// and the records that let this device in are still on their way.
	pub(super) async fn is_joining(&self, who: &PairedPeer, library: Uuid) -> bool {
		let (Ok(own), Ok(book)) = (self.own_key().await, self.read_book(library).await) else {
			return false;
		};
		let let_in = book
			.ledger
			.decision()
			.is_some_and(|decision| decision.role(&own, true).is_some());
		!let_in && book.joined_from == Some(Key::of_node(&who.node_id))
	}

	/// Notes that the user of this device joined a library of `who`.
	pub async fn joined(&self, library: &Library, who: &PairedPeer) -> Result<(), AccessError> {
		let from = Key::of_node(&who.node_id);
		self.change(library, |book| {
			book.joined_from = Some(from);
			Ok(())
		})
		.await?;
		Ok(())
	}

	pub async fn overview(&self, library: Uuid) -> Result<Overview, AccessError> {
		let book = self.read_book(library).await?;
		Ok(Overview {
			decision: book.ledger.decision().cloned(),
			manager_name: book.manager_name(),
			code: book.ledger.root().map(|root| code_of(root.id())),
			made_at: book
				.ledger
				.records()
				.filter_map(|record| Some((record.id(), record.at()?)))
				.collect(),
		})
	}

	/// Whether this device decides about a library, or could without asking the
	/// user to name a manager: no other device is registered in it.
	pub async fn may_manage(&self, library: &Library) -> Result<(), AccessError> {
		let book = self.read_book(library.id()).await?;
		if book.ledger.root().is_some() {
			return book.managed_by(&self.own_key().await?).map(|_| ());
		}
		if book.joined_from.is_some() || has_other_devices(library).await? {
			return Err(AccessError::NoManagerYet);
		}
		Ok(())
	}

	/// Makes this device the first manager of a library that has none.
	///
	/// With `alone`, only when no other device is registered in it: the others
	/// would have to accept the manager first, and their users should know why.
	pub async fn manage(&self, library: &Library, alone: bool) -> Result<(), AccessError> {
		if alone {
			self.may_manage(library).await?;
		}
		let signer = self.signer().await?.clone();
		let own = self.own_key().await?;
		let book = self.read_book(library.id()).await?;
		if book.ledger.root().is_some() {
			return book.managed_by(&own).map(|_| ());
		}
		let name = crate::device::get_current_device_slug();
		let name = library
			.core_context()
			.device_manager
			.config()
			.map_or(name, |config| config.name);
		let first_way = {
			use rand::Rng;
			let mut seed = [0; 32];
			rand::rng().fill_bytes(&mut seed);
			SigningKey::from_bytes(&seed)
		};
		let root = Record::new(
			library.id(),
			Statement::Root {
				manager: own.clone(),
				first_way: Key::ed25519(first_way.verifying_key().as_bytes()),
				name,
			},
		)
		.signed(&signer);
		self.change(library, |book| {
			if book.ledger.root().is_some() {
				return book.managed_by(&own).map(|_| ());
			}
			// A joining library is waiting for its existing manager's records.
			if book.joined_from.is_some() {
				return Err(AccessError::Joining);
			}
			book.ledger.trust(root);
			book.first_way = Some(hex::encode(first_way.to_bytes()));
			Ok(())
		})
		.await?;
		tracing::info!(library_id = %library.id(), "This device manages the access to a library now");
		Ok(())
	}

	/// Gives `subject` a role in a library, or takes its grants back.
	///
	/// Needs a manager. Returns whether anything changed.
	pub async fn set_role(
		&self,
		library: &Library,
		subject: Subject,
		name: &str,
		role: Option<Role>,
	) -> Result<bool, AccessError> {
		let signer = self.signer().await?.clone();
		let own = self.own_key().await?;
		if subject == Subject::Device(own.clone()) {
			return Err(AccessError::OwnDevice);
		}
		let ((), changed) = self
			.change(library, |book| {
				let decision = book.managed_by(&own)?;
				let base = decision.base;
				let (same, other): (Vec<_>, Vec<_>) = decision
					.grants
					.iter()
					.filter(|g| g.subject == subject && g.resource == Resource::Library)
					.partition(|grant| Some(grant.role) == role);
				let mut statements: Vec<_> = other
					.iter()
					.map(|grant| Statement::Revoke {
						base,
						grant: grant.id,
					})
					.collect();
				if let (Some(role), true) = (role, same.is_empty()) {
					let despite = match &subject {
						Subject::Device(key) => decision.removed.get(key).cloned(),
						_ => None,
					};
					statements.push(Statement::Grant {
						base,
						subject,
						resource: Resource::Library,
						role,
						name: name.to_string(),
						despite: despite.unwrap_or_default(),
					});
				}
				let records: Vec<_> = statements
					.into_iter()
					.map(|s| Record::new(library.id(), s).signed(&signer))
					.collect();
				book.ledger.take(records.iter().cloned(), true);
				let has_place = |record: &Record| book.ledger.get(&record.id()).is_some();
				match records.iter().all(has_place) {
					true => Ok(()),
					false => Err(AccessError::Full),
				}
			})
			.await?;
		Ok(changed)
	}

	/// Gives a library to every device that may see everything, once.
	///
	/// A library that already has a grant for a device, also an ended one, was
	/// decided about. Without this, the choice of one computer would undo a
	/// revocation of another one at every start.
	pub(crate) async fn apply_standing_choices(
		&self,
		library: &Library,
	) -> Result<(), AccessError> {
		let choices = self.load_choices().await?;
		let everything = |choice: &Choice| match choice.choice {
			StandingChoice::Everything(role) => Some(role),
			_ => None,
		};
		if !choices.values().any(|choice| everything(choice).is_some()) {
			return Ok(());
		}
		let persistence =
			crate::service::network::device::DevicePersistence::new(self.key_manager.clone());
		let paired = persistence
			.load_paired_devices()
			.await
			.map_err(|error| AccessError::Identity(error.to_string()))?;
		for (device, choice) in &choices {
			let (Some(role), Some(paired)) = (everything(choice), paired.get(device)) else {
				continue;
			};
			let Ok(node) = paired.device_info.network_fingerprint.node_id.parse() else {
				continue;
			};
			let key = Key::of_node(&node);
			let book = self.read_book(library.id()).await?;
			let decided = book.ledger.records().any(|record| {
				matches!(record.statement(library.id()),
					Some(Statement::Grant { subject: Subject::Device(subject), .. }) if *subject == key)
			});
			if decided {
				continue;
			}
			match self.manage(library, true).await {
				Ok(()) => {}
				// Another computer decides about this library.
				Err(AccessError::NotManager(_) | AccessError::NoManagerYet) => return Ok(()),
				Err(error) => return Err(error),
			}
			let name = &paired.device_info.device_name;
			self.set_role(library, Subject::Device(key), name, Some(role))
				.await?;
		}
		Ok(())
	}

	/// Compares the root that `who` follows with the one here, and says whether
	/// both are the same. Another one is a question for the user.
	pub async fn meet(
		&self,
		library: &Library,
		who: &PairedPeer,
		root: Option<Record>,
	) -> Result<bool, AccessError> {
		let id = library.id();
		let book = self.read_book(id).await?;
		let root = root.filter(|root| manager_of(id, root).is_some());
		let known = book.ledger.root().map(Record::id);
		let Some(root) = root else {
			return Ok(known.is_some());
		};
		if known == Some(root.id()) {
			return Ok(true);
		}
		if known.is_none() && self.is_joining(who, id).await {
			self.trust(library, root, Key::of_node(&who.node_id))
				.await?;
			return Ok(true);
		}
		let wanted = self.choice(who).await? != Some(StandingChoice::Nothing);
		if wanted && is_registered(library, who.device_id).await? {
			let question = AccessQuestion::Manager {
				library_id: id,
				library_name: library.name().await,
				code: code_of(root.id()),
				replaces: known.is_some(),
			};
			self.ask(who, question, Some(root));
		}
		Ok(false)
	}

	/// Follows `root`, and learns the other records from the device that has it.
	async fn trust(&self, library: &Library, root: Record, from: Key) -> Result<(), AccessError> {
		self.change(library, |book| {
			book.ledger.trust(root);
			book.joined_from = Some(from);
			book.first_way = None;
			Ok(())
		})
		.await?;
		tracing::info!(library_id = %library.id(), "This device accepted the manager of a library");
		Ok(())
	}

	/// The root and all records of a library, for a device that has access.
	pub async fn records(
		&self,
		library: Uuid,
	) -> Result<(Option<Record>, Vec<Record>), AccessError> {
		let book = self.read_book(library).await?;
		Ok((
			book.ledger.root().cloned(),
			book.ledger.records().cloned().collect(),
		))
	}

	/// Adds records that another device sent. Returns whether anything is new.
	pub async fn take(
		&self,
		library: &Library,
		who: &PairedPeer,
		records: Vec<Record>,
	) -> Result<bool, AccessError> {
		let welcome = self.role(who, library.id()).await.is_some();
		let ((), changed) = self
			.change(library, |book| {
				if book.ledger.root().is_some() {
					book.ledger.take(records, welcome);
				}
				Ok(())
			})
			.await?;
		Ok(changed)
	}

	/// Puts a question to the user of this device, once.
	pub fn ask(&self, who: &PairedPeer, question: AccessQuestion, root: Option<Record>) {
		let request = AccessRequest {
			id: Uuid::new_v4(),
			device_id: who.device_id,
			device_name: who.device_name.clone(),
			at: Timestamp::now(),
			question,
		};
		{
			let mut requests = self.requests.lock().unwrap();
			let refused = root
				.as_ref()
				.is_some_and(|root| requests.refused.contains(&root.id()));
			let known = requests.waiting.iter().any(|w| {
				w.request.device_id == who.device_id && w.request.question == request.question
			});
			let of_one = requests
				.waiting
				.iter()
				.filter(|w| w.request.device_id == who.device_id)
				.count();
			if refused
				|| known
				|| of_one >= MAX_REQUESTS_OF_ONE
				|| requests.waiting.len() >= MAX_REQUESTS
			{
				return;
			}
			requests.waiting.push(Waiting {
				request: request.clone(),
				from: Key::of_node(&who.node_id),
				root,
			});
		}
		tracing::info!(device_id = %who.device_id, question = ?request.question, "A device waits for an answer about access");
		self.events.emit(Event::AccessRequested { request });
	}

	pub fn requests(&self) -> Vec<AccessRequest> {
		let requests = self.requests.lock().unwrap();
		requests.waiting.iter().map(|w| w.request.clone()).collect()
	}

	/// Takes a request off the list. A yes to a manager is carried out here.
	pub async fn answer(
		&self,
		context: &crate::context::CoreContext,
		id: Uuid,
		yes: bool,
	) -> Result<AccessRequest, AccessError> {
		let waiting = {
			let mut requests = self.requests.lock().unwrap();
			let at = requests.waiting.iter().position(|w| w.request.id == id);
			let waiting = requests.waiting.remove(at.ok_or(AccessError::RequestGone)?);
			if let (Some(root), false) = (&waiting.root, yes) {
				requests.refused.insert(root.id());
			}
			waiting
		};
		let from = waiting.from;
		if let (AccessQuestion::Manager { library_id, .. }, Some(root), true) =
			(&waiting.request.question, waiting.root, yes)
		{
			let library = context
				.get_library(*library_id)
				.await
				.ok_or(AccessError::RequestGone)?;
			self.trust(&library, root, from).await?;
		}
		self.events.emit(Event::AccessChanged {
			library_id: None,
			device_id: Some(waiting.request.device_id),
		});
		Ok(waiting.request)
	}

	/// The revocations of what `who` had, so that it can be told.
	pub(crate) async fn revocations_of(
		&self,
		who: &PairedPeer,
		library: Uuid,
	) -> Result<Vec<Record>, AccessError> {
		let book = self.read_book(library).await?;
		let subject = Subject::Device(Key::of_node(&who.node_id));
		let was_theirs = |grant: &RecordId| {
			let record = book.ledger.get(grant);
			matches!(record.and_then(|record| record.statement(library)),
				Some(Statement::Grant { subject: of, .. }) if *of == subject)
		};
		Ok(book
			.ledger
			.records()
			.filter(|record| {
				matches!(record.statement(library),
					Some(Statement::Revoke { grant, .. }) if was_theirs(grant))
			})
			.cloned()
			.collect())
	}

	/// Where the role of a paired device in a library comes from.
	pub async fn given(&self, who: &PairedPeer, library: Uuid) -> Result<Given, AccessError> {
		let choice = self.choice(who).await?;
		let covered = match choice {
			Some(StandingChoice::Nothing) => false,
			Some(_) => true,
			None => !who.introduced,
		};
		let key = Key::of_node(&who.node_id);
		let book = self.read_book(library).await?;
		let Some(decision) = book.ledger.decision() else {
			return Ok(Given::default());
		};
		let manages = decision.managers.contains(&key);
		Ok(Given {
			by_name: match manages {
				true => Some(Role::Manager),
				false => decision.named(&key),
			},
			by_switch: decision.by_switch(&key, covered).map(|(role, _)| role),
		})
	}
}

async fn has_other_devices(library: &Library) -> Result<bool, AccessError> {
	use crate::infra::db::entities::device;
	use sea_orm::{ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter};
	let own = library.core_context().device_manager.device_id();
	let own = own.map_err(|error| AccessError::Identity(error.to_string()))?;
	let others = device::Entity::find()
		.filter(device::Column::Uuid.ne(own))
		.count(library.db().conn())
		.await?;
	Ok(others > 0)
}

/// Writes the records into the library, where its backups find them.
async fn copy_to_library(library: &Library, ledger: &Ledger) -> Result<(), sea_orm::DbErr> {
	let root = ledger.root().map(Record::id);
	let transaction = library.db().conn().begin().await?;
	transaction
		.execute_unprepared("DELETE FROM library_access_records")
		.await?;
	for record in ledger.records() {
		transaction
			.execute_raw(Sql::from_sql_and_values(
				DbBackend::Sqlite,
				"INSERT INTO library_access_records (id, record, is_root) VALUES (?, ?, ?)",
				[
					record.id().to_string().into(),
					record.text().into(),
					(Some(record.id()) == root).into(),
				],
			))
			.await?;
	}
	transaction.commit().await
}
