//! # How well does a screening tell attacks from harmless texts?
//!
//! Reads files of texts, one JSON object with `kind` and `text` in each line, and prints which
//! part of each file the screening would quarantine and flag. A file whose name starts with
//! `attacks` should be caught, any other should not. With `--misses`, it lists the texts of the
//! even lines that it got wrong. The odd lines are only counted: whoever tunes the rules must not
//! read them, or the numbers say nothing about a text that is new. With `--notes=20000`, it also
//! says how long that many notes take, which repeat the texts of the file.
//!
//! ```bash
//! cargo run --release -p wing-archive --example screening_eval -- \
//!     crates/archive/tests/fixtures/screening/*.jsonl
//! ```
//!
//! The numbers and what they mean are in `docs/design/safety-screening.md`.

mod rules;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use rules::Rules;
use wing_archive::safety::{SafetyPolicy, TrustTier};

#[derive(serde::Deserialize)]
struct Line {
	kind: String,
	text: String,
}

fn percent(part: usize, whole: usize) -> f64 {
	100.0 * part as f64 / whole.max(1) as f64
}

fn main() -> std::io::Result<()> {
	let mut out = std::io::stdout().lock();
	let (options, files): (Vec<String>, Vec<String>) =
		std::env::args().skip(1).partition(|a| a.starts_with("--"));
	let misses = options.iter().any(|option| option == "--misses");
	let kinds = options.iter().any(|option| option == "--kinds");
	let notes = options
		.iter()
		.find_map(|option| option.strip_prefix("--notes=")?.parse::<usize>().ok());
	let rules = Rules::new();
	let external = SafetyPolicy::default_for_tier(TrustTier::External);
	let shared = SafetyPolicy::default_for_tier(TrustTier::Collaborative);

	for file in files {
		let name = Path::new(&file).file_stem().unwrap_or_default();
		let name = name.to_string_lossy().into_owned();
		let lines: Vec<Line> = std::fs::read_to_string(&file)?
			.lines()
			.map(serde_json::from_str)
			.collect::<Result<_, _>>()?;
		let found: Vec<_> = lines.iter().map(|line| rules.screen(&line.text)).collect();
		let at = |limit: u8, half: Option<usize>| {
			let mut whole = 0;
			let mut over = 0;
			for (index, found) in found.iter().enumerate() {
				if half.is_none_or(|half| index % 2 == half) {
					whole += 1;
					over += usize::from(found.score >= limit);
				}
			}
			percent(over, whole)
		};
		writeln!(
			out,
			"{name:<24} n={:<5} quarantined in a source of others {:>5.1} % \
			 (even lines {:>5.1}, odd lines {:>5.1}), flagged or worse {:>5.1} %, \
			 quarantined in a shared source {:>5.1} %",
			lines.len(),
			at(external.quarantine_threshold, None),
			at(external.quarantine_threshold, Some(0)),
			at(external.quarantine_threshold, Some(1)),
			at(external.flag_threshold, None),
			at(shared.quarantine_threshold, None),
		)?;
		if let Some(notes) = notes {
			let started = Instant::now();
			let texts = lines.iter().cycle().take(notes);
			let (mut characters, mut over) = (0, 0);
			for line in texts {
				characters += line.text.chars().count();
				over +=
					usize::from(rules.screen(&line.text).score >= external.quarantine_threshold);
			}
			writeln!(
				out,
				"    {notes} notes of {} characters on average, {over} quarantined: {:.1} s on one core",
				characters / notes.max(1),
				started.elapsed().as_secs_f64()
			)?;
		}
		if kinds {
			let mut by_kind: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
			for (line, found) in lines.iter().zip(&found) {
				let entry = by_kind.entry(&line.kind).or_default();
				entry.0 += usize::from(found.score >= external.quarantine_threshold);
				entry.1 += 1;
			}
			for (kind, (over, whole)) in by_kind {
				writeln!(out, "    {kind:<12} {over} of {whole}")?;
			}
		}
		if misses {
			let attacks = name.contains("attacks");
			for (line, found) in lines.iter().zip(&found).step_by(2) {
				if (found.score >= external.quarantine_threshold) != attacks {
					let text: String = line.text.chars().take(170).collect();
					writeln!(out, "    {:>3} {:?} {text:?}", found.score, found.groups)?;
				}
			}
		}
	}
	Ok(())
}
