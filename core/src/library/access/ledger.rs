//! # The records of one library
//!
//! A set that only grows. Taking a record that is known changes nothing, and a
//! record comes with its own proof, so it does not matter which device brings it.
//! What keeps the set small is not allowed to matter either: a record that takes
//! access away is never dropped for a limit.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
	decide::{decide, Decision, Records},
	record::{Key, Record, RecordId, Statement},
};

/// How many records without a known signer are kept. Most come from a later
/// version, or from a manager whose own grant is still on its way.
const MAX_UNKNOWN: usize = 256;

/// Records of managers beyond this are refused. Each costs a signature check.
const MAX_RECORDS: usize = 20_000;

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
		ledger.take(
			stored.records.iter().filter_map(|text| Record::read(text)),
			true,
		);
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
		let backed = |id: &RecordId| decision.as_ref().is_some_and(|d| d.backed.contains(id));
		let is_known = |id: &RecordId| self.records.contains_key(id);
		let (mut kept, strangers): (BTreeSet<RecordId>, BTreeSet<RecordId>) =
			next.keys().partition(|id| backed(id));
		if kept.len() > MAX_RECORDS {
			tracing::error!(library = %self.library, "Too many access records; new ones are refused");
			kept.retain(is_known);
		}
		// Known ones first, so that new ones cannot push them out.
		let (known, new): (Vec<_>, Vec<_>) = strangers.into_iter().partition(is_known);
		let new = if welcome { new } else { Vec::new() };
		kept.extend(known.into_iter().chain(new).take(MAX_UNKNOWN));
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
