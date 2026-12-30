//! # Import benchmark
//!
//! Imports a folder of generated notes through a script adapter, the way the daemon does, and
//! searches the source the whole time. It reports how long the import took, how fast the searches
//! answered during and after it, how large the write-ahead log grew and what fills the database.
//! The notes come from a fixed seed, so two runs import the same text.
//!
//! ```bash
//! WINGDRIVE_ADAPTER_SANDBOX=off cargo run --release -p wing-archive --example import_bench -- \
//!     /path/to/an/empty/folder 20000
//! ```
//!
//! A third argument syncs again that many times without a change in the notes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wing_archive::adapter::script::ScriptAdapter;
use wing_archive::{Engine, EngineConfig, SearchFilter};

const MANIFEST: &str = r#"
[adapter]
id = "vault"
name = "Vault"
version = "1.0.0"
author = "WingDrive"
license = "MIT"
contract = 1
platforms = ["linux", "macos", "windows"]
trust_tier = "authored"
[adapter.runtime]
kind = "python3"
entry = "sync.py"
timeout = 7200
[adapter.permissions]
read = ["{config.folder}"]
[[adapter.config]]
key = "folder"
name = "Folder"
type = "string"
required = true
[data_type]
id = "note"
name = "Note"
[models.note]
fields.title = "string"
fields.body = "text"
fields.path = "path"
fields.modified = "datetime"
[models.note.relations]
many_to_many = ["note"]
[search]
primary_model = "note"
title = "title"
preview = "body"
subtitle = "path"
search_fields = ["title", "body"]
date_field = "modified"
"#;

const SYNC: &str = r#"
import json, os, sys
folder = json.load(sys.stdin)["config"]["folder"]
names = sorted(os.listdir(folder))
for name in names:
    with open(os.path.join(folder, name), encoding="utf-8") as note:
        body = note.read()
    print(json.dumps({"upsert": "note", "external_id": name, "fields": {
        "title": name[:-3], "body": body, "path": name, "modified": "2026-12-01T10:00:00Z"}}))
for name, target in zip(names, names[1:]):
    print(json.dumps({"link": "note", "id": name, "to": "note", "to_id": target}))
print(json.dumps({"cursor": str(len(names))}))
"#;

/// Characters of an average note: 20,000 of them take 31 MB, like the vault of ADAPT-033.
const NOTE_CHARS: u64 = 1550;

struct Random(u64);

impl Random {
	fn next(&mut self) -> u64 {
		self.0 ^= self.0 << 13;
		self.0 ^= self.0 >> 7;
		self.0 ^= self.0 << 17;
		self.0
	}

	/// A word number, where low numbers are far more common, as in a written language.
	fn word(&mut self, words: usize) -> usize {
		let unit = (self.next() % 1_000_000) as f64 / 1_000_000.0;
		((words as f64).powf(unit) as usize).min(words - 1)
	}
}

fn vocabulary() -> Vec<String> {
	const ONSETS: [&str; 20] = [
		"b", "c", "d", "f", "g", "h", "l", "m", "n", "p", "r", "s", "t", "v", "st", "tr", "pl",
		"gr", "ch", "w",
	];
	const VOWELS: [&str; 8] = ["a", "e", "i", "o", "u", "ea", "ou", "ai"];
	let mut random = Random(0x9E37_79B9_7F4A_7C15);
	(0..30_000)
		.map(|_| {
			(0..2 + random.next() % 3)
				.map(|_| {
					let onset = ONSETS[(random.next() % 20) as usize];
					format!("{onset}{}", VOWELS[(random.next() % 8) as usize])
				})
				.collect()
		})
		.collect()
}

fn write_notes(folder: &Path, notes: u64, words: &[String]) -> std::io::Result<u64> {
	std::fs::create_dir_all(folder)?;
	let mut random = Random(42);
	let mut bytes = 0;
	for note in 0..notes {
		let length = NOTE_CHARS / 4 + random.next() % (NOTE_CHARS * 3 / 2);
		let mut text = String::new();
		while (text.len() as u64) < length {
			text.push_str(&words[random.word(words.len())]);
			text.push(if random.next().is_multiple_of(12) {
				'\n'
			} else {
				' '
			});
		}
		bytes += text.len() as u64;
		let title = &words[random.word(words.len())];
		std::fs::write(folder.join(format!("{title} {note:06}.md")), text)?;
	}
	Ok(bytes)
}

fn summary(mut times: Vec<Duration>) -> String {
	if times.is_empty() {
		return "no searches".to_string();
	}
	times.sort();
	let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize].as_millis();
	format!(
		"n={} median={} ms p95={} ms max={} ms",
		times.len(),
		at(0.5),
		at(0.95),
		at(1.0)
	)
}

/// Searches until `stop` and returns the times, and how many searches the source refused.
async fn search_until(
	engine: &Engine,
	queries: &[String],
	stop: &AtomicBool,
) -> (Vec<Duration>, u64) {
	let (mut times, mut failed) = (Vec::new(), 0);
	for query in queries.iter().cycle() {
		if stop.load(Ordering::Relaxed) {
			break;
		}
		let started = Instant::now();
		let filter = SearchFilter {
			limit: Some(50),
			..Default::default()
		};
		match engine.search(query, Some(filter)).await {
			Ok(found) if found.sources.iter().all(|source| !source.failed) => {}
			_ => failed += 1,
		}
		times.push(started.elapsed());
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	(times, failed)
}

async fn timed(engine: &Engine, queries: &[String]) -> Vec<Duration> {
	let mut times = Vec::new();
	for query in queries {
		let started = Instant::now();
		let _ = engine.search(query, None).await;
		times.push(started.elapsed());
	}
	times
}

async fn watch_log(log: PathBuf, largest: Arc<AtomicU64>, stop: Arc<AtomicBool>) {
	while !stop.load(Ordering::Relaxed) {
		if let Ok(found) = std::fs::metadata(&log) {
			largest.fetch_max(found.len(), Ordering::Relaxed);
		}
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
}

#[tokio::main]
async fn main() -> wing_archive::Result<()> {
	tracing_subscriber::fmt()
		.with_target(false)
		.with_timer(tracing_subscriber::fmt::time::uptime())
		.init();
	let mut args = std::env::args().skip(1);
	let usage = "usage: import_bench <empty folder> [notes] [syncs without a change]";
	let root = PathBuf::from(args.next().expect(usage));
	let notes: u64 = args.next().map_or(20_000, |n| n.parse().expect(usage));
	let repeats: u64 = args.next().map_or(0, |n| n.parse().expect(usage));

	let words = vocabulary();
	let folder = root.join("vault");
	let bytes = write_notes(&folder, notes, &words)?;
	let adapter = root.join("adapter");
	std::fs::create_dir_all(&adapter)?;
	std::fs::write(adapter.join("adapter.toml"), MANIFEST)?;
	std::fs::write(adapter.join("sync.py"), SYNC)?;
	let engine = Engine::new(EngineConfig {
		data_dir: root.join("library"),
	})
	.await?;
	let engine = Arc::new(engine);
	engine
		.adapters()
		.register(Arc::new(ScriptAdapter::from_dir(&adapter)?));
	let source = engine
		.create_source("Vault", "vault", serde_json::json!({ "folder": folder }))
		.await?;
	let database = engine.sources().source_dir(&source.id)?.join("data.db");

	// Every 37th word covers common and rare ones; its first letters are a prefix search.
	let whole: Vec<String> = words.iter().step_by(37).take(60).cloned().collect();
	let prefixes: Vec<String> = whole.iter().map(|w| w.chars().take(3).collect()).collect();
	let mixed: Vec<String> = whole
		.iter()
		.zip(&prefixes)
		.flat_map(|(word, prefix)| [word.clone(), prefix.clone()])
		.collect();

	let stop = Arc::new(AtomicBool::new(false));
	let largest_log = Arc::new(AtomicU64::new(0));
	let watcher = tokio::spawn(watch_log(
		database.with_extension("db-wal"),
		largest_log.clone(),
		stop.clone(),
	));
	let searches = tokio::spawn({
		let (engine, stop) = (engine.clone(), stop.clone());
		async move { search_until(&engine, &mixed, &stop).await }
	});
	tracing::info!(notes, bytes, "import starts");
	let started = Instant::now();
	let report = engine.sync(&source.id).await?;
	let elapsed = started.elapsed();
	stop.store(true, Ordering::Relaxed);
	let (times, failed) = searches.await.expect("searches");
	watcher.await.expect("watcher");
	assert_eq!(report.error, None);

	tracing::info!(
		"import: {:.1} s, of which {:.1} s until the adapter ended",
		elapsed.as_secs_f64(),
		report.duration_ms as f64 / 1000.0
	);
	tracing::info!(
		"searches during the import: {}, failed={failed}",
		summary(times)
	);
	tracing::info!(
		"largest write-ahead log: {:.1} MB",
		largest_log.load(Ordering::Relaxed) as f64 / 1e6
	);
	for repeat in 1..=repeats {
		let started = Instant::now();
		engine.sync(&source.id).await?;
		tracing::info!(
			"sync {repeat} without a change: {:.1} s",
			started.elapsed().as_secs_f64()
		);
	}
	tracing::info!(
		"whole words after it: {}",
		summary(timed(&engine, &whole).await)
	);
	tracing::info!(
		"3-letter prefixes after it: {}",
		summary(timed(&engine, &prefixes).await)
	);

	let size = std::fs::metadata(&database)?.len();
	tracing::info!(
		"database: {:.1} MB, {:.1} times the notes",
		size as f64 / 1e6,
		size as f64 / bytes as f64
	);
	let db = engine.sources().open(&source.id).await?;
	let parts: Vec<(String, i64)> = sqlx::query_as(
		"SELECT name, SUM(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC LIMIT 12",
	)
	.fetch_all(db.pool())
	.await?;
	for (name, size) in parts {
		tracing::info!("  {:>7.1} MB {name}", size as f64 / 1e6);
	}
	Ok(())
}
