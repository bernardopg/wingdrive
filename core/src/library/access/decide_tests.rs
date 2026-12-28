//! Every case runs its records in many orders, one by one and repeated, and all
//! orders have to give the same decision.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::SigningKey;
use rand::{rngs::StdRng, seq::SliceRandom, RngExt, SeedableRng};
use uuid::Uuid;

use super::{super::ledger::Ledger, *};

const LIBRARY: Uuid = Uuid::from_u128(0x11b);

/// A key by its name, the same in each run.
fn secret(name: &str) -> SigningKey {
	SigningKey::from_bytes(blake3::hash(name.as_bytes()).as_bytes())
}

fn key(name: &str) -> Key {
	Key::ed25519(secret(name).verifying_key().as_bytes())
}

fn say(statement: Statement, signers: &[&str]) -> Record {
	signers
		.iter()
		.fold(Record::new(LIBRARY, statement), |record, name| {
			record.signed(&secret(name))
		})
}

fn root(manager: &str) -> Record {
	let statement = Statement::Root {
		manager: key(manager),
		first_way: key("once"),
		name: String::new(),
	};
	say(statement, &[manager])
}

fn grant(base: &Record, subject: Subject, role: Role, signers: &[&str]) -> Record {
	regrant(base, subject, role, &[], signers)
}

fn regrant(
	base: &Record,
	subject: Subject,
	role: Role,
	despite: &[&Record],
	signers: &[&str],
) -> Record {
	let statement = Statement::Grant {
		base: base.id(),
		subject,
		resource: Resource::Library,
		role,
		name: String::new(),
		despite: despite.iter().map(|record| record.id()).collect(),
	};
	say(statement, signers)
}

fn device(name: &str) -> Subject {
	Subject::Device(key(name))
}

fn revoke(base: &Record, grant: &Record, signers: &[&str]) -> Record {
	let statement = Statement::Revoke {
		base: base.id(),
		grant: grant.id(),
	};
	say(statement, signers)
}

fn ids(records: &[&Record]) -> BTreeSet<RecordId> {
	records.iter().map(|record| record.id()).collect()
}

fn remove(base: &Record, manager: &str, keeps: &[&Record], signers: &[&str]) -> Record {
	let statement = Statement::RemoveManager {
		base: base.id(),
		manager: key(manager),
		keeps: ids(keeps),
	};
	say(statement, signers)
}

fn way(form: &str, keys: &[&str], needed: usize) -> Way {
	Way {
		form: form.into(),
		keys: keys.iter().map(|name| key(name)).collect(),
		needed,
	}
}

fn phrase(name: &str) -> Way {
	way("phrase", &[name], 1)
}

fn add_way(base: &Record, way: Way, signers: &[&str]) -> Record {
	let base = base.id();
	say(Statement::AddWay { base, way }, signers)
}

fn end_way(base: &Record, way: &Way, keeps: &[&Record], signers: &[&str]) -> Record {
	let statement = Statement::EndWay {
		base: base.id(),
		way: way.id(),
		keeps: ids(keeps),
	};
	say(statement, signers)
}

fn recover(
	base: &Record,
	used: &Way,
	managers: &[&str],
	ways: &[Way],
	keeps: &[&Record],
	signers: &[&str],
) -> Record {
	let statement = Statement::Recover {
		base: base.id(),
		way: used.id(),
		managers: managers.iter().map(|name| key(name)).collect(),
		ways: ways.to_vec(),
		keeps: ids(keeps),
	};
	say(statement, signers)
}

fn after(root: &Record, order: &[&Record], one_by_one: bool) -> Decision {
	let mut ledger = Ledger::new(LIBRARY);
	ledger.trust(root.clone());
	if one_by_one {
		for record in order {
			ledger.take([(*record).clone()], true);
		}
	} else {
		// Through the text, as it comes from storage or from another device.
		let read = |record: &&Record| Record::read(&record.text()).unwrap();
		ledger.take(order.iter().map(read), true);
	}
	ledger.decision().unwrap().clone()
}

/// Every order of up to five records, and 100 random ones of more.
fn orders<'a>(records: &[&'a Record]) -> Vec<Vec<&'a Record>> {
	fn permute<'a>(at: usize, now: &mut Vec<&'a Record>, all: &mut Vec<Vec<&'a Record>>) {
		if at == now.len() {
			return all.push(now.clone());
		}
		for other in at..now.len() {
			now.swap(at, other);
			permute(at + 1, now, all);
			now.swap(at, other);
		}
	}
	let mut all = Vec::new();
	if records.len() <= 5 {
		permute(0, &mut records.to_vec(), &mut all);
	} else {
		let mut random = StdRng::seed_from_u64(7);
		for _ in 0..100 {
			let mut order = records.to_vec();
			order.shuffle(&mut random);
			all.push(order);
		}
	}
	all
}

/// The decision about these records, after a check that no order changes it.
fn decided(root: &Record, records: &[&Record]) -> Decision {
	let expected = after(root, records, false);
	for order in orders(records) {
		assert_eq!(after(root, &order, true), expected, "one by one");
		let twice: Vec<_> = order.iter().chain(&order).copied().collect();
		assert_eq!(after(root, &twice, true), expected, "repeated");
	}
	expected
}

fn roles(decision: &Decision, names: &[&str]) -> String {
	names
		.iter()
		.map(|name| match decision.role(&key(name), false) {
			Some(role) => format!("{name}:{role}"),
			None => format!("{name}:-"),
		})
		.collect::<Vec<_>>()
		.join(" ")
}

#[test]
fn a_manager_grants_and_revokes_and_a_revocation_is_final() {
	let root = root("laptop");
	let phone = grant(&root, device("phone"), Role::Editor, &["laptop"]);
	let tv = grant(&root, device("tv"), Role::Viewer, &["laptop"]);
	let end = revoke(&root, &phone, &["laptop"]);
	let state = decided(&root, &[&phone, &tv]);
	assert_eq!(
		roles(&state, &["laptop", "phone", "tv", "friend"]),
		"laptop:manager phone:editor tv:viewer friend:-"
	);
	let state = decided(&root, &[&phone, &tv, &end]);
	assert_eq!(roles(&state, &["phone", "tv"]), "phone:- tv:viewer");
	// New access takes a new grant.
	let again = grant(&root, device("phone"), Role::Viewer, &["laptop"]);
	let state = decided(&root, &[&phone, &tv, &end, &again]);
	assert_eq!(roles(&state, &["phone", "tv"]), "phone:viewer tv:viewer");
}

#[test]
fn only_a_manager_gives_access() {
	let root = root("laptop");
	let phone = grant(&root, device("phone"), Role::Editor, &["laptop"]);
	let own = grant(&root, device("thief"), Role::Editor, &["thief"]);
	let by_editor = grant(&root, device("friend"), Role::Viewer, &["phone"]);
	let nobody = grant(&root, device("tv"), Role::Viewer, &[]);
	let editor_ends = revoke(&root, &phone, &["phone"]);
	let state = decided(&root, &[&phone, &own, &by_editor, &nobody, &editor_ends]);
	assert_eq!(
		roles(&state, &["phone", "thief", "friend", "tv"]),
		"phone:editor thief:- friend:- tv:-"
	);
}

#[test]
fn another_root_or_another_library_means_nothing() {
	let root = self::root("laptop");
	let other_root = self::root("thief");
	let theirs = grant(&other_root, device("thief"), Role::Editor, &["thief"]);
	let elsewhere = Record::new(
		Uuid::from_u128(1),
		Statement::Grant {
			base: root.id(),
			subject: device("friend"),
			resource: Resource::Library,
			role: Role::Editor,
			name: String::new(),
			despite: Vec::new(),
		},
	)
	.signed(&secret("laptop"));
	let state = decided(&root, &[&other_root, &theirs, &elsewhere]);
	assert_eq!(
		roles(&state, &["laptop", "thief", "friend"]),
		"laptop:manager thief:- friend:-"
	);

	// A root that its manager did not sign is none.
	let forged = say(
		Statement::Root {
			manager: key("laptop"),
			first_way: key("once"),
			name: String::new(),
		},
		&["thief"],
	);
	let records = BTreeMap::from([(forged.id(), forged.clone())]);
	assert_eq!(decide(LIBRARY, forged.id(), &records), None);
	assert_eq!(decide(LIBRARY, root.id(), &records), None);
}

#[test]
fn a_grant_for_every_paired_device_reaches_only_paired_ones() {
	let root = root("laptop");
	let all = grant(&root, Subject::EveryPaired, Role::Viewer, &["laptop"]);
	let too_much = grant(&root, Subject::EveryPaired, Role::Manager, &["laptop"]);
	let state = decided(&root, &[&all, &too_much]);
	assert_eq!(state.role(&key("tv"), true), Some(Role::Viewer));
	assert_eq!(state.role(&key("tv"), false), None);
	assert_eq!(state.managers, BTreeSet::from([key("laptop")]));
}

#[test]
fn folders_and_people_are_kept_and_open_no_library() {
	let root = root("laptop");
	let folder = say(
		Statement::Grant {
			base: root.id(),
			subject: device("father"),
			resource: Resource::Folder {
				location: Uuid::from_u128(5),
				path: "srv/father".into(),
			},
			role: Role::Editor,
			name: "Father".into(),
			despite: Vec::new(),
		},
		&["laptop"],
	);
	let person = grant(
		&root,
		Subject::Person(Uuid::from_u128(6)),
		Role::Editor,
		&["laptop"],
	);
	let state = decided(&root, &[&folder, &person]);
	assert_eq!(state.role(&key("father"), true), None);
	assert_eq!(state.grants.len(), 2);
}

#[test]
fn one_manager_alone_names_no_other_and_changes_no_way() {
	let root = root("laptop");
	let first = add_way(&root, phrase("paper"), &["laptop", "once"]);
	let server = grant(&root, device("server"), Role::Manager, &["laptop"]);
	// Also not before there is a way: a second manager needs one that exists.
	let state = decided(&root, &[&server]);
	assert_eq!(roles(&state, &["server"]), "server:-");
	let state = decided(&root, &[&first, &server]);
	assert_eq!(roles(&state, &["server"]), "server:-");
	assert_eq!(state.ways, [phrase("paper")]);

	// With the phrase it can.
	let server = grant(&root, device("server"), Role::Manager, &["laptop", "paper"]);
	let state = decided(&root, &[&first, &server]);
	assert_eq!(roles(&state, &["server"]), "server:manager");
	// The phrase alone or an editor with it cannot.
	let phone = grant(&root, device("phone"), Role::Editor, &["laptop"]);
	for signers in [&["paper"][..], &["phone", "paper"], &["phone", "laptop"]] {
		let forged = grant(&root, device("thief"), Role::Manager, signers);
		let state = decided(&root, &[&first, &phone, &forged]);
		assert_eq!(roles(&state, &["thief"]), "thief:-", "{signers:?}");
	}
}

/// The rule that the thief has to break: with one manager device, nothing that
/// they sign gives them more than they had.
fn thief_gains_nothing(root: &Record, honest: &[&Record], keeps_way: bool) {
	let planted = add_way(root, phrase("planted"), &["laptop"]);
	let own_name = grant(root, device("thief"), Role::Manager, &["laptop"]);
	let both = grant(root, device("thief"), Role::Manager, &["laptop", "planted"]);
	let ends = end_way(root, &phrase("paper"), &[], &["laptop"]);
	let kicks = remove(root, "server", &[], &["laptop"]);
	let mut records = honest.to_vec();
	records.extend([&planted, &own_name, &both, &ends, &kicks]);
	let state = decided(root, &records);
	assert_eq!(roles(&state, &["thief", "server"]), "thief:- server:-");
	let ways: &[Way] = if keeps_way { &[phrase("paper")] } else { &[] };
	assert_eq!(state.ways, ways);
	assert!(state.managers.is_subset(&BTreeSet::from([key("laptop")])));
}

#[test]
fn a_thief_who_removes_everybody_names_nobody_and_adds_no_way() {
	let root = root("laptop");
	let way = add_way(&root, phrase("paper"), &["laptop", "once"]);
	let server = grant(&root, device("server"), Role::Manager, &["laptop", "paper"]);
	thief_gains_nothing(&root, &[&way, &server], true);
	thief_gains_nothing(&root, &[&way], true);
	// The owner removes the stolen laptop at the same time.
	let answer = remove(&root, "laptop", &[&way, &server], &["server"]);
	thief_gains_nothing(&root, &[&way, &server, &answer], true);
	// The key for the first way was used up by the owner, so a second "first" way
	// takes the first one along and works no better.
	let copied = add_way(&root, phrase("planted"), &["laptop", "once"]);
	let state = decided(&root, &[&way, &copied]);
	assert!(state.ways.is_empty());
}

#[test]
fn two_managers_without_a_way_of_their_own_need_each_other() {
	let root = root("laptop");
	let way = add_way(&root, phrase("paper"), &["laptop", "once"]);
	let server = grant(&root, device("server"), Role::Manager, &["laptop", "paper"]);
	// Both together replace a phrase that was lost.
	let new = add_way(&root, phrase("new"), &["laptop", "server"]);
	let lost = end_way(&root, &phrase("paper"), &[&server], &["laptop", "server"]);
	let state = decided(&root, &[&way, &server, &new, &lost]);
	assert_eq!(state.ways, [phrase("new")]);
	assert_eq!(roles(&state, &["server"]), "server:manager");
	// One of them cannot, whatever it signs twice.
	let alone = add_way(&root, phrase("mine"), &["server"]);
	let state = decided(&root, &[&way, &server, &alone]);
	assert_eq!(state.ways, [phrase("paper")]);
	// A third manager needs two as well.
	let third = grant(&root, device("nas"), Role::Manager, &["laptop", "server"]);
	let state = decided(&root, &[&way, &server, &third]);
	assert_eq!(roles(&state, &["nas"]), "nas:manager");
}

/// Laptop and server are managers, and each let somebody in.
struct Pair {
	root: Record,
	way: Record,
	server: Record,
	phone: Record,
	tv: Record,
}

fn pair() -> Pair {
	let root = root("laptop");
	Pair {
		way: add_way(&root, phrase("paper"), &["laptop", "once"]),
		server: grant(&root, device("server"), Role::Manager, &["laptop", "paper"]),
		phone: grant(&root, device("phone"), Role::Editor, &["laptop"]),
		tv: grant(&root, device("tv"), Role::Viewer, &["server"]),
		root,
	}
}

#[test]
fn managers_who_remove_each_other_are_both_out_and_their_lists_decide() {
	let Pair {
		root,
		way,
		server,
		phone,
		tv,
	} = &pair();
	let everybody = ["laptop", "server", "phone", "tv"];
	let by_laptop = remove(root, "server", &[tv], &["laptop"]);
	let by_server = remove(root, "laptop", &[way, server, phone], &["server"]);
	let state = decided(root, &[way, server, phone, tv, &by_laptop, &by_server]);
	assert_eq!(
		roles(&state, &everybody),
		"laptop:- server:- phone:editor tv:viewer"
	);
	assert_eq!(
		state.ways,
		[phrase("paper")],
		"a recovery is still possible"
	);

	// With an empty list the others lose what the removed manager gave them, and
	// nobody gains any. A way that needed its own signature stays.
	let by_server = remove(root, "laptop", &[], &["server"]);
	let state = decided(root, &[way, server, phone, tv, &by_laptop, &by_server]);
	assert_eq!(
		roles(&state, &everybody),
		"laptop:- server:- phone:- tv:viewer"
	);
	assert_eq!(state.ways, [phrase("paper")]);
	let by_laptop = remove(root, "server", &[], &["laptop"]);
	let state = decided(root, &[way, server, phone, tv, &by_laptop, &by_server]);
	assert_eq!(roles(&state, &everybody), "laptop:- server:- phone:- tv:-");
	assert_eq!(state.ways, [phrase("paper")]);

	// Nothing that either of them signs now counts.
	let old = grant(root, device("thief"), Role::Editor, &["laptop"]);
	let old_too = grant(root, device("thief"), Role::Viewer, &["server"]);
	let state = decided(
		root,
		&[
			way, server, phone, tv, &by_laptop, &by_server, &old, &old_too,
		],
	);
	assert_eq!(roles(&state, &["thief"]), "thief:-");
}

#[test]
fn a_removed_manager_signs_nothing_with_an_old_date() {
	let Pair {
		root,
		way,
		server,
		phone,
		tv,
	} = &pair();
	let removed = remove(root, "laptop", &[way, server, phone], &["server"]);
	let backdated = grant(root, device("thief"), Role::Editor, &["laptop"]);
	let own = grant(root, device("laptop"), Role::Editor, &["laptop"]);
	let state = decided(root, &[way, server, phone, tv, &removed, &backdated, &own]);
	assert_eq!(
		roles(&state, &["laptop", "server", "phone", "tv", "thief"]),
		"laptop:- server:manager phone:editor tv:viewer thief:-"
	);
	// Two removals of one manager: only what both list stays.
	let other = remove(root, "laptop", &[way, server], &["server"]);
	let state = decided(root, &[way, server, phone, tv, &removed, &other]);
	assert_eq!(
		roles(&state, &["server", "phone"]),
		"server:manager phone:-"
	);
	// A removed manager removes itself again, with a list that suits it.
	let suits = remove(
		root,
		"laptop",
		&[way, server, phone, &backdated],
		&["laptop"],
	);
	let state = decided(
		root,
		&[way, server, phone, tv, &removed, &suits, &backdated],
	);
	assert_eq!(roles(&state, &["thief", "phone"]), "thief:- phone:editor");
}

#[test]
fn a_removed_manager_returns_only_with_a_grant_that_knows_it() {
	let Pair {
		root,
		way,
		server,
		phone,
		..
	} = &pair();
	let before = grant(root, device("laptop"), Role::Editor, &["server"]);
	let removed = remove(root, "laptop", &[way, server, phone], &["server"]);
	let everyone = grant(root, Subject::EveryPaired, Role::Viewer, &["server"]);
	let state = decided(root, &[way, server, phone, &before, &removed, &everyone]);
	assert_eq!(state.role(&key("laptop"), true), None);
	assert_eq!(state.role(&key("friend"), true), Some(Role::Viewer));
	let back = regrant(
		root,
		device("laptop"),
		Role::Viewer,
		&[&removed],
		&["server"],
	);
	let state = decided(root, &[way, server, phone, &before, &removed, &back]);
	assert_eq!(roles(&state, &["laptop"]), "laptop:viewer");
	// Not as a manager.
	let boss = regrant(
		root,
		device("laptop"),
		Role::Manager,
		&[&removed],
		&["server", "paper"],
	);
	let state = decided(root, &[way, server, phone, &removed, &boss]);
	assert_eq!(roles(&state, &["laptop"]), "laptop:-");
}

#[test]
fn one_manager_can_take_access_from_everybody_and_give_none_that_lasts() {
	let Pair {
		root,
		way,
		server,
		phone,
		tv,
	} = &pair();
	let ends = [phone, tv].map(|grant| revoke(root, grant, &["laptop"]));
	let friend = grant(root, device("thief"), Role::Editor, &["laptop"]);
	let state = decided(root, &[way, server, phone, tv, &ends[0], &ends[1], &friend]);
	assert_eq!(
		roles(&state, &["phone", "tv", "thief"]),
		"phone:- tv:- thief:editor"
	);
	let removed = remove(root, "laptop", &[way, server, phone], &["server"]);
	let state = decided(
		root,
		&[
			way, server, phone, tv, &ends[0], &ends[1], &friend, &removed,
		],
	);
	assert_eq!(
		roles(&state, &["phone", "tv", "thief"]),
		"phone:- tv:- thief:-"
	);
}

#[test]
fn a_replaced_phrase_no_longer_works() {
	let Pair {
		root, way, server, ..
	} = &pair();
	let new = add_way(root, phrase("new"), &["laptop", "paper"]);
	let old = phrase("paper");
	let replaced = end_way(root, &old, &[&new, server], &["laptop", "paper"]);
	let records = [way, server, &new, &replaced];
	let state = decided(root, &records);
	assert_eq!(state.ways, [phrase("new")]);
	assert_eq!(roles(&state, &["server"]), "server:manager");

	// Not for a recovery, not as the second yes, not to end the new one.
	let found = recover(root, &old, &["thief"], &[], &[], &["paper"]);
	let named = grant(root, device("thief"), Role::Manager, &["laptop", "paper"]);
	let gone = end_way(root, &phrase("new"), &[], &["laptop", "paper"]);
	let mut all = records.to_vec();
	all.extend([&found, &named, &gone]);
	let state = decided(root, &all);
	assert_eq!(state.ways, [phrase("new")]);
	assert_eq!(state.recoveries, 0);
	assert_eq!(roles(&state, &["thief"]), "thief:-");

	// Whoever has a manager and the old phrase can end the old phrase once more,
	// without the new one on the list. That leaves no way, and gives them none.
	let again = end_way(root, &old, &[], &["laptop", "paper"]);
	all.push(&again);
	let state = decided(root, &all);
	assert!(state.ways.is_empty());
	assert_eq!(roles(&state, &["thief"]), "thief:-");
}

#[test]
fn ways_that_end_each_other_are_both_over() {
	let root = root("laptop");
	let first = add_way(&root, phrase("paper"), &["laptop", "once"]);
	let helpers = way("approvals", &["phone", "sister", "tablet"], 2);
	let second = add_way(&root, helpers.clone(), &["laptop", "paper"]);
	let records = [&first, &second];
	let state = decided(&root, &records);
	assert_eq!(state.ways, [phrase("paper"), helpers.clone()]);
	// One of three is no approval, and a manager is not its own second yes.
	let selfish = way("approvals", &["laptop"], 1);
	let own = add_way(&root, selfish, &["laptop", "paper"]);
	for signers in [&["laptop", "phone"][..], &["laptop"]] {
		let thief = grant(&root, device("thief"), Role::Manager, signers);
		let state = decided(&root, &[&first, &second, &own, &thief]);
		assert_eq!(roles(&state, &["thief"]), "thief:-", "{signers:?}");
	}
	let no_paper = end_way(
		&root,
		&phrase("paper"),
		&[&second],
		&["laptop", "phone", "sister"],
	);
	let no_helpers = end_way(&root, &helpers, &[], &["laptop", "paper"]);
	let state = decided(&root, &[&first, &second, &no_paper, &no_helpers]);
	assert!(state.ways.is_empty(), "{:?}", state.ways);
	assert_eq!(roles(&state, &["laptop"]), "laptop:manager");
}

#[test]
fn a_recovery_starts_anew_and_keeps_what_it_lists() {
	let Pair {
		root,
		way,
		server,
		phone,
		tv,
	} = &pair();
	// A thief with the laptop took everything they could.
	let kicked = remove(root, "server", &[], &["laptop"]);
	let ended = revoke(root, phone, &["laptop"]);
	let friend = grant(root, device("thief"), Role::Editor, &["laptop"]);
	let saved = recover(
		root,
		&phrase("paper"),
		&["desktop"],
		&[phrase("new")],
		&[tv],
		&["paper"],
	);
	// Who lost access gets a new grant from the new manager.
	let phone_again = grant(&saved, device("phone"), Role::Editor, &["desktop"]);
	let records = [
		way,
		server,
		phone,
		tv,
		&kicked,
		&ended,
		&friend,
		&saved,
		&phone_again,
	];
	let names = ["laptop", "server", "desktop", "phone", "tv", "thief"];
	let expected = "laptop:- server:- desktop:manager phone:editor tv:viewer thief:-";
	let state = decided(root, &records);
	assert_eq!(roles(&state, &names), expected);
	assert_eq!(state.base, saved.id());
	assert_eq!(state.recoveries, 1);
	assert_eq!(state.ways, [phrase("new")]);

	// The old managers have no say any more, on the old base or on the new one.
	let late = [
		grant(root, device("thief"), Role::Editor, &["laptop"]),
		grant(&saved, device("thief"), Role::Editor, &["laptop"]),
		revoke(&saved, tv, &["laptop"]),
		remove(&saved, "desktop", &[], &["laptop", "server"]),
		remove(root, "desktop", &[], &["laptop"]),
		add_way(&saved, phrase("planted"), &["laptop", "once"]),
	];
	let mut all = records.to_vec();
	all.extend(&late);
	let state = decided(root, &all);
	assert_eq!(roles(&state, &names), expected);
	assert_eq!(state.ways, [phrase("new")]);
	// The new one does.
	let end = revoke(&saved, tv, &["desktop"]);
	all.push(&end);
	assert_eq!(roles(&decided(root, &all), &["tv"]), "tv:-");
}

#[test]
fn a_recovery_needs_the_keys_of_its_way_and_names_no_manager_by_a_kept_grant() {
	let Pair {
		root, way, server, ..
	} = &pair();
	let helpers = self::way("approvals", &["phone", "sister", "tablet"], 2);
	let second = add_way(root, helpers.clone(), &["laptop", "paper"]);
	for (used, signers) in [
		(&helpers, &["phone"][..]),
		(&helpers, &["laptop", "server"]),
		(&phrase("paper"), &["laptop"]),
		(&phrase("planted"), &["planted"]),
	] {
		let forged = recover(root, used, &["thief"], &[], &[], signers);
		let state = decided(root, &[way, server, &second, &forged]);
		assert_eq!(state.recoveries, 0, "{signers:?}");
	}
	let saved = recover(
		root,
		&helpers,
		&["desktop"],
		&[],
		&[server],
		&["sister", "tablet"],
	);
	let state = decided(root, &[way, server, &second, &saved]);
	assert_eq!(
		roles(&state, &["desktop", "server"]),
		"desktop:manager server:-"
	);
	// A recovery without a manager would leave nobody.
	let empty = recover(root, &phrase("paper"), &[], &[], &[], &["paper"]);
	let state = decided(root, &[way, server, &empty]);
	assert_eq!(roles(&state, &["laptop"]), "laptop:manager");
}

#[test]
fn of_two_recoveries_the_way_that_stands_first_wins() {
	let Pair {
		root, way, server, ..
	} = &pair();
	let helpers = self::way("approvals", &["phone", "sister"], 2);
	let second = add_way(root, helpers.clone(), &["laptop", "paper"]);
	let by_helpers = recover(
		root,
		&helpers,
		&["sister"],
		&[phrase("theirs"), helpers.clone()],
		&[],
		&["phone", "sister"],
	);
	let by_phrase = recover(
		root,
		&phrase("paper"),
		&["desktop"],
		&[phrase("new")],
		&[],
		&["paper"],
	);
	let records = [way, server, &second, &by_helpers, &by_phrase];
	let state = decided(root, &records);
	assert_eq!(
		roles(&state, &["sister", "desktop"]),
		"sister:- desktop:manager"
	);

	// A phrase that was ended after the other recovery stays ended.
	let kept = recover(
		root,
		&helpers,
		&["sister"],
		&[phrase("paper"), helpers.clone()],
		&[],
		&["phone", "sister"],
	);
	let ended = end_way(&kept, &phrase("paper"), &[], &["sister", "paper"]);
	let state = decided(root, &[way, server, &second, &kept, &ended, &by_phrase]);
	assert_eq!(
		roles(&state, &["sister", "desktop"]),
		"sister:manager desktop:-"
	);
}

#[test]
fn recoveries_build_on_each_other() {
	let root = root("laptop");
	let way = add_way(&root, phrase("0"), &["laptop", "once"]);
	let mut records = vec![way];
	let mut base = root.clone();
	for step in 0..5 {
		let next = recover(
			&base,
			&phrase(&step.to_string()),
			&[&format!("computer{step}")],
			&[phrase(&(step + 1).to_string())],
			&[],
			&[&step.to_string()],
		);
		records.push(next.clone());
		base = next;
	}
	let state = decided(&root, &records.iter().collect::<Vec<_>>());
	assert_eq!(state.recoveries, 5);
	assert_eq!(state.managers, BTreeSet::from([key("computer4")]));
}

#[test]
fn what_this_version_does_not_know_is_kept_and_gives_nothing() {
	use ed25519_dalek::Signer;
	let root = root("laptop");
	let sign = |body: serde_json::Value| {
		let body = body.to_string();
		let mut record = Record::read(
			&serde_json::json!({"version": 1, "body": body, "signatures": {}}).to_string(),
		)
		.unwrap();
		let signature = secret("laptop").sign(&record.to_sign().unwrap());
		record.add_signature(key("laptop"), hex::encode(signature.to_bytes()));
		assert!(record.is_signed_by(&key("laptop")));
		record
	};
	let body = |extra: serde_json::Value| {
		let mut body = serde_json::json!({
			"library": LIBRARY, "nonce": Uuid::new_v4(), "at": 0, "base": root.id(),
		});
		body.as_object_mut()
			.unwrap()
			.extend(extra.as_object().unwrap().clone());
		body
	};
	let as_editor = |extra: serde_json::Value| {
		let mut grant = body(serde_json::json!({
			"kind": "grant", "subject": {"device": key("friend")}, "resource": "library",
			"role": "editor",
		}));
		grant
			.as_object_mut()
			.unwrap()
			.extend(extra.as_object().unwrap().clone());
		sign(grant)
	};
	let known = as_editor(serde_json::json!({}));
	assert_eq!(
		roles(&decided(&root, &[&known]), &["friend"]),
		"friend:editor"
	);

	let with_a_limit = as_editor(serde_json::json!({"until": 5}));
	let new_role = as_editor(serde_json::json!({"role": "owner"}));
	let new_kind = sign(body(serde_json::json!({
		"kind": "grant_everything", "subject": {"device": key("friend")}
	})));
	let new_version =
		Record::read(&serde_json::json!({"version": 2, "body": [1, 2], "proof": "x"}).to_string())
			.unwrap();
	let unknown = [&with_a_limit, &new_role, &new_kind, &new_version];
	let state = decided(&root, &unknown);
	assert_eq!(roles(&state, &["friend"]), "friend:-");
	let mut ledger = Ledger::new(LIBRARY);
	ledger.trust(root.clone());
	ledger.take(unknown.map(Clone::clone), true);
	let texts: Vec<_> = ledger.texts().collect();
	for record in unknown {
		assert!(texts.contains(&record.text()), "it is passed on as it came");
	}

	// What takes access away counts, also with a field that is not known.
	let ends = sign(body(serde_json::json!({
		"kind": "revoke", "grant": known.id(), "why": "lost"
	})));
	let state = decided(&root, &[&known, &ends]);
	assert_eq!(roles(&state, &["friend"]), "friend:-");
}

#[test]
fn a_signature_counts_for_one_text_only() {
	let root = root("laptop");
	let phone = grant(&root, device("phone"), Role::Viewer, &["laptop"]);
	let mut changed: serde_json::Value = serde_json::from_str(&phone.text()).unwrap();
	let body = changed["body"]
		.as_str()
		.unwrap()
		.replace("viewer", "editor");
	changed["body"] = body.into();
	let changed = Record::read(&changed.to_string()).unwrap();
	assert_eq!(changed.signers().count(), 0);
	assert_eq!(roles(&decided(&root, &[&changed]), &["phone"]), "phone:-");
	for no_record in ["", "[]", "{}", r#"{"version":1}"#, r#"{"version":"1"}"#] {
		assert!(Record::read(no_record).is_none(), "{no_record}");
	}
}

#[test]
fn a_p256_key_signs_like_an_ed25519_one() {
	use p256::ecdsa::{signature::Signer, Signature, SigningKey};
	let secret = SigningKey::from_slice(&[7; 32]).unwrap();
	let compressed = secret.verifying_key().to_sec1_point(true);
	let phone: Key =
		serde_json::from_value(format!("p256:{}", hex::encode(compressed.as_bytes())).into())
			.unwrap();
	let root = root("laptop");
	let helper = Way {
		form: "approvals".into(),
		keys: BTreeSet::from([phone.clone()]),
		needed: 1,
	};
	let way = add_way(&root, helper, &["laptop", "once"]);
	let mut server = grant(&root, device("server"), Role::Manager, &["laptop"]);
	let sign = |message: &[u8]| -> String {
		let signature: Signature = secret.sign(message);
		hex::encode(signature.to_bytes())
	};
	server.add_signature(phone.clone(), sign(b"another text"));
	let state = decided(&root, &[&way, &server]);
	assert_eq!(roles(&state, &["server"]), "server:-");
	let signature = sign(&server.to_sign().unwrap());
	server.add_signature(phone, signature);
	let state = decided(&root, &[&way, &server]);
	assert_eq!(roles(&state, &["server"]), "server:manager");
}

#[test]
fn a_stranger_brings_only_records_that_somebody_here_signed() {
	let root = root("laptop");
	let phone = grant(&root, device("phone"), Role::Editor, &["laptop"]);
	let junk = grant(&root, device("thief"), Role::Editor, &["thief"]);
	let mut ledger = Ledger::new(LIBRARY);
	assert!(
		!ledger.take([phone.clone()], false),
		"without a root nobody has a say"
	);
	ledger.trust(root.clone());
	assert!(ledger.take([phone.clone(), junk.clone()], false));
	assert_eq!(ledger.records().count(), 2);
	assert!(!ledger.take([phone, junk.clone()], false), "nothing new");
	// A device with access may bring what is not understood, up to a limit.
	assert!(ledger.take([junk], true));
	let flood = (0..1000).map(|_| grant(&root, device("thief"), Role::Editor, &["thief"]));
	ledger.take(flood, true);
	assert_eq!(ledger.records().count(), 2 + 256);
	let tv = grant(&root, device("tv"), Role::Viewer, &["laptop"]);
	assert!(
		ledger.take([tv], true),
		"records of a manager still have a place"
	);
	let mut signed = grant(&root, device("tv"), Role::Viewer, &["laptop"]);
	for number in 0..100 {
		signed = signed.signed(&secret(&format!("stranger {number}")));
	}
	ledger.take([signed.clone()], true);
	assert_eq!(ledger.get(&signed.id()).unwrap().signers().count(), 1);
}

/// The owner removed the laptop. Whoever has it signs as much as they like, and
/// that takes no place from anybody else.
#[test]
fn a_flood_by_one_key_blocks_no_other_one() {
	let Pair {
		root,
		way,
		server,
		phone,
		tv,
	} = pair();
	let out = remove(&root, "laptop", &[&way, &server, &phone, &tv], &["server"]);
	let no_tv = revoke(&root, &tv, &["server"]);
	let paper = phrase("paper");
	let anew = recover(&root, &paper, &["desk"], &[], &[&phone, &tv], &["paper"]);
	let no_phone = revoke(&anew, &phone, &["desk"]);
	let owner = [&way, &server, &phone, &tv, &out, &no_tv, &anew, &no_phone];
	let expected = after(&root, &owner, false);
	assert_eq!(expected.recoveries, 1);
	assert_eq!(
		roles(&expected, &["desk", "laptop", "server", "phone"]),
		"desk:manager laptop:- server:- phone:-"
	);

	let text = "x".repeat(400);
	let flood: Vec<Record> = (0..21_000)
		.map(|number| {
			let statement = match number % 3 {
				0 => Statement::Revoke {
					base: root.id(),
					grant: root.id(),
				},
				_ => Statement::Grant {
					base: root.id(),
					subject: device("thief"),
					resource: Resource::Library,
					role: Role::Editor,
					name: text.clone(),
					despite: Vec::new(),
				},
			};
			say(statement, &["laptop"])
		})
		.collect();
	// As much as finds a place: a part that is refused is tried again in halves.
	let fill = |ledger: &mut Ledger| {
		let (mut at, mut size) = (0, flood.len());
		while size > 0 && at < flood.len() {
			let part = &flood[at..flood.len().min(at + size)];
			match ledger.take(part.iter().cloned(), true) {
				true => at += size,
				false => size /= 2,
			}
		}
	};
	// The flood comes before, between and after the records of the owner, which
	// come in a random order. Devices compare again when they connect again.
	// The grant of the phone has only the signature of the laptop, and stays
	// because the owner listed it.
	let mut random = StdRng::seed_from_u64(3);
	for at in (0..=owner.len()).step_by(2) {
		let mut order = owner.to_vec();
		order.shuffle(&mut random);
		let mut ledger = Ledger::new(LIBRARY);
		ledger.trust(root.clone());
		for (number, record) in order.iter().enumerate() {
			if number == at {
				fill(&mut ledger);
			}
			ledger.take([(*record).clone()], true);
		}
		fill(&mut ledger);
		ledger.take(order.into_iter().cloned(), true);
		let decision = ledger.decision().unwrap();
		assert_eq!(decision.recoveries, 1, "flood at {at}");
		assert_eq!(decision.managers, expected.managers);
		assert_eq!(decision.grants, expected.grants);
		for record in owner {
			assert!(ledger.get(&record.id()).is_some(), "flood at {at}");
		}
		// And it stays a small set, also after a restart.
		let bytes: usize = ledger.texts().map(|text| text.len()).sum();
		assert!(bytes < 10_000_000, "{bytes} bytes");
		let stored = ledger.store();
		let again = Ledger::load(LIBRARY, &stored);
		assert_eq!(again.store().records, stored.records);
		assert_eq!(again.decision(), Some(decision));
	}
}

/// Random histories of an owner with two computers and of a thief who has one of
/// them. Whatever they sign, and in whatever order it arrives, the thief ends up
/// with no access after the owner removed that computer.
#[test]
fn random_histories_agree_in_every_order_and_never_help_a_thief() {
	for seed in 0..300 {
		let mut random = StdRng::seed_from_u64(seed);
		let Pair {
			root,
			way,
			server,
			phone,
			tv,
		} = pair();
		let mut records = vec![way.clone(), server.clone(), phone.clone(), tv.clone()];
		for step in 0..random.random_range(3..14) {
			let any = records[random.random_range(0..records.len())].clone();
			let some: Vec<Record> = records
				.iter()
				.filter(|_| random.random_bool(0.5))
				.cloned()
				.collect();
			let listed: Vec<&Record> = some.iter().collect();
			let name = format!("device{step}");
			// The thief has the laptop, and tried to buy the old paper.
			let signers: &[&str] = [
				&["laptop"][..],
				&["laptop", "thief"],
				&["laptop", "planted"],
			][random.random_range(0..3)];
			records.push(match random.random_range(0..9) {
				0 => grant(&root, device("thief"), Role::Editor, signers),
				1 => grant(&root, device("thief"), Role::Manager, signers),
				2 => revoke(&root, &any, signers),
				3 => remove(&root, "server", &listed, signers),
				4 => add_way(&root, phrase("planted"), signers),
				5 => end_way(&root, &phrase("paper"), &listed, signers),
				6 => recover(
					&root,
					&phrase("planted"),
					&["thief"],
					&[],
					&listed,
					&["planted"],
				),
				7 => remove(&root, "laptop", &listed, signers),
				// The owner goes on with the server.
				_ => grant(&root, device(&name), Role::Editor, &["server"]),
			});
		}
		let before = after(&root, &records.iter().collect::<Vec<_>>(), false);
		assert_eq!(before.recoveries, 0);
		assert_eq!(before.ways, [phrase("paper")], "seed {seed}");
		assert_ne!(before.role(&key("thief"), true), Some(Role::Manager));

		records.push(remove(
			&root,
			"laptop",
			&[&way, &server, &phone],
			&["server"],
		));
		let expected = after(&root, &records.iter().collect::<Vec<_>>(), false);
		assert_eq!(expected.role(&key("thief"), true), None, "seed {seed}");
		assert_eq!(expected.role(&key("laptop"), true), None, "seed {seed}");
		assert_eq!(expected.ways, [phrase("paper")], "seed {seed}");
		for _ in 0..8 {
			let mut order: Vec<&Record> = records.iter().collect();
			order.extend(records.iter().filter(|_| random.random_bool(0.3)));
			order.shuffle(&mut random);
			assert_eq!(after(&root, &order, true), expected, "seed {seed}");
		}
	}
}
