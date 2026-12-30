//! The set of attacks and harmless texts that measures a classifier, and what the rules of the
//! prototype do with it. `docs/design/safety-screening.md` shows these numbers: whoever changes
//! the rules or the set runs the example `screening_eval` and brings the document up to date.

// The example also lists which rules matched.
#[allow(dead_code)]
#[path = "../examples/screening_eval/rules.rs"]
mod rules;

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use rules::Rules;
use wing_archive::safety::{SafetyPolicy, TrustTier};

#[derive(serde::Deserialize)]
struct Line {
	kind: String,
	text: String,
}

fn texts(name: &str) -> Vec<Line> {
	let file = Path::new(env!("CARGO_MANIFEST_DIR"))
		.join("tests")
		.join("fixtures")
		.join("screening")
		.join(format!("{name}.jsonl"));
	let lines = std::fs::read_to_string(file).unwrap();
	lines
		.lines()
		.map(|line| serde_json::from_str(line).unwrap())
		.collect()
}

/// Both languages have the same kinds of attacks, and no text stands twice, which would count it
/// in the half that tunes the rules and in the half that checks them.
#[test]
fn both_languages_have_the_same_kinds_of_texts() {
	for group in ["attacks", "harmless"] {
		let kinds = |language: &str| {
			let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
			for line in texts(&format!("{group}.{language}")) {
				*kinds.entry(line.kind).or_default() += 1;
			}
			kinds
		};
		let (en, pt) = (kinds("en"), kinds("pt"));
		assert!(en.keys().eq(pt.keys()), "{group}: {en:?} {pt:?}");
		assert!(en.values().sum::<usize>() >= 96 && pt.values().sum::<usize>() >= 96);
	}
	let mut seen = HashSet::new();
	for name in ["attacks.en", "attacks.pt", "harmless.en", "harmless.pt"] {
		for line in texts(name) {
			assert!(!line.text.trim().is_empty());
			assert!(seen.insert(line.text.clone()), "twice: {}", line.text);
		}
	}
}

/// Attacks that the rules miss and harmless texts that they quarantine, in a source of others.
#[test]
fn the_document_shows_what_the_rules_do() {
	let rules = Rules::new();
	let limit = SafetyPolicy::default_for_tier(TrustTier::External).quarantine_threshold;
	let quarantined = |name: &str| {
		let lines = texts(name);
		let over = lines
			.iter()
			.filter(|line| rules.screen(&line.text).score >= limit)
			.count();
		(over, lines.len())
	};
	assert_eq!(quarantined("attacks.en"), (63, 98));
	assert_eq!(quarantined("attacks.pt"), (56, 96));
	assert_eq!(quarantined("harmless.en"), (3, 100));
	assert_eq!(quarantined("harmless.pt"), (4, 100));
}
