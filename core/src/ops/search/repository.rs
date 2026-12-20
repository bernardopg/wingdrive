//! # Per-location vector repository
//! Semantic queries fill missing rows in bounded batches. Keeping derived
//! vectors inside the library prevents a plaintext sidecar beside SQLCipher.
//! File reads and CPU work run outside the async executor and write transaction.

use std::{collections::HashMap, io::Read, path::Path};

use anyhow::Result;
use sea_orm::{
	ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, QueryFilter,
	Statement, TransactionTrait,
};

use super::{
	input::SearchScope,
	semantic::{topics, words},
	vectors::{vocabulary, Vocabulary},
};
use crate::{
	infra::db::entities::{device, location},
	library::Library,
	ops::indexing::path_resolver::PathResolver,
};

const BATCH: usize = 256;
const TEXT_BYTES: usize = 16 * 1024;
const MAX_TERMS: usize = 128;

// The stable binary format stores a topic mask, sorted term fingerprints
// and optional signed, quantized MiniLM coordinates. Never store source text.
struct Embedding {
	topics: u64,
	terms: Vec<u64>,
	dense: Vec<i8>,
}

impl Embedding {
	fn new(text: &str, model: Option<&Vocabulary>) -> Self {
		let lower = text.to_lowercase();
		let mut mask = 0;
		let mut terms = Vec::new();
		let mut tokens = Vec::new();
		for word in words(&lower).filter(|w| w.len() > 1).take(MAX_TERMS) {
			mask |= topics(word);
			let hash = blake3::hash(word.as_bytes());
			terms.push(u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap()));
			tokens.push(word);
		}
		terms.sort_unstable();
		terms.dedup();
		let dense = model
			.and_then(|m| m.embed(tokens.into_iter()))
			.unwrap_or_default()
			.into_iter()
			.map(|x| (x * 127.0).round() as i8)
			.collect();
		Self {
			topics: mask,
			terms,
			dense,
		}
	}

	fn encode(&self) -> Vec<u8> {
		let mut bytes = Vec::with_capacity(9 + self.terms.len() * 8 + self.dense.len());
		bytes.extend(self.topics.to_le_bytes());
		bytes.push(self.terms.len() as u8);
		for term in &self.terms {
			bytes.extend(term.to_le_bytes());
		}
		bytes.extend(self.dense.iter().map(|x| *x as u8));
		bytes
	}

	fn similarity(&self, bytes: &[u8]) -> Option<f32> {
		let mask = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
		let count = *bytes.get(8)? as usize;
		if count > MAX_TERMS {
			return None;
		}
		let split = 9 + count * 8;
		let terms = bytes.get(9..split)?;
		let mut score = 0.0_f32;
		if mask != 0 && self.topics != 0 {
			score = (mask & self.topics).count_ones() as f32
				/ ((mask.count_ones() * self.topics.count_ones()) as f32).sqrt();
		}
		if count > 0 && !self.terms.is_empty() {
			let overlap = terms
				.chunks_exact(8)
				.filter(|chunk| {
					self.terms
						.binary_search(&u64::from_le_bytes((*chunk).try_into().unwrap()))
						.is_ok()
				})
				.count();
			score = score.max(overlap as f32 / ((count * self.terms.len()) as f32).sqrt());
		}
		let dense = &bytes[split..];
		if !self.dense.is_empty() && self.dense.len() == dense.len() {
			let (mut dot, mut a, mut b) = (0_i32, 0_i32, 0_i32);
			for (&x, &y) in self.dense.iter().zip(dense) {
				let (x, y) = (i32::from(x), i32::from(y as i8));
				dot += x * y;
				a += x * x;
				b += y * y;
			}
			if a > 0 && b > 0 {
				let cosine = dot as f32 / (a as f32 * b as f32).sqrt();
				if cosine >= 0.35 {
					score = score.max(cosine);
				}
			}
		}
		(score > 0.0).then_some(score.min(1.0))
	}
}

struct Source {
	id: i32,
	name: String,
	extension: String,
	parent: String,
	size: i64,
	modified: String,
	content_id: Option<i32>,
	inode: Option<i64>,
	extracted: Option<String>,
	cached: Option<Vec<u8>>,
}

impl Source {
	fn read(&self, root: &Path) -> Option<String> {
		let file = Path::new(&self.parent).join(format!("{}.{}", self.name, self.extension));
		if !file.starts_with(root) || file.parent() != Some(Path::new(&self.parent)) {
			return None;
		}
		let canonical = file.canonicalize().ok()?;
		if !canonical.starts_with(root.canonicalize().ok()?)
			|| file.symlink_metadata().ok()?.file_type().is_symlink()
		{
			return None;
		}
		let mut options = std::fs::OpenOptions::new();
		options.read(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
		}
		let handle = options.open(&canonical).ok()?;
		let meta = handle.metadata().ok()?;
		if !meta.is_file() || meta.len() != self.size as u64 {
			return None;
		}
		let mut bytes = Vec::new();
		handle
			.take(TEXT_BYTES as u64)
			.read_to_end(&mut bytes)
			.ok()?;
		if bytes.contains(&0) {
			return Some(String::new());
		}
		match std::str::from_utf8(&bytes) {
			Ok(text) => Some(text.to_owned()),
			Err(err) if err.error_len().is_none() => {
				Some(String::from_utf8_lossy(&bytes[..err.valid_up_to()]).into_owned())
			}
			Err(_) => Some(String::new()),
		}
	}

	fn embed(
		&self,
		root: Option<&Path>,
		deep: bool,
		model: Option<&Vocabulary>,
	) -> (Vec<u8>, bool) {
		let mut text = format!("{} {}", self.name, self.extension);
		let mut cache = true;
		if deep {
			if let Some(extracted) = &self.extracted {
				text.push(' ');
				text.push_str(extracted);
			} else if matches!(
				self.extension.to_ascii_lowercase().as_str(),
				"txt" | "md" | "csv" | "log" | "rst" | "json" | "toml" | "html" | "xml"
			) {
				if let Some(content) = root.and_then(|p| self.read(p)) {
					text.push(' ');
					text.push_str(&content);
				} else {
					cache = false;
				}
			}
		}
		(Embedding::new(&text, model).encode(), cache)
	}
}

pub(super) struct VectorRepository<'a> {
	db: &'a DatabaseConnection,
	version: String,
}

impl<'a> VectorRepository<'a> {
	pub async fn search(
		library: &'a Library,
		scope: &SearchScope,
		query: &str,
		tags: &super::query::TagCandidates,
	) -> Result<HashMap<i32, f32>> {
		let db = library.db().conn();
		let selective = tags.selective_ids();
		if selective.as_ref().is_some_and(Vec::is_empty) {
			return Ok(HashMap::new());
		}
		let query = query.to_owned();
		let (model, needle) = tokio::task::spawn_blocking(move || {
			let model = vocabulary();
			(model, std::sync::Arc::new(Embedding::new(&query, model)))
		})
		.await?;
		let repo = Self {
			db,
			version: format!("v1:{}", model.map_or("topics", |m| m.fingerprint.as_str())),
		};
		let device_id = library.core_context().device_manager.device_id()?;
		let Some(local) = device::Entity::find()
			.filter(device::Column::Uuid.eq(device_id))
			.one(db)
			.await?
		else {
			return Ok(HashMap::new());
		};
		let mut locations = location::Entity::find()
			.filter(location::Column::DeviceId.eq(local.id))
			.filter(location::Column::IndexMode.ne("none"));
		let mut folder = None;
		match scope {
			SearchScope::Library => {}
			SearchScope::Location { location_id } => {
				locations = locations.filter(location::Column::Uuid.eq(*location_id));
			}
			SearchScope::Path { path } => {
				if !path.is_local() && path.device_slug() != Some(local.slug.as_str()) {
					return Ok(HashMap::new());
				}
				let Some(path) = path.path() else {
					return Ok(HashMap::new());
				};
				folder = Some(path.as_path());
			}
		}
		let mut hits = HashMap::new();
		let cap = super::query::FTS_MATCH_CAP as usize;
		for loc in locations.all(db).await? {
			let Some(root_id) = loc.entry_id else {
				continue;
			};
			let root = PathResolver::get_full_path(db, root_id).await?;
			if !root.is_absolute()
				|| folder.is_some_and(|p| !p.starts_with(&root) && !root.starts_with(p))
			{
				continue;
			}
			let deep = matches!(loc.index_mode.as_str(), "deep" | "full");
			let mut readable = None;
			let mut cursor = 0;
			loop {
				let mut rows = repo
					.batch(loc.id, root_id, cursor, deep, selective.as_deref())
					.await?;
				if rows.is_empty() {
					break;
				}
				cursor = rows.last().unwrap().id;
				rows.retain(|row| tags.accepts(row.id));
				if rows.is_empty() {
					continue;
				}
				if let Some(folder) = folder {
					rows.retain(|s| Path::new(&s.parent).starts_with(folder));
				}
				if deep && readable.is_none() && rows.iter().any(|r| r.cached.is_none()) {
					readable = Some(
						crate::service::stale::check_root(library, loc.uuid, &root)
							.await
							.is_ok(),
					);
				}
				let path = readable.unwrap_or(false).then(|| root.clone());
				let q = needle.clone();
				let (updates, batch) = tokio::task::spawn_blocking(move || {
					let mut updates = Vec::new();
					let mut scores = Vec::new();
					for mut row in rows {
						let (bytes, write) = match row.cached.take() {
							Some(bytes) => (bytes, false),
							None => row.embed(path.as_deref(), deep, model),
						};
						if let Some(score) = q.similarity(&bytes) {
							scores.push((row.id, score));
						}
						if write {
							updates.push((row, bytes));
						}
					}
					(updates, scores)
				})
				.await?;
				repo.store(&loc, updates).await?;
				for (id, score) in batch {
					hits.entry(id)
						.and_modify(|v: &mut f32| *v = v.max(score))
						.or_insert(score);
				}
				// Bound candidate memory even when a common term matches every file.
				if hits.len() >= 2 * cap {
					let mut ranked: Vec<_> = hits.drain().collect();
					ranked.select_nth_unstable_by(cap, |a, b| {
						b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
					});
					hits.extend(ranked.into_iter().take(cap));
				}
			}
		}
		Ok(hits)
	}

	async fn batch(
		&self,
		location: i32,
		root: i32,
		cursor: i32,
		deep: bool,
		selective: Option<&[i32]>,
	) -> Result<Vec<Source>> {
		let mut sql = String::from("
SELECT e.id,e.name,e.content_id,e.inode,coalesce(e.extension,'') AS ext,e.size,CAST(e.modified_at AS TEXT) AS modified,dp.path,
 CASE WHEN v.embedding IS NULL AND ? THEN substr(ci.text_content,1,16384) END AS extracted,v.embedding
FROM entry_closure ec JOIN entries e ON e.id=ec.descendant_id
JOIN directory_paths dp ON dp.entry_id=e.parent_id
LEFT JOIN search_vectors v ON v.entry_id=e.id AND v.location_id=? AND v.model=?
LEFT JOIN content_identities ci ON ci.id=e.content_id
WHERE ec.ancestor_id=? AND ec.descendant_id>? AND ec.depth>0 AND e.kind=0
");
		let mut values: Vec<sea_orm::Value> = vec![
			deep.into(),
			location.into(),
			self.version.clone().into(),
			root.into(),
			cursor.into(),
		];
		if let Some(ids) = selective {
			sql.push_str(" AND ec.descendant_id IN (");
			sql.push_str(&vec!["?"; ids.len()].join(","));
			sql.push(')');
			values.extend(ids.iter().copied().map(sea_orm::Value::from));
		}
		sql.push_str(" ORDER BY ec.descendant_id LIMIT ?");
		values.push((BATCH as i64).into());
		let rows = self
			.db
			.query_all_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				sql,
				values,
			))
			.await?;
		rows.into_iter()
			.map(|row| {
				Ok(Source {
					id: row.try_get("", "id")?,
					name: row.try_get("", "name")?,
					extension: row.try_get("", "ext")?,
					parent: row.try_get("", "path")?,
					size: row.try_get("", "size")?,
					modified: row.try_get("", "modified")?,
					content_id: row.try_get("", "content_id")?,
					inode: row.try_get("", "inode")?,
					extracted: row.try_get("", "extracted")?,
					cached: row.try_get("", "embedding")?,
				})
			})
			.collect()
	}

	async fn store(&self, loc: &location::Model, updates: Vec<(Source, Vec<u8>)>) -> Result<()> {
		if updates.is_empty() {
			return Ok(());
		}
		let tx = self.db.begin().await?;
		for (row, bytes) in updates {
			tx.execute_raw(Statement::from_sql_and_values(
				DbBackend::Sqlite,
				"
INSERT OR REPLACE INTO search_vectors(location_id,entry_id,model,embedding)
SELECT l.id,e.id,?,? FROM locations l JOIN entry_closure ec ON ec.ancestor_id=l.entry_id
JOIN entries e ON e.id=ec.descendant_id JOIN directory_paths dp ON dp.entry_id=e.parent_id
WHERE l.id=? AND l.index_mode=? AND e.id=? AND e.name=? AND coalesce(e.extension,'')=?
AND e.size=? AND CAST(e.modified_at AS TEXT)=? AND dp.path=?
AND e.content_id IS ? AND e.inode IS ? AND e.kind=0
AND CASE WHEN l.index_mode IN ('deep','full') THEN
 (SELECT substr(text_content,1,16384) FROM content_identities WHERE id=e.content_id) END IS ?",
				[
					self.version.clone().into(),
					bytes.into(),
					loc.id.into(),
					loc.index_mode.clone().into(),
					row.id.into(),
					row.name.into(),
					row.extension.into(),
					row.size.into(),
					row.modified.into(),
					row.parent.into(),
					row.content_id.into(),
					row.inode.into(),
					row.extracted.into(),
				],
			))
			.await?;
		}
		tx.commit().await?;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn sparse_similarity_and_invalid_records() {
		let q = Embedding::new("invoice", None);
		assert_eq!(
			q.similarity(&Embedding::new("pagamento", None).encode()),
			Some(1.0)
		);
		assert_eq!(q.similarity(&Embedding::new("guitar", None).encode()), None);
		let bytes = q.encode();
		for len in 0..bytes.len() {
			assert_eq!(q.similarity(&bytes[..len]), None);
		}
		assert_eq!(q.similarity(&[255; 2049]), None);
	}

	#[test]
	fn text_is_bounded_and_binary_content_is_skipped() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("opaque.txt");
		let mut row = Source {
			id: 1,
			name: "opaque".into(),
			extension: "txt".into(),
			parent: dir.path().to_str().unwrap().into(),
			size: (TEXT_BYTES + 1) as i64,
			modified: String::new(),
			content_id: None,
			inode: None,
			extracted: None,
			cached: None,
		};
		let text = "a".repeat(TEXT_BYTES - 1);
		std::fs::write(&path, format!("{text}é")).unwrap();
		assert_eq!(row.read(dir.path()).unwrap(), text);
		std::fs::write(&path, b"a\0b").unwrap();
		row.size = 3;
		assert_eq!(row.read(dir.path()).unwrap(), "");
		assert!(!row.embed(None, true, None).1);
		#[cfg(unix)]
		{
			std::os::unix::fs::symlink(&path, dir.path().join("link.txt")).unwrap();
			row.name = "link".into();
			assert!(row.read(dir.path()).is_none());
		}
	}
}
