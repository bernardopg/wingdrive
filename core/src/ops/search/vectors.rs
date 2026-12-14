//! # Local word vectors
//! Load the optional word2vec text file once per process. Only the shared
//! vocabulary survives a search. Library names stay in the current request.

use std::collections::HashMap;
use std::io::Read;
use std::sync::LazyLock;

const MAX_BYTES: u64 = 128 * 1024 * 1024;
static MODEL: LazyLock<Option<Vocabulary>> = LazyLock::new(|| {
	let path = std::env::var_os("WINGDRIVE_SEARCH_VECTORS")?;
	let model = std::fs::File::open(path).ok().and_then(|file| {
		if !file.metadata().ok()?.is_file() {
			return None;
		}
		let mut text = String::new();
		file.take(MAX_BYTES + 1).read_to_string(&mut text).ok()?;
		if text.len() as u64 > MAX_BYTES {
			return None;
		}
		Vocabulary::parse(&text)
	});
	if model.is_none() {
		tracing::warn!("Cannot load search vectors. Using built-in filename ranking");
	}
	model
});

pub(super) fn vocabulary() -> Option<&'static Vocabulary> {
	MODEL.as_ref()
}

pub(super) struct Vocabulary {
	pub(super) fingerprint: String,
	dim: usize,
	rows: HashMap<String, Vec<f32>>,
}

impl Vocabulary {
	fn parse(text: &str) -> Option<Self> {
		let mut lines = text.lines();
		let mut header = lines.next()?.split_whitespace();
		let count: usize = header.next()?.parse().ok()?;
		let dim: usize = header.next()?.parse().ok()?;
		if header.next().is_some()
			|| !(1..=100_000).contains(&count)
			|| !(1..=1024).contains(&dim)
			|| count * dim > 16_000_000
		{
			return None;
		}
		let mut rows = HashMap::new();
		for line in lines {
			if rows.len() == count {
				return None;
			}
			let mut parts = line.split_whitespace();
			let word = parts.next()?;
			let mut row = Vec::with_capacity(dim);
			for _ in 0..dim {
				row.push(parts.next()?.parse::<f32>().ok()?);
			}
			normalize(&mut row)?;
			if parts.next().is_some() || rows.insert(word.to_owned(), row).is_some() {
				return None;
			}
		}
		(rows.len() == count).then_some(Self {
			dim,
			rows,
			fingerprint: blake3::hash(text.as_bytes()).to_hex().to_string(),
		})
	}

	pub(super) fn embed<'a>(&self, terms: impl Iterator<Item = &'a str>) -> Option<Vec<f32>> {
		let mut sum = vec![0.0; self.dim];
		for vector in terms.filter_map(|term| self.rows.get(term)) {
			for (value, weight) in sum.iter_mut().zip(vector) {
				*value += weight;
			}
		}
		normalize(&mut sum)?;
		Some(sum)
	}
}

fn normalize(values: &mut [f32]) -> Option<()> {
	let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
	if !norm.is_finite() || norm <= f32::EPSILON {
		return None;
	}
	for v in values {
		*v /= norm;
	}
	Some(())
}

pub(super) fn similarities(query: &str, candidates: Vec<(i32, String)>) -> HashMap<i32, f32> {
	let Some(model) = MODEL.as_ref() else {
		return HashMap::new();
	};
	let lower = query.to_lowercase();
	let terms: std::collections::HashSet<_> = super::semantic::words(&lower).collect();
	let Some(vector) = model.embed(super::semantic::words(&lower)) else {
		return HashMap::new();
	};
	candidates
		.into_iter()
		.map(|(id, name)| {
			let name = name.to_lowercase();
			let context = super::semantic::words(&name).filter(|t| !terms.contains(t));
			let score = model.embed(context).map_or(0.0, |row| {
				row.iter()
					.zip(&vector)
					.map(|(a, b)| a * b)
					.sum::<f32>()
					.clamp(0.0, 1.0)
			});
			(id, score)
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn validates_vocabulary_and_normalizes_combined_terms() {
		let model = Vocabulary::parse("2 2\nred 3 0\nblue 0 4").unwrap();
		let v = model.embed(["red", "unknown", "blue"].into_iter()).unwrap();
		assert!((v[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
		assert!(model.embed(["unknown"].into_iter()).is_none());
		for bad in [
			"1 1\nx NaN",
			"1 1\nx inf",
			"1 1\nx 0",
			"2 1\nx 1\nx 1",
			"100000 1024",
			"1 2\nx 1",
			"1 1\nx 1 1",
		] {
			assert!(Vocabulary::parse(bad).is_none());
		}
	}
}
