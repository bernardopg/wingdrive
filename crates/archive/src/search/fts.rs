//! FTS5 query utilities.

/// Turns text a person typed into FTS5 match expressions, one per word; empty when it has none.
///
/// Every word becomes a quoted prefix term, so `tomat` finds `tomatoes`, and characters that mean
/// something to FTS5 (`"`, `-`, `*`, `:`, `NOT`) are searched as text instead of failing the
/// query. Words split where the `unicode61` tokenizer splits them. They stay apart because each
/// may match in either index: with `gardens harn`, `gardens` finds `garden` by its stem and
/// `harn` finds `harness` as a prefix.
pub fn terms(text: &str) -> Vec<String> {
	let mut terms: Vec<String> = Vec::new();
	for word in text.split(|c: char| !c.is_alphanumeric()) {
		let term = format!("\"{}\"*", word.to_lowercase());
		if !word.is_empty() && !terms.contains(&term) {
			terms.push(term);
		}
	}
	terms
}

#[cfg(test)]
mod tests {
	use super::terms;

	#[test]
	fn words_become_quoted_prefix_terms() {
		assert_eq!(terms("harn"), ["\"harn\"*"]);
		assert_eq!(terms("  Weekly   review "), ["\"weekly\"*", "\"review\"*"]);
		assert_eq!(terms("plan Plan"), ["\"plan\"*"]);
	}

	#[test]
	fn fts_syntax_is_searched_as_text() {
		assert_eq!(
			terms("\"rust-lang\" OR title:*"),
			["\"rust\"*", "\"lang\"*", "\"or\"*", "\"title\"*"]
		);
		assert_eq!(terms("ação"), ["\"ação\"*"]);
	}

	#[test]
	fn text_without_words_matches_nothing() {
		assert!(terms("").is_empty());
		assert!(terms(" -*\"() ").is_empty());
	}
}
