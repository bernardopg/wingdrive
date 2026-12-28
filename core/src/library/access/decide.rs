//! # Who may use a library, from a set of records
//!
//! [`decide`] is a pure function of the records and of the root that this device
//! trusts. It never asks a clock, and the order in which records arrived is not
//! part of its input, because devices hear about changes in different orders and
//! a thief writes any date. Two devices with the same records therefore agree.
//!
//! What gives access counts only when it is certain. What takes access away
//! counts as soon as it is possible. So where the records leave two readings,
//! somebody loses access and nobody gains any:
//!
//! - A revocation and the removal of a manager count when a key signed them that
//!   was ever a manager, also one that was removed since. A removed manager can
//!   go on taking access away, and can give none.
//! - What a removed manager signed as a manager counts only when every removal
//!   lists it, and so does what a replaced recovery way signed.
//! - Naming a manager and changing the recovery ways need two managers, or one
//!   and an existing way. Only the first way has a single manager and the key
//!   that the root set aside for it.
//!
//! A recovery starts a new epoch. Nothing from before it counts but the grants
//! that it lists.

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;

use super::record::{Key, Record, RecordId, Resource, Role, Statement, Subject, Way, WayId};

/// The records of a library, by ID.
pub type Records = BTreeMap<RecordId, Record>;

/// Recoveries that build on each other. Each one took a signature of a way that
/// the owner holds, so a longer chain is an attack on the time this takes.
const MAX_RECOVERIES: usize = 256;

/// A grant that counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
	pub id: RecordId,
	pub subject: Subject,
	pub resource: Resource,
	pub role: Role,
	pub name: String,
}

/// What a set of records means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
	/// The root, or the recovery that counts now. New records build on it.
	pub base: RecordId,
	/// How often the library was recovered.
	pub recoveries: usize,
	/// Managers in office.
	pub managers: BTreeSet<Key>,
	/// Recovery ways that work, the one that wins first.
	pub ways: Vec<Way>,
	pub grants: Vec<Grant>,
	/// Removals per key that was a manager. A new grant to it has to name them.
	pub removed: BTreeMap<Key, Vec<RecordId>>,
	/// Every key that had a say at some time. What they signed is kept, because it
	/// may take access away.
	pub voices: BTreeSet<Key>,
	/// Ways that ended here or in a recovery that led here.
	ended: BTreeSet<WayId>,
}

impl Decision {
	/// The role of the device with `key` in the whole library.
	///
	/// `paired` says whether a grant for every paired device covers it.
	pub fn role(&self, key: &Key, paired: bool) -> Option<Role> {
		self.role_and_grant(key, paired).map(|(role, _)| role)
	}

	/// The role with the grant that gives it. A manager has none.
	///
	/// The larger role counts. A smaller one that names the device is no limit to
	/// what every paired device has: ending it would give more, and other devices
	/// of the library would see it differently.
	pub fn role_and_grant(&self, key: &Key, paired: bool) -> Option<(Role, Option<RecordId>)> {
		if self.managers.contains(key) {
			return Some((Role::Manager, None));
		}
		let named = self.largest(|subject| matches!(subject, Subject::Device(of) if of == key));
		let by_switch = self.by_switch(key, paired);
		named.max(by_switch).map(|(role, id)| (role, Some(id)))
	}

	/// What a grant that names the device gives it.
	pub fn named(&self, key: &Key) -> Option<Role> {
		self.largest(|subject| matches!(subject, Subject::Device(of) if of == key))
			.map(|(role, _)| role)
	}

	/// What the grant for every paired device gives this one. `paired` says whether
	/// it covers it.
	pub fn by_switch(&self, key: &Key, paired: bool) -> Option<(Role, RecordId)> {
		// A manager that was removed gets nothing by being paired.
		(paired && !self.removed.contains_key(key))
			.then(|| self.largest(|subject| *subject == Subject::EveryPaired))
			.flatten()
	}

	fn largest(&self, subject: impl Fn(&Subject) -> bool) -> Option<(Role, RecordId)> {
		self.grants
			.iter()
			.filter(|grant| grant.resource == Resource::Library && subject(&grant.subject))
			.map(|grant| (grant.role, grant.id))
			.max()
	}
}

/// What ends signatures that were good. Each entry has what the ending record
/// lists, and a signature stays good only when all of them list its record.
#[derive(Default)]
struct Limits<'a> {
	removals: BTreeMap<&'a Key, Vec<(RecordId, &'a BTreeSet<RecordId>)>>,
	revoked: BTreeSet<RecordId>,
	ends: BTreeMap<WayId, Vec<&'a BTreeSet<RecordId>>>,
}

/// What counts under some limits.
#[derive(Default, Clone)]
struct Standing {
	managers: BTreeSet<Key>,
	ways: BTreeMap<WayId, Way>,
	grants: BTreeSet<RecordId>,
	ends: BTreeSet<RecordId>,
}

/// The records that build on one root or one recovery.
struct Epoch<'a> {
	library: Uuid,
	base: RecordId,
	managers: BTreeSet<Key>,
	ways: Vec<Way>,
	first_way: Option<&'a Key>,
	kept: Vec<(&'a Record, &'a Statement)>,
	said: Vec<(&'a Record, &'a Statement)>,
}

/// Reads the records from `root` on. `None` when the root is not among them.
pub fn decide(library: Uuid, root: RecordId, records: &Records) -> Option<Decision> {
	let record = records.get(&root)?;
	let Some(Statement::Root {
		manager, first_way, ..
	}) = record.statement(library)
	else {
		return None;
	};
	if !record.is_signed_by(manager) {
		return None;
	}
	let epoch = Epoch {
		library,
		base: root,
		managers: BTreeSet::from([manager.clone()]),
		ways: Vec::new(),
		first_way: Some(first_way),
		kept: Vec::new(),
		said: said_after(library, root, records),
	};
	Some(epoch.settle(records, 0))
}

fn said_after(library: Uuid, after: RecordId, records: &Records) -> Vec<(&Record, &Statement)> {
	records
		.values()
		.filter_map(|record| Some((record, record.statement(library)?)))
		.filter(|(_, statement)| match statement {
			Statement::Root { .. } => false,
			Statement::Grant { base, .. }
			| Statement::Revoke { base, .. }
			| Statement::RemoveManager { base, .. }
			| Statement::AddWay { base, .. }
			| Statement::EndWay { base, .. }
			| Statement::Recover { base, .. } => *base == after,
		})
		.collect()
}

/// Whether enough keys of a way signed. `apart` cannot be one of them: the
/// second yes must come from somebody else.
fn reached(way: &Way, record: &Record, apart: Option<&Key>) -> bool {
	let signed = |key: &&Key| Some(*key) != apart && record.is_signed_by(key);
	way.rank().is_some() && way.keys.iter().filter(signed).count() >= way.needed
}

impl<'a> Epoch<'a> {
	fn managers_behind<'r>(
		&self,
		record: &'r Record,
		standing: &Standing,
		limits: &Limits,
	) -> Vec<&'r Key> {
		record
			.signers()
			.filter(|key| standing.managers.contains(*key))
			.filter(|key| {
				limits
					.removals
					.get(key)
					.is_none_or(|all| all.iter().all(|(_, keeps)| keeps.contains(&record.id())))
			})
			.collect()
	}

	/// Whether a change of who controls the library has the two yes it needs.
	///
	/// A manager together with a recovery way counts also after that manager was
	/// removed. Nobody can add such a record later without the way, and otherwise
	/// a thief could undo the ways of the owner with an empty removal list. For
	/// the same reason the end of a way does not care about removals: an old
	/// phrase must not come back.
	fn approved(&self, record: &Record, standing: &Standing, limits: &Limits) -> bool {
		let ends = match record.statement(self.library) {
			// Replacing a phrase takes that phrase, so its own end does not undo it.
			Some(Statement::EndWay { way, .. }) => Some(*way),
			_ => None,
		};
		let named: Vec<&Key> = record
			.signers()
			.filter(|key| standing.managers.contains(*key))
			.collect();
		let two = match ends {
			Some(_) => named.len(),
			None => self.managers_behind(record, standing, limits).len(),
		} >= 2;
		two || named.iter().any(|manager| {
			standing.ways.iter().any(|(id, way)| {
				let still_good = Some(*id) == ends
					|| limits
						.ends
						.get(id)
						.is_none_or(|all| all.iter().all(|keeps| keeps.contains(&record.id())));
				still_good && reached(way, record, Some(manager))
			})
		})
	}

	/// The one record that adds the first way without a second yes.
	fn first_way(&self) -> Option<RecordId> {
		let key = self.first_way?;
		let mut signed = self.said.iter().filter(|(record, statement)| {
			matches!(statement, Statement::AddWay { .. })
				&& record.is_signed_by(key)
				&& self.managers.iter().any(|m| record.is_signed_by(m))
		});
		let (first, _) = signed.next()?;
		// The key signs once. Two records mean that somebody copied it.
		signed.next().is_none().then(|| first.id())
	}

	/// Everything that counts under `limits`, from the managers of the base on.
	fn standing(&self, limits: &Limits) -> Standing {
		let first_way = self.first_way();
		let mut standing = Standing {
			managers: self.managers.clone(),
			ways: self.ways.iter().map(|w| (w.id(), w.clone())).collect(),
			..Default::default()
		};
		let mut waiting: Vec<_> = self.said.iter().collect();
		loop {
			let before = waiting.len();
			waiting.retain(|(record, statement)| {
				let id = record.id();
				let counts = match statement {
					Statement::Grant { .. } if limits.revoked.contains(&id) => false,
					Statement::Grant {
						role: Role::Manager,
						subject: Subject::Device(_),
						resource: Resource::Library,
						..
					} => self.approved(record, &standing, limits),
					Statement::Grant {
						role: Role::Manager,
						..
					} => false,
					Statement::Grant { .. } => {
						!self.managers_behind(record, &standing, limits).is_empty()
					}
					Statement::AddWay { .. } => {
						first_way == Some(id) || self.approved(record, &standing, limits)
					}
					Statement::EndWay { .. } => self.approved(record, &standing, limits),
					_ => false,
				};
				if !counts {
					return true;
				}
				match statement {
					Statement::Grant {
						role: Role::Manager,
						subject: Subject::Device(key),
						..
					} => {
						standing.managers.insert(key.clone());
					}
					Statement::Grant { .. } => {
						standing.grants.insert(id);
					}
					Statement::AddWay { way, .. } => {
						standing.ways.insert(way.id(), way.clone());
					}
					_ => {
						standing.ends.insert(id);
					}
				}
				false
			});
			if waiting.len() == before {
				return standing;
			}
		}
	}

	fn settle(self, records: &'a Records, recoveries: usize) -> Decision {
		// Whoever was ever a manager may take access away, whatever happened since.
		let ever = self.standing(&Limits::default());
		let had_a_say = |record: &Record| record.signers().any(|k| ever.managers.contains(k));
		let mut limits = Limits::default();
		for (record, statement) in self.said.iter().filter(|(record, _)| had_a_say(record)) {
			match statement {
				Statement::Revoke { grant, .. } => {
					limits.revoked.insert(*grant);
				}
				Statement::RemoveManager { manager, keeps, .. }
					if ever.managers.contains(manager) =>
				{
					let all = limits.removals.entry(manager).or_default();
					all.push((record.id(), keeps));
				}
				_ => {}
			}
		}

		// The end of a way can depend on a record that the end of another way undoes.
		// So first only the ends that are certain limit anything, then all that are
		// possible, until both agree or a circle is left.
		let mut certain = BTreeSet::new();
		let (gives, takes) = loop {
			limits.ends = self.ends(&certain);
			let possible = self.standing(&limits).ends;
			limits.ends = self.ends(&possible);
			let strict = self.standing(&limits);
			if strict.ends == certain {
				break (strict, possible);
			}
			certain = strict.ends;
		};
		let ended: BTreeSet<WayId> = self.ends(&takes).into_keys().collect();
		let mut ways: Vec<Way> = gives
			.ways
			.iter()
			.filter(|(id, way)| !ended.contains(id) && way.rank().is_some())
			.map(|(_, way)| way.clone())
			.collect();
		ways.sort_by_key(|way| (way.rank(), way.id()));

		let mut voices = ever.managers.clone();
		voices.extend(ever.ways.values().flat_map(|way| way.keys.iter().cloned()));
		voices.extend(self.first_way.cloned());

		// The way that wins is looked at last. It loses only against a recovery
		// after which it was replaced: then somebody found the old phrase.
		let mut taken_over: Option<Decision> = None;
		let mut attempts: Vec<_> = self
			.said
			.iter()
			.filter_map(|(record, statement)| {
				let Statement::Recover { way, .. } = statement else {
					return None;
				};
				let used = ways.iter().find(|known| known.id() == *way)?;
				reached(used, record, None).then_some((used.rank(), record.id(), *way, *statement))
			})
			.collect();
		attempts.sort_by_key(|(rank, id, ..)| std::cmp::Reverse((*rank, *id)));
		for (_, id, way, statement) in attempts {
			let Statement::Recover {
				managers,
				ways,
				keeps,
				..
			} = statement
			else {
				continue;
			};
			let replaced = taken_over
				.as_ref()
				.is_some_and(|other| other.ended.contains(&way));
			if replaced || managers.is_empty() || recoveries >= MAX_RECOVERIES {
				continue;
			}
			let next = Epoch {
				library: self.library,
				base: id,
				managers: managers.clone(),
				ways: ways.clone(),
				first_way: None,
				kept: keeps
					.iter()
					.filter_map(|id| records.get(id))
					.filter_map(|record| Some((record, record.statement(self.library)?)))
					.collect(),
				said: said_after(self.library, id, records),
			}
			.settle(records, recoveries + 1);
			if let Some(other) = taken_over.replace(next) {
				voices.extend(other.voices);
			}
		}
		if let Some(mut decision) = taken_over {
			decision.voices.extend(voices);
			decision.ended.extend(ended);
			return decision;
		}

		let removed: BTreeMap<Key, Vec<RecordId>> = limits
			.removals
			.iter()
			.map(|(key, all)| ((*key).clone(), all.iter().map(|(id, _)| *id).collect()))
			.collect();
		let grants = self
			.said
			.iter()
			.filter(|(record, _)| gives.grants.contains(&record.id()))
			.chain(
				self.kept
					.iter()
					.filter(|(record, _)| !limits.revoked.contains(&record.id())),
			)
			.filter_map(|(record, statement)| match statement {
				Statement::Grant {
					subject,
					resource,
					role,
					name,
					despite,
					..
				} if *role < Role::Manager => {
					// A grant to a manager that was removed may be older than its removal.
					let outlived = match subject {
						Subject::Device(key) => limits.removals.get(key).is_none_or(|all| {
							all.iter().all(|(removal, keeps)| {
								keeps.contains(&record.id()) || despite.contains(removal)
							})
						}),
						_ => true,
					};
					outlived.then(|| Grant {
						id: record.id(),
						subject: subject.clone(),
						resource: resource.clone(),
						role: *role,
						name: name.clone(),
					})
				}
				_ => None,
			})
			.collect();
		Decision {
			base: self.base,
			recoveries,
			managers: gives
				.managers
				.into_iter()
				.filter(|key| !removed.contains_key(key))
				.collect(),
			ways,
			grants,
			removed,
			voices,
			ended,
		}
	}

	/// What the records in `ids` end.
	fn ends(&self, ids: &BTreeSet<RecordId>) -> BTreeMap<WayId, Vec<&'a BTreeSet<RecordId>>> {
		let mut ends: BTreeMap<_, Vec<_>> = BTreeMap::new();
		for (record, statement) in &self.said {
			if let Statement::EndWay { way, keeps, .. } = statement {
				if ids.contains(&record.id()) {
					ends.entry(*way).or_default().push(keeps);
				}
			}
		}
		ends
	}
}

#[cfg(test)]
#[path = "decide_tests.rs"]
mod tests;
