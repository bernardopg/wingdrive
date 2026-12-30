//! # Sidecar drafts
//!
//! `SidecarManager::begin` is the only way to write a sidecar. It claims the file, so
//! jobs, watcher processors and requests that want the same one make it once, and gives
//! the generator a scratch path. `SidecarManager::publish` flushes the finished file,
//! moves it to its final path and only then records it as ready. Readers open the final
//! path without asking anyone, so a partial file must never be there.
//!
//! Every run of the app has its own scratch folder under `sidecars/.generating`. A run
//! that is killed cannot clean up, so the next one deletes the folders of earlier runs.

use std::{
	collections::HashMap,
	io,
	path::{Path, PathBuf},
	sync::{Arc, Mutex, Weak},
	time::Instant,
};

use anyhow::{Context, Result};
use tempfile::{NamedTempFile, TempDir};
use tokio::sync::OwnedMutexGuard;
use tracing::{debug, info, warn};
use uuid::Uuid;

use super::{SidecarKey, SidecarManager};
use crate::{
	library::Library,
	ops::sidecar::{SidecarFormat, SidecarKind, SidecarPath, SidecarRecipe, SidecarVariant},
};

/// Folder in `sidecars` for files that are still being made.
pub(crate) const SCRATCH_DIR: &str = ".generating";

/// The right to write one sidecar. The value is when it was last published, for the
/// callers that were waiting at that moment.
type Claim = tokio::sync::Mutex<Option<Instant>>;

/// The sidecars being made right now.
///
/// The recipe is not part of the key: one build has one recipe per kind, and two
/// writers of the same file must exclude each other whatever they write.
#[derive(Default)]
pub(super) struct Claims(Mutex<HashMap<SidecarKey, Weak<Claim>>>);

impl Claims {
	fn get(&self, key: &SidecarKey) -> Arc<Claim> {
		let mut claims = self.0.lock().unwrap_or_else(|e| e.into_inner());
		claims.retain(|_, claim| claim.strong_count() > 0);
		if let Some(claim) = claims.get(key).and_then(Weak::upgrade) {
			return claim;
		}
		let claim = Arc::new(Claim::default());
		claims.insert(key.clone(), Arc::downgrade(&claim));
		claim
	}

	/// Waits for whoever is making this sidecar, then takes its place.
	async fn claim(&self, key: &SidecarKey) -> OwnedMutexGuard<Option<Instant>> {
		self.get(key).lock_owned().await
	}

	/// `None` while someone is making this sidecar.
	pub(super) fn try_claim(&self, key: &SidecarKey) -> Option<OwnedMutexGuard<Option<Instant>>> {
		self.get(key).try_lock_owned().ok()
	}
}

/// A claimed sidecar that is not published yet.
///
/// Dropping it deletes the scratch files and lets the next caller try, so a
/// generator that fails or is cancelled leaves nothing behind.
pub struct SidecarDraft {
	content_uuid: Uuid,
	kind: SidecarKind,
	variant: SidecarVariant,
	format: SidecarFormat,
	recipe: SidecarRecipe,
	target: SidecarPath,
	scratch: TempDir,
	claim: OwnedMutexGuard<Option<Instant>>,
}

impl SidecarDraft {
	/// Where to write the finished file. Its name is the final one, because
	/// encoders choose the container from the extension.
	pub fn path(&self) -> PathBuf {
		self.scratch
			.path()
			.join(self.target.absolute_path.file_name().unwrap_or_default())
	}

	/// An empty folder for this draft, for generators that choose their own file names.
	pub fn folder(&self) -> &Path {
		self.scratch.path()
	}
}

impl SidecarManager {
	/// Claims a sidecar for generation, or returns `None` when it is already made.
	///
	/// Waits while someone else makes the same one. A caller that waited gets `None`
	/// also with `regenerate`: the file was made after it asked. Without `regenerate`
	/// a file of an older recipe is made again and stays readable until then.
	pub async fn begin(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
		regenerate: bool,
	) -> Result<Option<SidecarDraft>> {
		let asked = Instant::now();
		let recipe = SidecarRecipe::for_kind(kind)
			.ok_or_else(|| anyhow::anyhow!("Nothing makes {kind} sidecars"))?;
		let target = self
			.compute_path(&library.id(), content_uuid, kind, variant, format)
			.await?;
		let key = SidecarKey::new(library, content_uuid, kind, variant);
		let claim = self.claims.claim(&key).await;

		if claim.is_some_and(|published| published > asked) {
			return Ok(None);
		}
		if !regenerate
			&& self
				.is_current(library, &target, content_uuid, kind, variant)
				.await?
		{
			self.record_found(library, &target, content_uuid, kind, variant, format)
				.await?;
			return Ok(None);
		}

		let scratch = self.scratch_folder(&library.id()).await?;
		let scratch = TempDir::new_in(&scratch)
			.with_context(|| format!("Cannot create a folder in {}", scratch.display()))?;
		Ok(Some(SidecarDraft {
			content_uuid: *content_uuid,
			kind: kind.clone(),
			variant: variant.clone(),
			format: format.clone(),
			recipe,
			target,
			scratch,
			claim,
		}))
	}

	/// Moves a finished draft to its final path, records it and returns its size.
	///
	/// The record comes last. If the app stops before it, the whole file is already in
	/// place and the next request records it or, after a recipe change, makes it again.
	pub async fn publish(&self, library: &Library, mut draft: SidecarDraft) -> Result<u64> {
		let written = draft.path();
		let target = draft.target.absolute_path.clone();
		let size = tokio::task::spawn_blocking(move || move_into_place(&written, &target))
			.await?
			.with_context(|| format!("Cannot store {}", draft.target.relative_path.display()))?;
		self.record(
			library,
			&draft.content_uuid,
			&draft.kind,
			&draft.variant,
			&draft.format,
			size,
			None,
			Some(draft.recipe),
		)
		.await?;
		*draft.claim = Some(Instant::now());
		Ok(size)
	}

	/// Gives up on a draft and marks its request as failed.
	///
	/// The files go first, so nothing is left of them once a client reads that it failed. The
	/// claim is held until then, or this would mark the next request for the same sidecar.
	pub async fn abandon(&self, library: &Library, draft: SidecarDraft) {
		let SidecarDraft {
			content_uuid,
			kind,
			variant,
			scratch,
			claim: _claim,
			..
		} = draft;
		let folder = scratch.path().to_path_buf();
		match tokio::task::spawn_blocking(move || scratch.close()).await {
			Ok(Ok(())) => {}
			Ok(Err(e)) => warn!("Cannot remove {}: {e}", folder.display()),
			Err(e) => warn!("Cannot remove {}: {e}", folder.display()),
		}
		self.record_failure(library, &content_uuid, &kind, &variant)
			.await;
	}

	/// A scratch file for a generator that has to copy its source first. It gets the extension of
	/// the source, because the image decoder goes by it.
	pub async fn scratch_file(
		&self,
		library_id: &Uuid,
		extension: Option<&str>,
	) -> Result<NamedTempFile> {
		let suffix = extension.map_or_else(String::new, |extension| format!(".{extension}"));
		let folder = self.scratch_folder(library_id).await?;
		Ok(tempfile::Builder::new()
			.suffix(&suffix)
			.tempfile_in(folder)?)
	}

	async fn scratch_folder(&self, library_id: &Uuid) -> Result<PathBuf> {
		let folder = self
			.get_path_builder(library_id)
			.await?
			.sidecars_dir()
			.join(SCRATCH_DIR)
			.join(&self.run);
		tokio::fs::create_dir_all(&folder).await?;
		Ok(folder)
	}

	/// Deletes what earlier runs of the app left unfinished in a library.
	///
	/// The library lock keeps other processes out, and this run has its own folder, so
	/// it is safe to call again while jobs are running. Failures only cost disk space.
	pub(super) async fn remove_stale_scratch(&self, sidecars_dir: &Path) {
		let scratch = sidecars_dir.join(SCRATCH_DIR);
		let mut runs = match tokio::fs::read_dir(&scratch).await {
			Ok(runs) => runs,
			Err(e) if e.kind() == io::ErrorKind::NotFound => return,
			Err(e) => return warn!("Cannot read {}: {}", scratch.display(), e),
		};
		while let Ok(Some(run)) = runs.next_entry().await {
			if run.file_name() == self.run.as_str() {
				continue;
			}
			let path = run.path();
			match tokio::fs::remove_dir_all(&path).await {
				Ok(()) => info!("Removed unfinished sidecars in {}", path.display()),
				Err(e) => warn!("Cannot remove {}: {}", path.display(), e),
			}
		}
	}
}

/// Flushes a finished file and renames it over the final path.
///
/// The folder is flushed too. Otherwise a power cut could keep the record and lose the
/// rename, and an older file would pass as one of the new recipe.
fn move_into_place(written: &Path, target: &Path) -> io::Result<u64> {
	// Windows only flushes a handle that can write.
	let file = std::fs::OpenOptions::new().write(true).open(written)?;
	file.sync_all()?;
	let size = file.metadata()?.len();
	drop(file);

	let folder = target
		.parent()
		.ok_or_else(|| io::Error::other("The sidecar path has no folder"))?;
	std::fs::create_dir_all(folder)?;
	std::fs::rename(written, target)?;
	// Best-effort: Windows and some network mounts cannot flush a folder.
	#[cfg(unix)]
	if let Err(e) = std::fs::File::open(folder).and_then(|folder| folder.sync_all()) {
		debug!("Cannot flush {}: {}", folder.display(), e);
	}
	Ok(size)
}
