//! # What a cloud copy remembers
//!
//! `core::ops::files::copy::cloud::journal` lets a copy go on where it was paused or killed.
//! A copy works in a fixed order: the selected items one after the other, and the names in a
//! folder sorted. So one position says which files are done, and nothing has to be looked at
//! twice. The position, the totals before it and the item that waits to come back are saved
//! before each step that changes the destination.
//!
//! What the copy wrote is known by the same order, except for names that a service or a disk
//! treats as one. Those, and everything in folders that became one, are saved by name. A folder
//! without such names adds nothing to the record, however long it is.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::super::landing::{OldNames, Spot};
use super::super::strategy::{interrupted, unless_interrupted};
use super::{other_names, Endpoint, TransferTotals};
use crate::infra::job::prelude::*;
use crate::ops::indexing::state::EntryKind;
use crate::service::network::protocol::folder_tree::fold_key;
use crate::volume::backend::HeldNames;
use crate::volume::error::VolumeError;

/// Failures and notes that every record holds. A pause saves all of them.
const BRIEF: usize = 100;

/// The item that a run works on. All items before it are done.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Position {
	/// Which of the selected items it is, or is in
	pub source: usize,
	pub path: String,
	/// Where it goes
	pub place: String,
	/// Whether it has this place already. What is there was left by the copy, or waits to be
	/// written over.
	begun: bool,
	/// Whether the service moves it in one step
	pub renames: bool,
	/// How many of the folders around it are done with it, counted from the inside
	#[serde(default)]
	pub closes: usize,
	/// Whether the new item is whole, and only its source has to go
	#[serde(default)]
	pub arrived: bool,
	/// The files and bytes that it adds to the totals once it is moved
	#[serde(default)]
	pub adds: (usize, u64),
}

/// An item from before the copy that nothing replaces in one step, while the copy writes the new
/// one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Aside {
	/// Where it was, and where the new item goes
	pub place: String,
	/// The name it has meanwhile. `None` when it kept its own, as the service has a file and a
	/// folder of one name side by side.
	pub name: Option<String>,
	/// Whether it has that name by now. One that is gone after this was let go.
	pub is_moved: bool,
	pub is_folder: bool,
	/// The counts before the new item, for the case that it has to go again
	pub copied: usize,
	pub bytes: u64,
	pub failures: usize,
	/// Whether it is the source, on its way to another spelling of its own name
	pub is_source: bool,
}

/// The selected item at work.
#[derive(Default)]
pub(super) struct Selected {
	/// Its bytes, when they are known already
	pub size: Option<u64>,
	/// The item, when it is somewhere in what is at the destination. A folder that joins that
	/// one can then come back to where it is.
	pub inside: Option<Endpoint>,
	/// Its path
	pub path: String,
}

/// What is settled once for a whole job, and would look different to a later run.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct Batch {
	/// Whether the items go into the destination, or take its place
	pub into_folder: bool,
	/// Of all sources, or 0 when it is not known
	pub total_bytes: u64,
}

/// Saved in the job's checkpoint before each item that a cloud copy writes.
#[derive(Debug, Default, Serialize, Deserialize)]
struct CloudCopyCheckpoint {
	/// Destination of the file being written. Only WingDrive 3.20 and older saved this, and
	/// nothing else.
	writing: Option<String>,
	#[serde(default)]
	batch: Option<Batch>,
	#[serde(default)]
	at: Option<Position>,
	#[serde(default)]
	totals: TransferTotals,
	#[serde(default)]
	aside: Option<Aside>,
	#[serde(default)]
	names: KeptNames,
	/// Names that a service told apart by numbers, by folder
	#[serde(default)]
	held: HashMap<String, HeldNames>,
}

/// Where the record of a copy goes.
#[derive(Clone, Copy)]
enum Keeper<'a> {
	Nobody,
	Job(&'a JobContext<'a>),
	/// Lets a test end a run anywhere and start the next one from its record.
	#[cfg(test)]
	Test(&'a std::sync::Mutex<Option<Vec<u8>>>),
}

/// What an earlier run did with an item.
pub(super) enum Turn {
	/// It is done, or it failed or was skipped.
	Done,
	/// It has this place, and the earlier run stopped at it.
	At(String),
	/// A folder with this place. The earlier run stopped at an item in it.
	Inside(String),
	New,
}

/// What a cloud copy records so that a run after a pause or a restart goes on where the last
/// one stopped, see the [module](self).
///
/// The record of a job that WingDrive 3.20 began holds only the file it was writing. Such a run
/// replaces that file, and takes a file of the source's size as copied. A move deletes the
/// source of each file it finished, so there every source that is left still has to be copied.
pub struct TransferJournal<'a> {
	keeper: Keeper<'a>,
	/// Destination the stopped run of an older version was writing.
	interrupted: Option<String>,
	/// Whether an older version began the job.
	pub(super) resumed: bool,
	pub(super) batch: Option<Batch>,
	/// Where the earlier run stopped, until this one gets there
	earlier: Option<Position>,
	/// Whether that item turned out to be done
	passed: bool,
	/// Which of the selected items is at work
	pub(super) source: usize,
	/// See [`Position::closes`], for the item at work
	pub(super) closes: usize,
	pub(super) selected: Selected,
	/// The bytes of the selected items, as far as this run asked for them
	pub(super) sizes: Vec<Option<u64>>,
	/// Whether the job has to stop at the next item. It is told only once.
	stops: bool,
	at: Option<Position>,
	pub(super) aside: Option<Aside>,
	pub(super) places: Places,
	pub(super) held: HashMap<String, HeldNames>,
}

impl<'a> TransferJournal<'a> {
	/// A journal that records nothing, for transfers outside a job.
	pub fn none() -> Self {
		Self::of(Keeper::Nobody)
	}

	#[cfg(test)]
	pub(super) fn of_3_20(writing: Option<String>) -> Self {
		let checkpoint = CloudCopyCheckpoint {
			writing,
			..Default::default()
		};
		Self::after(Keeper::Nobody, Some(checkpoint)).0
	}

	/// Goes on from `record`, and keeps it up to date.
	#[cfg(test)]
	pub(super) fn from_record(
		record: &'a std::sync::Mutex<Option<Vec<u8>>>,
	) -> (Self, TransferTotals) {
		let saved = record.lock().unwrap().clone();
		let checkpoint = saved.map(|saved| rmp_serde::from_slice(&saved).unwrap());
		Self::after(Keeper::Test(record), checkpoint)
	}

	fn of(keeper: Keeper<'a>) -> Self {
		Self {
			keeper,
			interrupted: None,
			resumed: false,
			batch: None,
			earlier: None,
			passed: false,
			source: 0,
			closes: 0,
			selected: Selected::default(),
			sizes: Vec::new(),
			stops: false,
			at: None,
			aside: None,
			places: Places::default(),
			held: HashMap::new(),
		}
	}

	/// Loads what an earlier run of the job recorded, with its totals.
	pub(super) async fn load(ctx: &'a JobContext<'a>) -> (Self, TransferTotals) {
		let checkpoint = ctx.load_state().await.ok().flatten();
		Self::after(Keeper::Job(ctx), checkpoint)
	}

	fn after(
		keeper: Keeper<'a>,
		checkpoint: Option<CloudCopyCheckpoint>,
	) -> (Self, TransferTotals) {
		let mut journal = Self::of(keeper);
		let Some(checkpoint) = checkpoint else {
			return (journal, TransferTotals::default());
		};
		if checkpoint.batch.is_none() {
			journal.resumed = true;
			journal.interrupted = checkpoint.writing;
			return (journal, TransferTotals::default());
		}
		journal.batch = checkpoint.batch;
		journal.earlier = checkpoint.at.clone();
		journal.at = checkpoint.at;
		journal.aside = checkpoint.aside;
		journal.places = Places::with(checkpoint.names);
		journal.held = checkpoint.held;
		(journal, checkpoint.totals)
	}

	/// Waits for something that a pause or a cancel of the job may cut short.
	pub(super) async fn wait<T>(&self, wait: impl Future<Output = T>) -> Result<T, VolumeError> {
		if self.stops {
			return Err(interrupted().into());
		}
		match self.keeper {
			Keeper::Job(ctx) => Ok(unless_interrupted(ctx, wait).await?),
			_ => Ok(wait.await),
		}
	}

	/// Asks for the size of an item that is done. When the job has to stop meanwhile, it does so
	/// at the next item, as this one still has to be counted.
	pub(super) async fn measure(
		&mut self,
		size: impl Future<Output = Result<u64, VolumeError>>,
	) -> u64 {
		match self.wait(size).await {
			Ok(size) => size.unwrap_or(0),
			Err(_) => {
				self.stops = true;
				0
			}
		}
	}

	/// Fails when the job has to stop.
	async fn check(&self) -> Result<(), VolumeError> {
		if self.stops {
			return Err(interrupted().into());
		}
		if let Keeper::Job(ctx) = self.keeper {
			ctx.check_interrupt().await.map_err(|_| interrupted())?;
		}
		Ok(())
	}

	/// Whether a stopped job goes on later. Otherwise it was cancelled.
	pub(super) fn is_paused(&self) -> bool {
		matches!(self.keeper, Keeper::Job(ctx) if ctx.interruption() == Some(Interruption::Pause))
	}

	/// What the earlier run did with `source`.
	pub(super) fn turn(&self, source: &Endpoint) -> Turn {
		let Some(at) = &self.earlier else {
			return Turn::New;
		};
		let path = source.raw_path();
		let (path, stopped) = (Path::new(&path), Path::new(&at.path));
		match self.source.cmp(&at.source) {
			Ordering::Less => Turn::Done,
			Ordering::Greater => Turn::New,
			Ordering::Equal if path == stopped && self.passed => Turn::Done,
			Ordering::Equal if path == stopped && at.begun => Turn::At(at.place.clone()),
			Ordering::Equal if path == stopped => Turn::New,
			Ordering::Equal => match stopped.strip_prefix(path) {
				// Both sides are as deep, also where a folder got another name.
				Ok(rest) => Path::new(&at.place)
					.ancestors()
					.nth(rest.components().count())
					.map_or(Turn::New, |place| {
						Turn::Inside(place.to_string_lossy().into_owned())
					}),
				Err(_) if path < stopped => Turn::Done,
				Err(_) => Turn::New,
			},
		}
	}

	/// The copy gets to `source` now. A stop from here on goes on with it.
	pub(super) async fn reach(
		&mut self,
		source: &Endpoint,
		wanted: &Endpoint,
	) -> Result<(), VolumeError> {
		match self.turn(source) {
			// The position in there is the better one.
			Turn::Inside(_) => {}
			Turn::At(_) => self.earlier = None,
			Turn::Done | Turn::New => {
				self.earlier = None;
				self.at = Some(self.position(source, wanted, false));
			}
		}
		self.check().await
	}

	fn position(&self, source: &Endpoint, place: &Endpoint, begun: bool) -> Position {
		Position {
			source: self.source,
			path: source.raw_path(),
			place: place.raw_path(),
			begun,
			renames: false,
			closes: self.closes,
			arrived: false,
			adds: (0, 0),
		}
	}

	/// The next step changes the destination, so what it does is saved first.
	pub(super) async fn begin(
		&mut self,
		source: &Endpoint,
		place: &Endpoint,
		renames: bool,
		totals: &TransferTotals,
	) {
		if self.earlier.is_none() {
			self.at = Some(self.position(source, place, true));
		}
		if let Some(at) = &mut self.at {
			at.renames = renames;
			at.adds.0 = usize::from(renames);
		}
		self.save(totals.brief(BRIEF)).await;
	}

	/// The copy goes into the folder `source`. An earlier run that was in it saved a position
	/// that says more.
	pub(super) async fn open(
		&mut self,
		source: &Endpoint,
		place: &Endpoint,
		totals: &TransferTotals,
	) {
		if self.earlier.is_none() {
			self.begin(source, place, false, totals).await;
		}
	}

	/// The new item at `place` is whole, and a move removes its source next. A later run takes
	/// a source that is gone for moved only after this. Without it, a disk was unplugged or
	/// somebody took the item away, and what is at `place` can be the old one. `adds` are the
	/// files and bytes that `totals` do not have yet.
	pub(super) async fn arrived(
		&mut self,
		source: &Endpoint,
		place: &Endpoint,
		adds: (usize, u64),
		totals: &TransferTotals,
	) {
		self.earlier = None;
		self.at = Some(Position {
			arrived: true,
			adds,
			..self.position(source, place, true)
		});
		self.save(totals.brief(BRIEF)).await;
	}

	/// Saves everything, for a job that goes on later.
	pub(super) async fn pause(&self, totals: &TransferTotals) {
		self.save(totals.clone()).await;
	}

	pub(super) async fn save(&self, totals: TransferTotals) {
		let checkpoint = CloudCopyCheckpoint {
			writing: None,
			batch: Some(self.batch.unwrap_or_default()),
			at: self.at.clone(),
			totals,
			aside: self.aside.clone(),
			names: self.places.kept.clone(),
			held: self.held.clone(),
		};
		match self.keeper {
			Keeper::Nobody => {}
			Keeper::Job(ctx) => {
				if let Err(error) = ctx.save_state(&checkpoint).await {
					ctx.log(format!("Could not record the file being copied: {error}"));
				}
			}
			#[cfg(test)]
			Keeper::Test(record) => {
				*record.lock().unwrap() = Some(rmp_serde::to_vec(&checkpoint).unwrap());
			}
		}
	}

	/// The item that the earlier run was at, if it had begun with it.
	pub(super) fn stopped_at(&self) -> Option<Position> {
		self.earlier.clone().filter(|at| at.begun)
	}

	/// The earlier run finished that item after all, and could not say so any more. The totals
	/// have it now, and a pause can save them before the position moves on.
	pub(super) fn pass(&mut self) {
		self.passed = true;
		if let Some(at) = &mut self.at {
			at.adds = (0, 0);
		}
	}

	/// The way from `folder` to the item that the earlier run stopped at, if that is in it.
	fn way_from(&self, folder: &Endpoint) -> Option<(&Position, &Path)> {
		let at = self.earlier.as_ref()?;
		let way = Path::new(&at.path).strip_prefix(folder.path()).ok()?;
		(at.source == self.source).then_some((at, way))
	}

	/// Whether the earlier run moved `source` with all that was in it, so that nobody else took
	/// it away.
	pub(super) fn has_moved(&self, source: &Endpoint) -> bool {
		let way = self.way_from(source).filter(|_| self.passed);
		way.is_some_and(|(at, way)| way.components().count() <= at.closes)
	}

	/// Whether the earlier run got past the selected item at work. The totals have what came of it.
	pub(super) fn is_past(&self) -> bool {
		let earlier = self.earlier.as_ref();
		earlier.is_some_and(|at| self.source < at.source)
	}

	/// Whether the earlier run moved all of the selected item at work, by the record alone.
	/// `depth` is how deep the place of a selected item is.
	pub(super) fn has_moved_all(&self, depth: usize) -> bool {
		let at = self.earlier.as_ref().filter(|_| self.passed);
		at.is_some_and(|at| {
			let below = Path::new(&at.place)
				.components()
				.count()
				.saturating_sub(depth);
			at.source == self.source && below <= at.closes
		})
	}

	/// The name in `folder` of the item that the earlier run stopped at or in.
	pub(super) fn stopped_in(&self, folder: &Endpoint) -> Option<String> {
		let (_, way) = self.way_from(folder)?;
		let name = way.components().next()?;
		Some(name.as_os_str().to_string_lossy().into_owned())
	}

	/// The item that waits to come back when the new one at `place` does not arrive.
	pub(super) fn aside_of(&self, place: &str) -> Option<Aside> {
		self.aside.clone().filter(|aside| aside.place == place)
	}

	/// The same for `place` and everything below it.
	pub(super) fn aside_in(&self, place: &Endpoint) -> Option<Aside> {
		let is_in = |aside: &Aside| Path::new(&aside.place).starts_with(place.path());
		self.aside.clone().filter(is_in)
	}

	/// The new item did not arrive, and what it was to replace gets its name back next. A run
	/// that is killed in between has to begin with this item again. Otherwise the next one would
	/// miss the old item under its other name, and take it for one that was let go.
	pub(super) async fn start_over(&mut self, old: &Aside, totals: &TransferTotals) {
		let Some(at) = &self.at else {
			return;
		};
		let Ok(way) = Path::new(&at.place).strip_prefix(&old.place) else {
			return;
		};
		// Both sides are as deep.
		let depth = way.components().count();
		let Some(path) = Path::new(&at.path).ancestors().nth(depth) else {
			return;
		};
		let at = Position {
			source: at.source,
			path: path.to_string_lossy().into_owned(),
			place: old.place.clone(),
			begun: true,
			renames: false,
			closes: at.closes.saturating_sub(depth),
			arrived: false,
			adds: (0, 0),
		};
		self.at = Some(at);
		self.aside = Some(Aside {
			is_moved: false,
			..old.clone()
		});
		self.save(totals.before(old).brief(BRIEF)).await;
	}

	/// Whether the run of an older version was writing the file at `destination`.
	fn was_writing(&self, destination: &Endpoint) -> bool {
		self.interrupted.as_deref() == Some(destination.display().as_str())
	}

	/// Whether the file at `destination` is the part that the run of an older version left. What
	/// this run wrote or moved to the same path since then is complete, and may be the only copy.
	pub(super) async fn left_unfinished(
		&mut self,
		destination: &Endpoint,
	) -> Result<bool, VolumeError> {
		if !self.was_writing(destination) {
			return Ok(false);
		}
		let is_old = matches!(self.places.look(destination).await?, Spot::Old(_));
		Ok(is_old || self.places.own_name(destination).is_none())
	}

	/// Whether the run of an older version copied the file `source` to the file `destination`.
	pub(super) async fn has_finished(
		&self,
		source: &Endpoint,
		destination: &Endpoint,
		is_move: bool,
	) -> Result<bool, VolumeError> {
		Ok(self.resumed && !is_move && destination.size().await? == source.size().await?)
	}

	/// The first other name for `source` that is free, or that a run of an older version gave
	/// it. With it comes whether that run finished the file.
	pub(super) async fn another_name(
		&mut self,
		source: &Endpoint,
		destination: &Endpoint,
		kind: EntryKind,
		is_move: bool,
	) -> Result<(Endpoint, bool), VolumeError> {
		for candidate in other_names(destination) {
			let Some(existing) = candidate.kind().await? else {
				return Ok((candidate, false));
			};
			let files = kind == EntryKind::File && existing == EntryKind::File;
			if !self.resumed || !files {
				continue;
			}
			if self.left_unfinished(&candidate).await? {
				candidate.remove(existing).await?;
				return Ok((candidate, false));
			}
			let is_old = matches!(self.places.look(&candidate).await?, Spot::Old(_));
			if is_old && self.has_finished(source, &candidate, is_move).await? {
				return Ok((candidate, true));
			}
		}
		unreachable!("an unbounded counter always finds a free name")
	}
}

/// The names that some service or disk may treat as one, among items that go to one folder.
#[derive(Default)]
pub(super) struct Siblings {
	all: HashSet<String>,
	twins: HashSet<String>,
}

impl Siblings {
	pub(super) fn of<'n>(names: impl IntoIterator<Item = &'n str>) -> Self {
		let mut siblings = Self::default();
		for name in names {
			let key = fold_key(name);
			if !siblings.all.insert(key.clone()) {
				siblings.twins.insert(key);
			}
		}
		siblings
	}

	/// Whether one of the others may want the name `given` of an item that asked for `wanted`.
	pub(super) fn may_want(&self, wanted: &str, given: &str) -> bool {
		let (wanted, given) = (fold_key(wanted), fold_key(given));
		self.twins.contains(&wanted) || (wanted != given && self.all.contains(&given))
	}
}

/// The names in one folder of the destination.
#[derive(Default)]
struct Names {
	/// Listed when something is in the way for the first time, as a folder on a service can
	/// be long.
	old: Option<OldNames>,
	/// Names of what the copy wrote or merged into, by the form that all spellings of a name
	/// share
	own: HashMap<String, Vec<String>>,
}

/// The names of this copy that a later run could not tell from old ones.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct KeptNames {
	by_folder: HashMap<String, Vec<String>>,
	/// Folders that another folder of the copy may become one with
	shared: HashSet<String>,
	/// Those of them that the copy made, so that all in them is its own
	made: HashSet<String>,
}

/// Whose the items in the folders of the destination are, by the rule of [`landing`].
///
/// [`landing`]: super::super::landing
#[derive(Default)]
pub(super) struct Places {
	folders: HashMap<String, Names>,
	kept: KeptNames,
}

impl Places {
	fn with(kept: KeptNames) -> Self {
		let mut folders = HashMap::<String, Names>::new();
		for (folder, names) in &kept.by_folder {
			let own = &mut folders.entry(folder.clone()).or_default().own;
			for name in names {
				own.entry(fold_key(name)).or_default().push(name.clone());
			}
		}
		Self { folders, kept }
	}

	/// Whose the item is that `place` leads to.
	pub(super) async fn look(&mut self, place: &Endpoint) -> Result<Spot, VolumeError> {
		let (Some(folder), Some(name)) = (place.parent(), place.name()) else {
			return Ok(Spot::Own);
		};
		let is_made = self.is_made(&folder);
		let Names { old, own } = self.folders.entry(folder.display()).or_default();
		if old.is_none() {
			let listed = folder.children().await?;
			if is_made {
				// A service moves a folder in one step, so nobody saw these names before.
				for name in &listed {
					let own = own.entry(fold_key(name)).or_default();
					if !own.contains(name) {
						own.push(name.clone());
					}
				}
			}
			*old = Some(old_names(listed, own));
		}
		let Some(old) = old else {
			return Ok(Spot::Own);
		};
		if let Endpoint::Local(path) = place {
			let found = tokio::fs::symlink_metadata(path).await?;
			// Some disks do not tell which item it is, and then both files stay. That would
			// split a folder in two, so there the names decide.
			if !found.is_dir() {
				return Ok(old.on_disk(path, &found).await);
			}
		}
		Ok(old.on_service(OsStr::new(&name), own.contains_key(&fold_key(&name))))
	}

	/// The name of the item of this copy that `place` leads to, when there is only one.
	pub(super) fn own_name(&self, place: &Endpoint) -> Option<String> {
		let name = place.name()?;
		let own = &self.folders.get(&place.parent()?.display())?.own;
		match own.get(&fold_key(&name))?.as_slice() {
			own if own.contains(&name) => Some(name),
			[only] => Some(only.clone()),
			_ => None,
		}
	}

	/// The copy writes to `place` now. `replaced` is the old name of what was there, and
	/// `wanted` says whether another item may want the name.
	pub(super) fn take(
		&mut self,
		place: &Endpoint,
		kind: EntryKind,
		replaced: Option<&str>,
		wanted: bool,
	) {
		let (Some(folder), Some(name)) = (place.parent(), place.name()) else {
			return;
		};
		let folder = folder.display();
		if wanted || self.kept.shared.contains(&folder) {
			if kind == EntryKind::Directory {
				self.kept.shared.insert(place.display());
			}
			let kept = self.kept.by_folder.entry(folder.clone()).or_default();
			if !kept.contains(&name) {
				kept.push(name.clone());
			}
		}
		let names = self.folders.entry(folder).or_default();
		if let Some(old) = &mut names.old {
			for taken in [Some(&name[..]), replaced].into_iter().flatten() {
				old.remove(OsStr::new(taken));
			}
		}
		let own = names.own.entry(fold_key(&name)).or_default();
		if !own.contains(&name) {
			own.push(name);
		}
	}

	/// The copy made `folder`, where nothing was before.
	pub(super) fn made(&mut self, folder: &Endpoint) {
		let folder = folder.display();
		if self.kept.shared.contains(&folder) {
			self.kept.made.insert(folder);
		}
	}

	fn is_made(&self, folder: &Endpoint) -> bool {
		!self.kept.made.is_empty()
			&& std::iter::successors(Some(folder.clone()), Endpoint::parent)
				.any(|folder| self.kept.made.contains(&folder.display()))
	}

	/// Whether the copy gave `name` to an item in `folder`, as far as this run knows.
	pub(super) fn wrote(&self, folder: &Endpoint, name: &str) -> bool {
		let names = self.folders.get(&folder.display());
		names
			.and_then(|names| names.own.get(&fold_key(name)))
			.is_some_and(|own| own.iter().any(|it| it == name))
	}

	/// Nothing that is in `folder` now may be replaced.
	pub(super) fn keep_all(&mut self, folder: &Endpoint) {
		self.folders.entry(folder.display()).or_default().old = Some(OldNames::default());
	}
}

/// The names in `listed` that are not from the copy, which wrote `own`.
fn old_names(listed: Vec<String>, own: &HashMap<String, Vec<String>>) -> OldNames {
	let all: HashSet<&String> = listed.iter().collect();
	let is_old = |name: &&String| {
		// The service may list what the copy wrote under another spelling.
		!own.get(&fold_key(name)).is_some_and(|own| {
			own.contains(name) || own.iter().any(|written| !all.contains(written))
		})
	};
	OldNames::new(listed.iter().filter(is_old).map(OsString::from).collect())
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The record that WingDrive 3.20 wrote, for a job that goes on after an update.
	#[test]
	fn a_record_of_3_20_is_read() {
		#[derive(Serialize)]
		struct Before {
			writing: Option<String>,
		}
		let before = Before {
			writing: Some("gdrive://a/box/a.txt".into()),
		};
		let record = std::sync::Mutex::new(Some(rmp_serde::to_vec(&before).unwrap()));
		let (journal, _) = TransferJournal::from_record(&record);
		assert!(journal.resumed);
		assert_eq!(journal.interrupted, before.writing);
		assert!(journal.batch.is_none());
	}

	#[test]
	fn a_position_tells_what_is_done() {
		let mut journal = TransferJournal::none();
		journal.earlier = Some(Position {
			source: 1,
			path: "from/box/Docs/b.txt".into(),
			place: "to/box/Docs (2)/b.txt".into(),
			begun: true,
			renames: false,
			closes: 1,
			arrived: true,
			adds: (1, 5),
		});
		let mut said = Vec::new();
		for (source, path) in [
			(0, "from/z"),
			(1, "from/box"),
			(1, "from/box/A"),
			(1, "from/box/Docs"),
			(1, "from/box/Docs/a.txt"),
			(1, "from/box/Docs/b.txt"),
			(1, "from/box/Docs/c.txt"),
			(1, "from/box/Docs.txt"),
			(1, "from/box/a"),
			(2, "from/a"),
		] {
			journal.source = source;
			said.push(match journal.turn(&Endpoint::Local(path.into())) {
				Turn::Done => "done".to_string(),
				Turn::At(place) => format!("at {place}"),
				Turn::Inside(place) => format!("in {place}"),
				Turn::New => "new".to_string(),
			});
		}
		let expected = [
			"done",
			"in to/box",
			"done",
			"in to/box/Docs (2)",
			"done",
			"at to/box/Docs (2)/b.txt",
			"new",
			"new",
			"new",
			"new",
		];
		assert_eq!(said, expected);

		// "b.txt" was the last one in "Docs", and "box" has more.
		journal.source = 1;
		let moved = |journal: &TransferJournal, path: &str| {
			journal.has_moved(&Endpoint::Local(path.into()))
		};
		assert!(!moved(&journal, "from/box/Docs"));
		journal.pass();
		assert!(moved(&journal, "from/box/Docs/b.txt"));
		assert!(moved(&journal, "from/box/Docs"));
		assert!(!moved(&journal, "from/box"));
		assert!(!moved(&journal, "from/box/Docs/c.txt"));
		let stopped_in = |path: &str| journal.stopped_in(&Endpoint::Local(path.into()));
		assert_eq!(stopped_in("from/box").as_deref(), Some("Docs"));
		assert_eq!(stopped_in("from/box/Docs").as_deref(), Some("b.txt"));
		assert_eq!(stopped_in("from/box/A"), None);
	}

	/// One position is enough for a folder of any length. Names are only kept where another
	/// item can want them.
	#[test]
	fn only_names_that_others_may_want_are_kept() {
		let names = ["a.txt", "A.txt", "b.txt", "b (2).txt"];
		let siblings = Siblings::of(names);
		let asked = [
			("a.txt", "a.txt", true),
			("b.txt", "b.txt", false),
			("b.txt", "b (2).txt", true),
			("b.txt", "b (3).txt", false),
		];
		for (wanted, given, kept) in asked {
			assert_eq!(siblings.may_want(wanted, given), kept, "{wanted}, {given}");
		}
	}
}
