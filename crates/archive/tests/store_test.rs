//! Store tests: signed index verification, safe installs, lockfile and updates.
//!
//! The fixtures in `tests/fixtures/store/` are signed with a throwaway test key (`test.pub`),
//! never with the registry keys.

use std::path::{Path, PathBuf};

use wing_archive::adapter::script::AdapterManifest;
use wing_archive::store::{self, Store, StoreAdapter};

fn fixture(name: &str) -> Vec<u8> {
	std::fs::read(
		Path::new(env!("CARGO_MANIFEST_DIR"))
			.join("tests/fixtures/store")
			.join(name),
	)
	.unwrap()
}

fn fixture_text(name: &str) -> String {
	String::from_utf8(fixture(name)).unwrap()
}

fn test_store(root: &Path) -> Store {
	Store::with_keys(root.join("adapters"), vec![fixture_text("test.pub")]).unwrap()
}

fn accepted(store: &Store, name: &str) -> store::StoreIndex {
	store
		.accept_index(
			&fixture(&format!("{name}.json")),
			&fixture_text(&format!("{name}.json.minisig")),
		)
		.unwrap()
}

/// A gzip tar with one entry per (path, bytes), built by hand so tests can write paths the
/// `tar` builder itself refuses.
fn raw_archive(entries: &[(&str, &[u8], u8)]) -> Vec<u8> {
	let mut tar = Vec::new();
	for (path, data, kind) in entries {
		let mut header = [0u8; 512];
		header[..path.len()].copy_from_slice(path.as_bytes());
		header[100..107].copy_from_slice(b"0000644");
		header[108..115].copy_from_slice(b"0000000");
		header[116..123].copy_from_slice(b"0000000");
		header[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
		header[136..147].copy_from_slice(b"00000000000");
		header[156] = *kind;
		if *kind == b'2' {
			header[157..157 + 11].copy_from_slice(b"/etc/passwd");
		}
		header[257..263].copy_from_slice(b"ustar\0");
		header[263..265].copy_from_slice(b"00");
		header[148..156].copy_from_slice(b"        ");
		let sum: u32 = header.iter().map(|b| *b as u32).sum();
		header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
		tar.extend_from_slice(&header);
		tar.extend_from_slice(data);
		tar.resize(tar.len().div_ceil(512) * 512, 0);
	}
	tar.extend_from_slice(&[0u8; 1024]);
	let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
	std::io::Write::write_all(&mut gz, &tar).unwrap();
	gz.finish().unwrap()
}

/// The fixture adapter, pointing at `archive` by checksum.
fn adapter_for(index: &store::StoreIndex, archive: &[u8]) -> StoreAdapter {
	let mut adapter = index.adapter("sample").unwrap().clone();
	adapter.artifacts[0].sha256 = store::sha256_hex(archive);
	adapter
}

#[test]
fn accepts_an_index_signed_by_a_trusted_key_and_caches_it() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let index = accepted(&store, "index");
	assert_eq!(index.sequence, 5);
	assert_eq!(index.adapter("sample").unwrap().version, "1.0.0");
	assert_eq!(store.cached_index().unwrap().unwrap().sequence, 5);
}

#[test]
fn the_registry_keys_do_not_trust_the_test_fixture() {
	let result = store::verify_index(
		&fixture("index.json"),
		&fixture_text("index.json.minisig"),
		&[store::ACTIVE_KEY, store::STANDBY_KEY],
	);
	assert!(result
		.unwrap_err()
		.to_string()
		.contains("does not match the registry keys"));
}

#[test]
fn refuses_a_tampered_index() {
	let mut index = fixture("index.json");
	let at = index.iter().position(|b| *b == b'5').unwrap();
	index[at] = b'9';
	let result = store::verify_index(
		&index,
		&fixture_text("index.json.minisig"),
		&[&fixture_text("test.pub")],
	);
	assert!(result.is_err());
}

#[test]
fn refuses_an_index_older_than_the_last_accepted() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	accepted(&store, "index");
	let error = store
		.accept_index(
			&fixture("index-older.json"),
			&fixture_text("index-older.json.minisig"),
		)
		.unwrap_err();
	assert!(
		error
			.to_string()
			.contains("older (4) than the last one accepted (5)"),
		"{error}"
	);
}

#[test]
fn installs_records_the_lockfile_and_removes() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let index = accepted(&store, "index");
	let entry = store
		.install(
			index.adapter("sample").unwrap(),
			&fixture("sample-1.0.0.tar.gz"),
		)
		.unwrap();
	assert_eq!(entry.version, "1.0.0");
	assert_eq!(
		entry.commit.as_deref(),
		Some("0000000000000000000000000000000000000000")
	);
	let dir = store.installed_dir().join("sample");
	let manifest = AdapterManifest::from_file(&dir.join("adapter.toml")).unwrap();
	assert_eq!(
		manifest.adapter.permissions.read,
		vec!["~/Notes".to_string()]
	);
	assert_eq!(store.installed().unwrap()["sample"].version, "1.0.0");

	store.remove("sample").unwrap();
	assert!(!dir.exists());
	assert!(store.installed().unwrap().is_empty());
}

#[test]
fn refuses_an_archive_whose_checksum_differs_from_the_index() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let index = accepted(&store, "index");
	let mut archive = fixture("sample-1.0.0.tar.gz");
	let last = archive.len() - 1;
	archive[last] ^= 0xff;
	let error = store
		.install(index.adapter("sample").unwrap(), &archive)
		.unwrap_err();
	assert!(error.to_string().contains("checksum"), "{error}");
	assert!(!store.installed_dir().join("sample").exists());
}

#[test]
fn refuses_archives_that_escape_the_adapter_folder() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let index = accepted(&store, "index");
	for (path, kind, expected) in [
		("sample/../evil.txt", b'0', "leaves the adapter folder"),
		("/etc/evil.txt", b'0', "outside sample/"),
		("other/adapter.toml", b'0', "outside sample/"),
		("sample/link", b'2', "link or special file"),
	] {
		let archive = raw_archive(&[(path, b"x", kind)]);
		let error = store
			.install(&adapter_for(&index, &archive), &archive)
			.unwrap_err();
		assert!(error.to_string().contains(expected), "{path}: {error}");
	}
	assert!(!tmp.path().join("evil.txt").exists());
	assert!(!store.installed_dir().join("sample").exists());
}

#[test]
fn refuses_an_archive_whose_manifest_disagrees_with_the_index() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let index = accepted(&store, "index");
	let manifest = String::from_utf8(fixture_manifest())
		.unwrap()
		.replace("1.0.0", "9.9.9");
	let archive = raw_archive(&[
		("sample/adapter.toml", manifest.as_bytes(), b'0'),
		("sample/sync.py", b"", b'0'),
	]);
	let error = store
		.install(&adapter_for(&index, &archive), &archive)
		.unwrap_err();
	assert!(error.to_string().contains("holds sample 9.9.9"), "{error}");
}

fn fixture_manifest() -> Vec<u8> {
	let tmp = tempfile::tempdir().unwrap();
	let bytes = fixture("sample-1.0.0.tar.gz");
	let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&bytes[..]));
	archive.unpack(tmp.path()).unwrap();
	std::fs::read(tmp.path().join("sample/adapter.toml")).unwrap()
}

#[test]
fn reports_updates_with_new_permissions_and_revocations() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let index = accepted(&store, "index");
	store
		.install(
			index.adapter("sample").unwrap(),
			&fixture("sample-1.0.0.tar.gz"),
		)
		.unwrap();
	assert!(store.updates(&index).unwrap().is_empty());

	let newer = accepted(&store, "index-update");
	let [update] = store.updates(&newer).unwrap().try_into().unwrap();
	assert_eq!(
		(update.installed.as_str(), update.available.as_str()),
		("1.0.0", "1.1.0")
	);
	assert!(update.new_permissions);
	assert!(update.security);
	assert!(newer.revocation("sample", "1.0.0").is_some());
}

#[test]
fn manifests_must_name_a_supported_contract_and_a_safe_entry() {
	let manifest = String::from_utf8(fixture_manifest()).unwrap();
	assert!(AdapterManifest::parse(&manifest).is_ok());
	for (from, to, expected) in [
		("contract = 1", "contract = 2", "supports up to 1"),
		(
			"entry = \"sync.py\"",
			"entry = \"../outside.py\"",
			"inside the adapter folder",
		),
		(
			"entry = \"sync.py\"",
			"",
			"needs runtime.kind and runtime.entry",
		),
	] {
		let error = AdapterManifest::parse(&manifest.replace(from, to)).unwrap_err();
		assert!(error.to_string().contains(expected), "{to}: {error}");
	}
}

#[test]
fn picks_the_archive_for_this_platform() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let mut adapter = accepted(&store, "index").adapter("sample").unwrap().clone();
	assert_eq!(adapter.artifact().unwrap().target, "any");
	let mut native = adapter.artifacts[0].clone();
	native.target = store::current_target();
	native.url = "native".into();
	adapter.artifacts.push(native);
	assert_eq!(adapter.artifact().unwrap().url, "native");
	assert!(adapter.supports_this_platform());
	let _: PathBuf = store.installed_dir();
}

#[test]
fn reinstall_replaces_files_and_removal_tolerates_a_missing_directory() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	assert!(store.cached_index().unwrap().is_none());
	let index = accepted(&store, "index");
	let adapter = index.adapter("sample").unwrap();
	let archive = fixture("sample-1.0.0.tar.gz");
	store.install(adapter, &archive).unwrap();
	let installed = store.installed_dir().join("sample");
	std::fs::write(installed.join("stale"), b"old").unwrap();
	store.install(adapter, &archive).unwrap();
	assert!(!installed.join("stale").exists());
	assert!(installed.join("adapter.toml").is_file());
	std::fs::remove_dir_all(&installed).unwrap();
	store.remove("sample").unwrap();
	assert!(store.installed().unwrap().is_empty());
	assert!(store
		.remove("sample")
		.unwrap_err()
		.to_string()
		.contains("not installed"));
}

#[test]
fn install_rejects_unsupported_build_and_contract_without_installing() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let index = accepted(&store, "index");
	let archive = fixture("sample-1.0.0.tar.gz");
	let mut adapter = index.adapter("sample").unwrap().clone();
	adapter.artifacts.clear();
	assert!(store
		.install(&adapter, &archive)
		.unwrap_err()
		.to_string()
		.contains("no build"));
	adapter = index.adapter("sample").unwrap().clone();
	adapter.contract = u32::MAX;
	assert!(store
		.install(&adapter, &archive)
		.unwrap_err()
		.to_string()
		.contains("newer WingDrive"));
	assert!(store.installed().unwrap().is_empty());
	assert!(!store.installed_dir().join("sample").exists());
}

#[test]
fn refuses_a_signature_that_is_not_minisign_and_keys_that_do_not_parse() {
	let index = fixture("index.json");
	let error = store::verify_index(&index, "not a signature", &[&fixture_text("test.pub")])
		.unwrap_err()
		.to_string();
	assert!(error.contains("not a minisign signature"), "{error}");
	let error = store::verify_index(
		&index,
		&fixture_text("index.json.minisig"),
		&["not a public key"],
	)
	.unwrap_err()
	.to_string();
	assert!(
		error.contains("does not match the registry keys"),
		"{error}"
	);
}

// Extra registries and restore. `fixtures/store/local/` is a registry signed with its own
// throwaway key (`local.pub`): it publishes the Python template adapter `text-notes`, with archive
// and icon URLs relative to the index, plus an entry and a revocation for the id `sample` that the
// official fixture index already publishes.

fn local_registry(store: &Store) -> store::StoreIndex {
	store
		.add_registry(store::ExtraRegistry {
			name: "local".into(),
			url: "http://127.0.0.1:8080/index.json".into(),
			public_key: fixture_text("local/local.pub"),
		})
		.unwrap();
	store
		.accept_registry_index(
			"local",
			&fixture("local/index.json"),
			&fixture_text("local/index.json.minisig"),
		)
		.unwrap()
}

#[test]
fn extra_registries_are_validated_and_listed_in_order() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	assert!(store.registries().unwrap().is_empty(), "none by default");
	let key = fixture_text("local/local.pub");
	let registry = |name: &str, url: &str, key: &str| store::ExtraRegistry {
		name: name.into(),
		url: url.into(),
		public_key: key.into(),
	};
	for (bad, message) in [
		(
			registry("Bad Name", "https://x.test/i.json", &key),
			"lowercase",
		),
		(registry("", "https://x.test/i.json", &key), "lowercase"),
		(
			registry("official", "https://x.test/i.json", &key),
			"built-in",
		),
		(registry("plain", "http://x.test/i.json", &key), "https"),
		(
			registry("plain", "http://127.0.0.1.evil.test/i.json", &key),
			"https",
		),
		(
			registry("nokey", "https://x.test/i.json", "not a key"),
			"minisign",
		),
	] {
		let error = store.add_registry(bad).unwrap_err().to_string();
		assert!(error.contains(message), "{error}");
	}
	// The base64 line alone is accepted as well as the whole .pub file.
	let line = key.lines().last().unwrap();
	store
		.add_registry(registry("b", "https://b.test/index.json", line))
		.unwrap();
	store
		.add_registry(registry(" a ", " http://localhost:9/index.json ", &key))
		.unwrap();
	let names: Vec<String> = store
		.registries()
		.unwrap()
		.into_iter()
		.map(|r| r.name)
		.collect();
	assert_eq!(names, ["b", "a"]);
	assert!(store
		.add_registry(registry("a", "https://a.test/index.json", &key))
		.unwrap_err()
		.to_string()
		.contains("already exists"));
	store.remove_registry("b").unwrap();
	assert!(store
		.remove_registry("b")
		.unwrap_err()
		.to_string()
		.contains("no registry named b"));
}

#[test]
fn an_extra_registry_index_is_checked_with_its_own_key_only() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	// The official keys of this store (test.pub) do not verify the local registry.
	assert!(store
		.accept_index(
			&fixture("local/index.json"),
			&fixture_text("local/index.json.minisig")
		)
		.is_err());
	let local = local_registry(&store);
	assert_eq!(local.sequence, 3);
	let notes = local.adapter("text-notes").unwrap();
	assert_eq!(notes.registry.as_deref(), Some("local"));
	assert_eq!(notes.trust, store::Trust::Community, "never official");
	// Its key does not verify an index the official registry signed.
	assert!(store
		.accept_registry_index(
			"local",
			&fixture("index.json"),
			&fixture_text("index.json.minisig")
		)
		.unwrap_err()
		.to_string()
		.contains("does not match"));
	let mut tampered = fixture("local/index.json");
	tampered.push(b' ');
	assert!(store
		.accept_registry_index(
			"local",
			&tampered,
			&fixture_text("local/index.json.minisig")
		)
		.is_err());
	assert!(store
		.accept_registry_index(
			"missing",
			&fixture("local/index.json"),
			&fixture_text("local/index.json.minisig")
		)
		.unwrap_err()
		.to_string()
		.contains("no registry named missing"));
	// The cache survives a restart and is verified again.
	let cached = store.cached_registry_index("local").unwrap().unwrap();
	assert_eq!(
		cached.adapter("text-notes").unwrap().trust,
		store::Trust::Community
	);
}

#[test]
fn merging_keeps_official_ids_and_foreign_revocations_out() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	assert!(store.cached_indexes().unwrap().is_none());
	let official = accepted(&store, "index");
	let local = local_registry(&store);
	let merged = store::merge_indexes(Some(official.clone()), vec![local.clone()]).unwrap();
	assert_eq!(merged.sequence, official.sequence);
	let ids: Vec<&str> = merged.adapters.iter().map(|a| a.id.as_str()).collect();
	assert_eq!(ids, ["sample", "text-notes"]);
	let sample = merged.adapter("sample").unwrap();
	assert_eq!(sample.version, "1.0.0", "the official entry wins");
	assert!(sample.registry.is_none());
	assert!(
		merged.revocation("sample", "1.0.0").is_none(),
		"a registry cannot revoke an adapter it does not publish"
	);
	assert_eq!(
		store.cached_indexes().unwrap().unwrap().adapters.len(),
		2,
		"the cached official and local indexes merge the same way"
	);
	// Without the official index, the extra registry still works on its own.
	let alone = store::merge_indexes(None, vec![local]).unwrap();
	assert_eq!(alone.sequence, 0);
	assert_eq!(alone.adapters.len(), 2);
	assert!(store::merge_indexes(None, vec![]).is_none());
}

#[test]
fn installs_from_an_extra_registry_and_tracks_where_it_came_from() {
	let tmp = tempfile::tempdir().unwrap();
	let store = test_store(tmp.path());
	let official = accepted(&store, "index");
	let merged = store::merge_indexes(Some(official), vec![local_registry(&store)]).unwrap();
	let entry = store
		.install(
			merged.adapter("text-notes").unwrap(),
			&fixture("local/text-notes-0.1.0.tar.gz"),
		)
		.unwrap();
	assert_eq!(entry.registry.as_deref(), Some("local"));
	assert_eq!(entry.trust, store::Trust::Community);
	assert!(store
		.installed_dir()
		.join("text-notes/adapter.toml")
		.is_file());
	assert!(store.updates(&merged).unwrap().is_empty());
	// The registry cannot go while an adapter installed from it remains.
	assert!(store
		.remove_registry("local")
		.unwrap_err()
		.to_string()
		.contains("text-notes"));
	// An id that moved to another registry is not offered as an update.
	let mut moved = merged.clone();
	let notes = moved
		.adapters
		.iter_mut()
		.find(|a| a.id == "text-notes")
		.unwrap();
	notes.registry = None;
	notes.version = "0.2.0".into();
	assert!(store.updates(&moved).unwrap().is_empty());
	store.remove("text-notes").unwrap();
	store.remove_registry("local").unwrap();
	assert!(store.registries().unwrap().is_empty());
}

#[test]
fn the_lockfile_round_trips_and_plans_a_restore() {
	let tmp = tempfile::tempdir().unwrap();
	let source = test_store(&tmp.path().join("source"));
	let official = accepted(&source, "index");
	let merged = store::merge_indexes(Some(official), vec![local_registry(&source)]).unwrap();
	source
		.install(
			merged.adapter("sample").unwrap(),
			&fixture("sample-1.0.0.tar.gz"),
		)
		.unwrap();
	source
		.install(
			merged.adapter("text-notes").unwrap(),
			&fixture("local/text-notes-0.1.0.tar.gz"),
		)
		.unwrap();
	let json = source.lockfile_json().unwrap();
	let locked = store::parse_lockfile(json.as_bytes()).unwrap();
	assert_eq!(locked.len(), 2);
	assert_eq!(locked["text-notes"].registry.as_deref(), Some("local"));
	assert!(store::parse_lockfile(b"{}").is_err());
	assert!(
		store::parse_lockfile(b"{\"lockfile_version\": 2, \"adapters\": {}}")
			.unwrap_err()
			.to_string()
			.contains("newer")
	);

	// A machine with the same registries and nothing installed installs both.
	let target = test_store(&tmp.path().join("target"));
	let plan = |index: Option<&store::StoreIndex>| -> Vec<(String, store::RestorePlan)> {
		store::plan_restore(&locked, &target.installed().unwrap(), index)
			.into_iter()
			.map(|step| (step.id, step.plan))
			.collect()
	};
	assert!(plan(None).iter().all(|(_, p)| matches!(
		p,
		store::RestorePlan::Unavailable { reason } if reason.contains("no adapter index")
	)));
	assert_eq!(
		plan(Some(&merged)),
		[
			("sample".to_string(), store::RestorePlan::Install),
			("text-notes".to_string(), store::RestorePlan::Install)
		]
	);

	// Only the official registry here: the local adapter cannot be found.
	let official_only = accepted(&target, "index");
	let only = plan(Some(&official_only));
	assert!(
		matches!(&only[1].1, store::RestorePlan::Unavailable { reason }
		if reason.contains("no registry configured here") && reason.contains("local"))
	);

	// A newer published version is offered, and the locked version can no longer be had.
	let newer = accepted(&target, "index-update");
	let mut newer_merged = store::merge_indexes(Some(newer), vec![]).unwrap();
	assert!(
		matches!(&plan(Some(&newer_merged))[0].1, store::RestorePlan::Newer { published }
		if published == "1.1.0")
	);
	// A revoked newer version is not offered.
	newer_merged.revoked.push(store::Revocation {
		id: "sample".into(),
		versions: vec!["1.1.0".into()],
		reason: "broken".into(),
		date: None,
	});
	assert!(
		matches!(&plan(Some(&newer_merged))[0].1, store::RestorePlan::Unavailable { reason }
		if reason.contains("broken"))
	);

	// Same version, different archive: refused.
	let mut republished = merged.clone();
	republished.adapters[0].artifacts[0].sha256 = "ff".repeat(32);
	assert!(
		matches!(&plan(Some(&republished))[0].1, store::RestorePlan::Unavailable { reason }
		if reason.contains("differs from the locked checksum"))
	);
	// The locked version itself is revoked.
	let mut revoked = merged.clone();
	revoked.revoked.push(store::Revocation {
		id: "sample".into(),
		versions: vec!["1.0.0".into()],
		reason: "leaks tokens".into(),
		date: None,
	});
	assert!(
		matches!(&plan(Some(&revoked))[0].1, store::RestorePlan::Unavailable { reason }
		if reason.contains("leaks tokens"))
	);
	// Only an older version is published.
	let mut older = merged.clone();
	older.adapters[0].version = "0.9.0".into();
	assert!(
		matches!(&plan(Some(&older))[0].1, store::RestorePlan::Unavailable { reason }
		if reason.contains("older than the locked"))
	);
	// The id now comes from another registry.
	let mut moved = merged.clone();
	moved.adapters[1].registry = None;
	assert!(
		matches!(&plan(Some(&moved))[1].1, store::RestorePlan::Unavailable { reason }
		if reason.contains("came from local") && reason.contains("official publishes"))
	);
	// No build for this system.
	let mut no_build = merged.clone();
	no_build.adapters[0].artifacts.clear();
	assert!(
		matches!(&plan(Some(&no_build))[0].1, store::RestorePlan::Unavailable { reason }
		if reason.contains("no build"))
	);

	// Already installed here: left alone, even in another version.
	target
		.install(
			official_only.adapter("sample").unwrap(),
			&fixture("sample-1.0.0.tar.gz"),
		)
		.unwrap();
	assert_eq!(
		plan(Some(&merged))[0].1,
		store::RestorePlan::Installed {
			version: "1.0.0".into()
		}
	);
}

#[test]
fn pack_refuses_what_the_store_cannot_install() {
	use wing_archive::store::pack::pack_adapter;
	let tmp = tempfile::tempdir().unwrap();
	let dir = tmp.path();
	assert!(pack_adapter(dir).is_err(), "no adapter.toml");
	let manifest = |runtime: &str| {
		format!(
			"[adapter]\nid = \"tiny\"\nname = \"Tiny\"\nversion = \"1.0.0\"\ncontract = 1\nicon = \"icon.svg\"\n\n[adapter.runtime]\n{runtime}\n"
		)
	};
	std::fs::write(
		dir.join("adapter.toml"),
		manifest("kind = \"binary\"\nentry = \"tiny\""),
	)
	.unwrap();
	assert!(pack_adapter(dir)
		.err()
		.unwrap()
		.to_string()
		.contains("compiled adapters"));
	std::fs::write(
		dir.join("adapter.toml"),
		manifest("kind = \"python3\"\nentry = \"sync.py\""),
	)
	.unwrap();
	assert!(pack_adapter(dir)
		.err()
		.unwrap()
		.to_string()
		.contains("entry"));
	std::fs::write(dir.join("sync.py"), "print()\n").unwrap();
	assert!(pack_adapter(dir)
		.err()
		.unwrap()
		.to_string()
		.contains("icon"));
	std::fs::write(dir.join("icon.svg"), "<svg/>").unwrap();
	std::fs::create_dir(dir.join("__pycache__")).unwrap();
	std::fs::write(dir.join("__pycache__/x.pyc"), "x").unwrap();
	let packed = pack_adapter(dir).unwrap();
	assert_eq!(packed.archive_name(), "tiny-1.0.0.tar.gz");
	let entry = packed.index_entry("/src/tiny");
	assert_eq!(entry["icon"]["sha256"], store::sha256_hex(b"<svg/>"));
	assert_eq!(entry["runtime"]["entry"], "sync.py");
	// The archive leaves caches out and installs under the adapter's id.
	let mut names = Vec::new();
	let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(packed.archive.as_slice()));
	for entry in tar.entries().unwrap() {
		names.push(entry.unwrap().path().unwrap().display().to_string());
	}
	assert_eq!(
		names,
		["tiny/adapter.toml", "tiny/icon.svg", "tiny/sync.py"]
	);
}
