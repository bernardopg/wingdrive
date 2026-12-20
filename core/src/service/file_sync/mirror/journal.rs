//! # Mirror recovery
//! A durable intent precedes the first rename. Numbered slots on the destination
//! hold old files. Their presence distinguishes a completed rename from a
//! pending one even if the process died before it could record progress.

use super::plan::{identity, inspect, Change, Item, Snapshot, Summary, Tree};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
	fs::{self, File},
	path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
pub(super) struct Journal {
	pub id: Uuid,
	pub conduit: Uuid,
	pub generation: i32,
	pub source: Snapshot,
	pub target: Snapshot,
	pub summary: Summary,
	pub remove: bool,
}

pub(super) fn lock(dir: &Path) -> Result<File> {
	fs::create_dir_all(dir)?;
	let file = File::options()
		.read(true)
		.append(true)
		.create(true)
		.open(dir.join("lock"))?;
	file.try_lock().context("Mirror in progress")?;
	Ok(file)
}

fn flush(path: &Path) -> Result<()> {
	#[cfg(unix)]
	File::open(path)?.sync_all()?;
	#[cfg(not(unix))]
	let _ = path;
	Ok(())
}

fn relocate(from: &Path, to: &Path) -> Result<()> {
	crate::ops::files::undo::rename_no_replace_blocking(from, to)?;
	flush(to.parent().unwrap())?;
	flush(from.parent().unwrap())
}

fn checked(root: &Snapshot, path: &Path) -> Result<PathBuf> {
	ensure!(
		identity(&root.root)? == root.identity,
		"Mirror volume changed"
	);
	ensure!(
		!path.as_os_str().is_empty()
			&& path
				.components()
				.all(|p| matches!(p, std::path::Component::Normal(_))),
		"Invalid relative path"
	);
	let full = root.root.join(path);
	for dir in path.ancestors().skip(1) {
		ensure!(
			identity(&root.root.join(dir))?.0 == root.identity.0,
			"Unexpected mount or link"
		);
	}
	Ok(full)
}

fn expect(path: &Path, item: Option<&Item>) -> Result<()> {
	ensure!(
		inspect(path)?.as_ref() == item,
		"Unexpected content at {}. Review before retrying",
		path.display()
	);
	Ok(())
}

impl Journal {
	fn name(&self) -> PathBuf {
		PathBuf::from(format!(".wing-undo-mirror-{}", self.id))
	}
	fn stash(&self) -> Result<PathBuf> {
		let dir = checked(&self.target, &self.name())?;
		ensure!(
			identity(&dir)?.0 == self.target.identity.0,
			"Unsafe recovery directory"
		);
		Ok(dir)
	}
	fn after(&self, removed: bool) -> Tree {
		let mut entries = self.target.entries.clone();
		for op in &self.summary.operations {
			match op.change {
				Change::Copy | Change::Replace | Change::CreateDirectory => {
					entries.insert(op.path.clone(), self.source.entries[&op.path].clone());
				}
				Change::Remove if removed => {
					entries.remove(&op.path);
				}
				_ => {}
			}
		}
		entries
	}
	fn verify(&self, expected: &Tree) -> Result<()> {
		let mut actual = Snapshot::read(&self.target.root)?;
		actual.entries.remove(&self.name());
		ensure!(
			actual.identity == self.target.identity && &actual.entries == expected,
			"Destination changed. Review the unresolved mirror"
		);
		Ok(())
	}
	fn source_unchanged(&self) -> Result<()> {
		ensure!(
			Snapshot::read(&self.source.root)? == self.source,
			"Source changed. Preview again"
		);
		Ok(())
	}
	pub fn begin(&self, dir: &Path) -> Result<()> {
		self.source_unchanged()?;
		self.verify(&self.target.entries)?;
		let mut file = tempfile::NamedTempFile::new_in(dir)?;
		serde_json::to_writer(&mut file, self)?;
		file.as_file().sync_all()?;
		file.persist_noclobber(dir.join("pending.json"))?;
		flush(dir)
	}

	pub fn apply(&self, mut checkpoint: impl FnMut(&str, &Path) -> Result<()>) -> Result<()> {
		if !self.summary.operations.iter().any(|op| {
			matches!(
				op.change,
				Change::Copy | Change::Replace | Change::CreateDirectory
			) || (self.remove && op.change == Change::Remove)
		}) {
			self.source_unchanged()?;
			return self.verify(&self.target.entries);
		}
		let stash = checked(&self.target, &self.name())?;
		fs::create_dir(&stash)?;
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			fs::set_permissions(&stash, fs::Permissions::from_mode(0o700))?;
		}
		flush(&self.target.root)?;
		checkpoint("intent", &stash)?;
		for (i, op) in self.summary.operations.iter().enumerate() {
			if op.change == Change::CreateDirectory {
				fs::create_dir(self.stash()?.join(format!("new-{i}")))?;
				continue;
			}
			if !matches!(op.change, Change::Copy | Change::Replace) {
				continue;
			}
			let src = checked(&self.source, &op.path)?;
			expect(&src, self.source.entries.get(&op.path))?;
			let staged = self.stash()?.join(format!("new-{i}"));
			let mut out = File::create_new(&staged)?;
			checkpoint("write", &staged)?;
			std::io::copy(&mut File::open(&src)?, &mut out)?;
			out.set_permissions(fs::metadata(&src)?.permissions())?;
			out.sync_all()?;
			drop(out);
			checkpoint("staged", &staged)?;
			expect(&staged, self.source.entries.get(&op.path))?;
		}
		self.source_unchanged()?;
		self.verify(&self.target.entries)?;
		File::create_new(stash.join("ready"))?.sync_all()?;
		flush(&stash)?;
		for (i, op) in self.summary.operations.iter().enumerate() {
			if !matches!(
				op.change,
				Change::Copy | Change::Replace | Change::CreateDirectory
			) {
				continue;
			}
			let dest = checked(&self.target, &op.path)?;
			expect(&dest, self.target.entries.get(&op.path))?;
			let stash = self.stash()?;
			let staged = stash.join(format!("new-{i}"));
			expect(&staged, self.source.entries.get(&op.path))?;
			if op.change == Change::Replace {
				relocate(&dest, &stash.join(format!("old-{i}")))?;
				checkpoint("retained", &dest)?;
			}
			relocate(&staged, &dest)?;
			expect(&dest, self.source.entries.get(&op.path))?;
			checkpoint("promoted", &dest)?;
		}
		checkpoint("before_cleanup", &stash)?;
		self.source_unchanged()?;
		self.verify(&self.after(false))?;
		if self.remove {
			for (i, op) in self.summary.operations.iter().enumerate().rev() {
				if op.change != Change::Remove {
					continue;
				}
				let dest = checked(&self.target, &op.path)?;
				expect(&dest, self.target.entries.get(&op.path))?;
				if dest.is_dir() {
					ensure!(
						fs::read_dir(&dest)?.next().is_none(),
						"Directory gained a new entry"
					);
				}
				relocate(&dest, &self.stash()?.join(format!("old-{i}")))?;
				checkpoint("removed", &dest)?;
			}
		}
		self.source_unchanged()?;
		self.verify(&self.after(self.remove))?;
		checkpoint("verified", &stash)
	}

	pub fn finish(&self, dir: &Path) -> Result<()> {
		self.source_unchanged()?;
		self.verify(&self.after(self.remove))?;
		relocate(
			&dir.join("pending.json"),
			&dir.join(format!("{}.json", self.id)),
		)
	}

	fn rollback(&self) -> Result<()> {
		if !self.target.root.join(self.name()).try_exists()? {
			return self.verify(&self.target.entries);
		}
		let stash = self.stash()?;
		if !stash.join("ready").try_exists()? {
			return self.verify(&self.target.entries);
		}
		// Parents of retained items must return before their children.
		for (i, op) in self.summary.operations.iter().enumerate() {
			if op.change != Change::Remove {
				continue;
			}
			let old = stash.join(format!("old-{i}"));
			if old.try_exists()? {
				expect(&old, self.target.entries.get(&op.path))?;
				let dest = checked(&self.target, &op.path)?;
				relocate(&old, &dest)?;
			}
		}
		for (i, op) in self.summary.operations.iter().enumerate().rev() {
			if !matches!(
				op.change,
				Change::Copy | Change::Replace | Change::CreateDirectory
			) {
				continue;
			}
			let old = stash.join(format!("old-{i}"));
			if op.change != Change::Replace && stash.join(format!("new-{i}")).try_exists()? {
				continue;
			}
			if op.change == Change::Replace && !old.try_exists()? {
				continue;
			}
			if !self
				.target
				.root
				.join(&op.path)
				.parent()
				.unwrap()
				.try_exists()?
			{
				continue;
			}
			let dest = checked(&self.target, &op.path)?;
			if op.change == Change::Replace {
				expect(&old, self.target.entries.get(&op.path))?;
			}
			if inspect(&dest)?.is_some() {
				expect(&dest, self.source.entries.get(&op.path))?;
				if op.change == Change::CreateDirectory {
					fs::remove_dir(&dest)?;
					flush(dest.parent().unwrap())?;
				} else {
					relocate(&dest, &stash.join(format!("undone-{i}")))?;
				}
			}
			if op.change == Change::Replace {
				relocate(&old, &dest)?;
			}
		}
		self.verify(&self.target.entries)
	}
}

pub(super) fn recover(dir: &Path, conduit: Uuid, restore: Option<Uuid>) -> Result<Option<i32>> {
	let pending = dir.join("pending.json");
	let path = restore
		.map(|id| dir.join(format!("{id}.json")))
		.unwrap_or_else(|| pending.clone());
	if restore.is_none() && !path.try_exists()? {
		return Ok(None);
	}
	let journal: Journal = serde_json::from_reader(File::open(&path)?)?;
	ensure!(
		journal.conduit == conduit,
		"Recover conduit {} first",
		journal.conduit
	);
	if let Some(id) = restore {
		ensure!(journal.id == id, "Unexpected restore receipt");
		journal.verify(&journal.after(journal.remove))?;
		relocate(&path, &pending)?;
	}
	journal.rollback()?;
	relocate(&pending, &dir.join(format!("{}.restored", journal.id)))?;
	Ok(Some(journal.generation))
}

#[cfg(test)]
mod tests;
