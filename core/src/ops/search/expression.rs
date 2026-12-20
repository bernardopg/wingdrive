//! # Filename expressions
//!
//! OR separates groups. Within a group every positive term must match
//! and every negative term must be absent. Plain queries retain FTS ranking.

use crate::infra::query::{QueryError, QueryResult};

pub(super) struct Expression(Vec<Vec<(bool, String)>>);

impl Expression {
	pub fn parse(query: &str) -> QueryResult<Option<Self>> {
		if !query.contains('"')
			&& !query
				.split_whitespace()
				.any(|s| matches!(s, "AND" | "OR" | "NOT"))
		{
			return Ok(None);
		}
		let invalid = || QueryError::Internal("Invalid filename expression".into());
		let mut chars = query.chars().peekable();
		let mut groups = Vec::new();
		let mut group = Vec::new();
		let mut negative = false;
		let mut needs_term = true;
		let mut count = 0;
		while let Some(c) = chars.next() {
			if c.is_whitespace() {
				continue;
			}
			let mut term = String::new();
			if c == '"' {
				loop {
					match chars.next().ok_or_else(invalid)? {
						'"' => break,
						'\\' if matches!(chars.peek(), Some('"' | '\\')) => {
							term.push(chars.next().unwrap())
						}
						ch => term.push(ch),
					}
				}
				if term.trim().is_empty() || chars.peek().is_some_and(|c| !c.is_whitespace()) {
					return Err(invalid());
				}
			} else {
				term.push(c);
				while chars.peek().is_some_and(|c| !c.is_whitespace()) {
					term.push(chars.next().unwrap());
				}
				match term.as_str() {
					"AND" | "OR" => {
						if needs_term {
							return Err(invalid());
						}
						if term == "OR" {
							groups.push(std::mem::take(&mut group));
						}
						needs_term = true;
						continue;
					}
					"NOT" => {
						if negative {
							return Err(invalid());
						}
						negative = true;
						needs_term = true;
						continue;
					}
					_ if term.contains('"') => return Err(invalid()),
					_ => {}
				}
			}
			count += 1;
			if count > 32 {
				return Err(invalid());
			}
			group.push((negative, term.to_ascii_lowercase()));
			negative = false;
			needs_term = false;
		}
		if needs_term {
			return Err(invalid());
		}
		groups.push(group);
		Ok(Some(Self(groups)))
	}

	pub fn matches(&self, name: &str) -> bool {
		let name = name.to_ascii_lowercase();
		self.0
			.iter()
			.any(|g| g.iter().all(|(neg, term)| name.contains(term) != *neg))
	}

	pub fn predicate(&self, name: &str, params: &mut Vec<sea_orm::Value>) -> String {
		let groups = self
			.0
			.iter()
			.map(|group| {
				group
					.iter()
					.map(|(neg, term)| {
						params.push(term.clone().into());
						let op = if *neg { "=" } else { ">" };
						format!("instr(lower({name}), ?) {op} 0")
					})
					.collect::<Vec<_>>()
					.join(" AND ")
			})
			.collect::<Vec<_>>();
		format!("({})", groups.join(" OR "))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn phrases_precedence_and_literals() {
		let e = Expression::parse(r#""a \"quote\"" OR tax AND NOT old"#)
			.unwrap()
			.unwrap();
		assert!(e.matches("a \"quote\" old"));
		assert!(e.matches("TAX.pdf"));
		assert!(!e.matches("old tax.pdf"));
		assert!(Expression::parse("ordinary words").unwrap().is_none());
		for bad in [
			"AND a",
			"a OR",
			"a AND OR b",
			"NOT NOT b",
			"\"missing",
			"\"\"",
		] {
			assert!(Expression::parse(bad).is_err());
		}
	}
}
