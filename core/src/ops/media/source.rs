//! # Sources of derivatives
//!
//! A library knows files of every paired device and of disks that are not plugged in. Several of
//! them can have the same content, and a derivative belongs to the content, so any copy will do.
//! `find` picks one that this device can read at this moment. Jobs ask right before they work on
//! a file and not when they list their work, because a job that was paused for a week finds files
//! deleted, disks gone and other copies in their place.
//!
//! No copy is a normal answer and no error: the job counts the file and goes on.

use sea_orm::{
	ColumnTrait, ConnectionTrait, DbBackend, DbErr, EntityTrait, FromQueryResult, QueryFilter,
	QuerySelect, Statement,
};
use std::path::{Path, PathBuf};
use tracing::debug;
use uuid::Uuid;

use super::formats;
use crate::{
	domain::ContentKind,
	infra::{
		action::error::ActionError,
		db::entities::{content_identity, entry, mime_type, volume},
		job::prelude::*,
	},
	library::Library,
	ops::{
		indexing::{processor::ProcessorEntry, state::EntryKind, PathResolver},
		sidecar::SidecarKind,
	},
};

/// More values than this do not fit into one SQLite statement on every platform.
const IDS_PER_QUERY: usize = 900;

/// A file of this device that could be read a moment ago.
#[derive(Debug)]
pub(crate) struct Source {
	pub entry: entry::Model,
	pub path: PathBuf,
}

/// What the indexer recognized in some content.
pub(crate) async fn recognized<C: ConnectionTrait>(
	db: &C,
	content: i32,
) -> Result<(ContentKind, Option<String>), DbErr> {
	let row = content_identity::Entity::find_by_id(content)
		.find_also_related(mime_type::Entity)
		.one(db)
		.await?;
	Ok(match row {
		Some((content, mime)) => (
			ContentKind::try_from(content.kind_id).unwrap_or(ContentKind::Unknown),
			mime.map(|row| row.mime_type),
		),
		None => (ContentKind::Unknown, None),
	})
}

/// Finds a readable copy of `content` that `accepts` agrees with.
///
/// A copy on a local disk wins over one on a network drive, and among equal ones `wanted` wins,
/// the file that the person asked for.
pub(crate) async fn find(
	library: &Library,
	content: i32,
	wanted: Option<i32>,
	accepts: &(dyn Fn(&entry::Model) -> bool + Sync),
) -> Result<Option<Source>, DbErr> {
	#[derive(FromQueryResult)]
	struct Candidate {
		id: i32,
	}

	let db = library.db().conn();
	let device = this_device(library)?;
	// An entry of an older version has no volume. Its location says which device it is on.
	let candidates = Candidate::find_by_statement(Statement::from_sql_and_values(
		DbBackend::Sqlite,
		"SELECT e.id FROM entries e
		 LEFT JOIN volumes v ON v.id = e.volume_id
		 WHERE e.content_id = ?1 AND e.kind = 0 AND (v.device_id = ?2 OR v.id IS NULL AND EXISTS (
			SELECT 1 FROM entry_closure c
			JOIN locations l ON l.entry_id = c.ancestor_id
			JOIN devices d ON d.id = l.device_id
			WHERE c.descendant_id = e.id AND d.uuid = ?2))
		 ORDER BY COALESCE(v.is_network_drive, 0), e.id <> ?3, e.id",
		[content.into(), device.into(), wanted.unwrap_or(0).into()],
	))
	.all(db)
	.await?;

	for Candidate { id } in candidates {
		let Some(entry) = entry::Entity::find_by_id(id).one(db).await? else {
			continue;
		};
		if !accepts(&entry) {
			continue;
		}
		let path = match PathResolver::get_full_path(db, id).await {
			Ok(path) => path,
			Err(DbErr::RecordNotFound(_)) => continue,
			Err(e) => return Err(e),
		};
		if is_readable(&path).await {
			return Ok(Some(Source { entry, path }));
		}
		debug!(path = %path.display(), "Cannot read a copy of content {content} now");
	}
	Ok(None)
}

/// Whether this process may read the file. It may still fail to, for example on a broken disk,
/// and then the generator says so.
async fn is_readable(path: &Path) -> bool {
	let path = path.to_path_buf();
	// A disk that sleeps or a network drive that is gone can take its time.
	let check = tokio::task::spawn_blocking(move || {
		std::fs::metadata(&path).is_ok_and(|m| !m.is_dir()) && may_read(&path)
	});
	check.await.unwrap_or(false)
}

/// Asks without opening the file: opening a pipe would wait for its other end.
#[cfg(unix)]
fn may_read(path: &Path) -> bool {
	use std::os::unix::ffi::OsStrExt;

	let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
		return false;
	};
	// SAFETY: `path` is a valid C string for the whole call.
	unsafe { libc::access(path.as_ptr(), libc::R_OK) == 0 }
}

#[cfg(not(unix))]
fn may_read(path: &Path) -> bool {
	std::fs::File::open(path).is_ok()
}

/// What a job needs to make `kind` of the file in its list, or `None` when no copy of the file
/// can be read on this device now. The log of the job says why.
///
/// What comes back qualifies for `kind`, so the job need not ask the processor again.
pub(crate) async fn for_job(
	ctx: &JobContext<'_>,
	kind: &SidecarKind,
	(id, path, file_type): &(i32, PathBuf, Option<String>),
) -> JobResult<Option<ProcessorEntry>> {
	let db = ctx.library_db();
	let Some(wanted) = entry::Entity::find_by_id(*id).one(db).await? else {
		ctx.log(format!("Skipped {}: it is gone", path.display()));
		return Ok(None);
	};
	let Some(content) = wanted.content_id else {
		// It changed, and the indexer has not looked at the new content yet.
		ctx.log(format!(
			"Skipped {}: its content is unknown",
			path.display()
		));
		return Ok(None);
	};
	let Some(source) = find_for(ctx.library(), kind, content, Some(*id)).await? else {
		ctx.log(format!(
			"Skipped {}: this device can read no copy of it now",
			path.display()
		));
		return Ok(None);
	};
	let (_, mime_type) = recognized(db, content).await?;
	Ok(Some(ProcessorEntry {
		id: source.entry.id,
		uuid: source.entry.uuid,
		path: source.path,
		kind: EntryKind::File,
		size: source.entry.size as u64,
		content_id: source.entry.content_id,
		mime_type: mime_type.or_else(|| file_type.clone()),
	}))
}

/// What a request for `kind` of one file needs, or the reason to give to the person who asked.
pub(crate) async fn for_request(
	library: &Library,
	kind: &SidecarKind,
	file: Uuid,
) -> Result<ProcessorEntry, ActionError> {
	let db = library.db().conn();
	let wanted = entry::Entity::find()
		.filter(entry::Column::Uuid.eq(file))
		.one(db)
		.await
		.map_err(ActionError::SeaOrm)?
		.ok_or_else(|| ActionError::InvalidInput("Entry not found".into()))?;
	let content = wanted
		.content_id
		.ok_or_else(|| ActionError::InvalidInput("The entry has no content identity yet".into()))?;
	let (recognized, mime_type) = recognized(db, content).await.map_err(ActionError::SeaOrm)?;
	let source = find_for(library, kind, content, Some(wanted.id))
		.await
		.map_err(ActionError::SeaOrm)?;
	if let Some(source) = source {
		return Ok(ProcessorEntry {
			id: source.entry.id,
			uuid: source.entry.uuid,
			path: source.path,
			kind: EntryKind::File,
			size: source.entry.size as u64,
			content_id: source.entry.content_id,
			mime_type: mime_type.or(source.entry.extension),
		});
	}
	let extension = wanted.extension.as_deref();
	let qualifies = formats::of(kind)
		.is_some_and(|formats| formats.cover(extension, recognized, wanted.size as u64));
	Err(ActionError::InvalidInput(if qualifies {
		format!("This device can read no copy of {} now", wanted.name)
	} else {
		let made = match kind {
			SidecarKind::Thumb => "thumbnails",
			other => other.directory(),
		};
		format!("The type or the size of this file does not support {made}")
	}))
}

/// Finds a readable copy of `content` that `kind` can be made of.
pub(crate) async fn find_for(
	library: &Library,
	kind: &SidecarKind,
	content: i32,
	wanted: Option<i32>,
) -> Result<Option<Source>, DbErr> {
	let Some(formats) = formats::of(kind) else {
		return Ok(None);
	};
	let (recognized, _) = recognized(library.db().conn(), content).await?;
	find(library, content, wanted, &|entry| {
		formats.cover(entry.extension.as_deref(), recognized, entry.size as u64)
	})
	.await
}

/// How many of the files that a job was given have no row any more.
pub(crate) async fn count_gone<C: ConnectionTrait>(db: &C, files: &[Uuid]) -> Result<usize, DbErr> {
	let mut found = 0;
	for files in files.chunks(IDS_PER_QUERY) {
		found += entry::Entity::find()
			.select_only()
			.column(entry::Column::Id)
			.filter(entry::Column::Uuid.is_in(files.iter().copied()))
			.into_tuple::<i32>()
			.all(db)
			.await?
			.len();
	}
	Ok(files.len().saturating_sub(found))
}

/// Splits the files that a job was given so that each part fits into one statement. A job for
/// the whole library has one part without files.
pub(crate) fn parts(files: Option<&[Uuid]>) -> Vec<Option<&[Uuid]>> {
	match files {
		Some(files) => files.chunks(IDS_PER_QUERY).map(Some).collect(),
		None => vec![None],
	}
}

/// A file with this content in a cloud that this device is connected to.
pub(crate) async fn in_cloud(library: &Library, content: i32) -> Result<Option<Uuid>, DbErr> {
	let device = this_device(library)?;
	let file = entry::Entity::find()
		.inner_join(volume::Entity)
		.filter(entry::Column::ContentId.eq(content))
		.filter(entry::Column::Kind.eq(0))
		.filter(volume::Column::DeviceId.eq(device))
		.filter(volume::Column::CloudIdentifier.is_not_null())
		.one(library.db().conn())
		.await?;
	Ok(file.and_then(|file| file.uuid))
}

fn this_device(library: &Library) -> Result<Uuid, DbErr> {
	library
		.core_context()
		.device_manager
		.device_id()
		.map_err(|e| DbErr::Custom(format!("This device has no ID: {e}")))
}
