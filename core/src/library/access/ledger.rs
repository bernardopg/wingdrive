//! # The records of one library
//!
//! A set that only grows. Taking a record that is known changes nothing, and a
//! record comes with its own proof, so it does not matter which device brings it.
//!
//! What keeps the set small must not decide anything either. A manager that was
//! removed still has a say, because it may take access away, so a thief can sign
//! as many records as they like. Each key therefore fills a share of its own and
//! never the one of another key, and what gives access takes no place from what
//! ends it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
	decide::{decide, Decision, Records},
	record::{Key, Record, RecordId, Statement},
};

/// How many records without a known signer are kept, together with the bytes of
/// one share. Most come from a later version, or from a manager whose own grant is
/// still on its way.
const MAX_UNKNOWN: usize = 256;

/// The share of one key: this many records that end something, and as many others.
/// Each costs a signature check at every start.
const MAX_OF_ONE: usize = 4_000;

/// The same share in bytes. One recovery may be 128 KiB long.
const MAX_BYTES_OF_ONE: usize = 4 * 1024 * 1024;

/// What a device remembers about the access to one library.
#[derive(Clone, Debug, Default)]
pub struct Ledger {
	library: Uuid,
	/// The root this device trusts. Chosen by its user, never by a record.
	root: Option<RecordId>,
	records: Records,
	decision: Option<Decision>,
}

/// A ledger as it is stored.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stored {
	pub root: Option<RecordId>,
	pub records: Vec<String>,
}

/// What each key signed so far, apart for what ends something and for the rest.
#[derive(Default)]
struct Shares(BTreeMap<(Key, bool), (usize, usize)>);

impl Shares {
	/// Counts a record for every key in `signers`. Returns whether one of them has
	/// room for it. With `in_any_case` it does not need any.
	fn add(
		&mut self,
		record: &Record,
		ends_something: bool,
		signers: &[&Key],
		in_any_case: bool,
	) -> bool {
		let size = record.text().len();
		let shares: Vec<_> = signers
			.iter()
			.map(|key| ((*key).clone(), ends_something))
			.collect();
		let has_room = shares.iter().any(|share| {
			let (records, bytes) = self.0.get(share).copied().unwrap_or_default();
			records < MAX_OF_ONE && bytes + size <= MAX_BYTES_OF_ONE
		});
		if !has_room && !in_any_case {
			return false;
		}
		for share in shares {
			let (records, bytes) = self.0.entry(share).or_default();
			*records += 1;
			*bytes += size;
		}
		true
	}
}

/// The manager that a root record names, if the record is one.
pub fn manager_of(library: Uuid, root: &Record) -> Option<&Key> {
	match root.statement(library)? {
		Statement::Root { manager, .. } if root.is_signed_by(manager) => Some(manager),
		_ => None,
	}
}

impl Ledger {
	pub fn new(library: Uuid) -> Self {
		Self {
			library,
			..Default::default()
		}
	}

	pub fn load(library: Uuid, stored: &Stored) -> Self {
		let mut ledger = Self::new(library);
		ledger.root = stored.root;
		let records = stored.records.iter().filter_map(|text| Record::read(text));
		// All of them had a place already.
		ledger.records = records.map(|record| (record.id(), record)).collect();
		ledger.decision = ledger
			.root
			.and_then(|root| decide(library, root, &ledger.records));
		ledger
	}

	pub fn store(&self) -> Stored {
		Stored {
			root: self.root,
			records: self.texts().collect(),
		}
	}

	/// The name that the first manager gave itself. For people to read.
	pub fn manager_name(&self) -> Option<&str> {
		match self.root()?.statement(self.library)? {
			Statement::Root { name, .. } => Some(name),
			_ => None,
		}
	}

	pub fn root(&self) -> Option<&Record> {
		self.records.get(&self.root?)
	}

	/// Follows `root` from now on. Records of another root stay and mean nothing.
	pub fn trust(&mut self, root: Record) {
		self.root = Some(root.id());
		self.take([root], true);
	}

	pub fn decision(&self) -> Option<&Decision> {
		self.decision.as_ref()
	}

	pub fn records(&self) -> impl Iterator<Item = &Record> {
		self.records.values()
	}

	pub fn get(&self, id: &RecordId) -> Option<&Record> {
		self.records.get(id)
	}

	pub fn texts(&self) -> impl Iterator<Item = String> + '_ {
		self.records.values().map(Record::text)
	}

	/// Adds records and returns whether anything is new.
	///
	/// `welcome` says that the device which brings them has access. From another
	/// one only records count that are signed by somebody who has a say here: it
	/// may bring its own grant, and nothing else gets a place.
	pub fn take(&mut self, records: impl IntoIterator<Item = Record>, welcome: bool) -> bool {
		let mut next = self.records.clone();
		for record in records {
			next.entry(record.id())
				.and_modify(|known| known.join(&record))
				.or_insert(record);
		}
		let decision = self.root.and_then(|root| decide(self.library, root, &next));
		if let Some(decision) = &decision {
			for record in next.values_mut() {
				record.shed_signatures(|key| decision.voices.contains(key));
			}
		}
		let is_known = |id: &RecordId| self.records.contains_key(id);
		let voices = decision.as_ref().map(|decision| &decision.voices);
		// Known ones first, so that new ones cannot push them out.
		let mut all: Vec<_> = next
			.values()
			.map(|record| (!record.ends_something(self.library), record))
			.collect();
		all.sort_by_key(|(gives, record)| (*gives, !is_known(&record.id())));
		let mut kept = BTreeSet::new();
		// Who listed a record to stay. The owner lists the good grants of a stolen
		// device, and what its thief signed must not keep them out.
		let mut listed: BTreeMap<RecordId, BTreeSet<&Key>> = BTreeMap::new();
		let mut shares = Shares::default();
		let mut strangers = (0, 0);
		let mut refused = 0;
		for (gives, record) in all {
			let id = record.id();
			let signers: Vec<_> = record
				.signers()
				.filter(|key| voices.is_some_and(|voices| voices.contains(*key)))
				.collect();
			let has_place = if Some(id) == self.root {
				true
			} else if signers.is_empty() {
				let (count, bytes) = (strangers.0 + 1, strangers.1 + record.text().len());
				let has_place =
					(welcome || is_known(&id)) && count <= MAX_UNKNOWN && bytes <= MAX_BYTES_OF_ONE;
				if has_place {
					strangers = (count, bytes);
				}
				has_place
			} else {
				let by_another = |keys: &BTreeSet<&Key>| keys.iter().any(|k| !signers.contains(k));
				let in_any_case = is_known(&id) || listed.get(&id).is_some_and(by_another);
				let has_place = shares.add(record, !gives, &signers, in_any_case);
				refused += usize::from(!has_place);
				has_place
			};
			if !has_place {
				continue;
			}
			kept.insert(id);
			for stays in record.keeps(self.library) {
				listed.entry(*stays).or_default().extend(&signers);
			}
		}
		if refused > 0 {
			tracing::warn!(library = %self.library, refused, "A key signed more access records than it has room for");
		}
		next.retain(|id, _| kept.contains(id));

		let changed = next.len() != self.records.len()
			|| next
				.iter()
				.zip(&self.records)
				.any(|((_, new), (_, old))| new.digest() != old.digest());
		if changed {
			// Without a record that was left out the answer can be another one.
			self.decision = self.root.and_then(|root| decide(self.library, root, &next));
			self.records = next;
		} else if self.decision.is_none() {
			self.decision = decision;
		}
		changed
	}
}
