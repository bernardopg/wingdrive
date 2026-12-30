//! Copies and moves with a cloud volume that fail, stop and go on.
//!
//! The jobs are real ones and the service is a local fake of Google Drive
//! (`helpers/fake_google.rs`), which can refuse a request or leave it without an answer at a
//! chosen byte of a file. Two accounts stand for two services. No real service was asked.
//!
//! ```bash
//! cargo test -p wing-core --test cloud_copy_test -- --test-threads=1
//! ```

#[path = "helpers/fake_google.rs"]
mod fake_google;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use anyhow::{anyhow, Result};
use fake_google::{FakeGoogle, FakeUser, Faults, FOLDER};
use tempfile::TempDir;
use wing_core::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::job::{output::JobOutput, progress::Progress, types::JobId},
	library::Library,
	ops::files::copy::{
		action::FileConflictResolution,
		job::{CopyOptions, FileCopyJob, MoveMode},
	},
	service::integrations::{google::oauth::GoogleService, ConnectStatus, ConnectionMode},
	volume::backend::{CloudServiceType, TRANSFER_CHUNK_SIZE},
	Core,
};

/// Limit for everything that waits for another task.
const LIMIT: Duration = Duration::from_secs(60);

/// How long a pause or a cancel may take. A file that gets no answer would hold it up for ever.
const AT_ONCE: Duration = Duration::from_secs(20);

const REPLACE: Option<FileConflictResolution> = Some(FileConflictResolution::Overwrite);

/// `Core` finds the fake through environment variables, which this process has only once.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A daemon with the Drives of two accounts, and a folder on this device.
struct World {
	fake: FakeGoogle,
	library: Arc<Library>,
	dir: TempDir,
	core: Core,
	_env: tokio::sync::MutexGuard<'static, ()>,
}

async fn world() -> Result<World> {
	let env = ENV_LOCK.lock().await;
	let user = |name: &str, sub: &str| FakeUser {
		code: format!("code-{name}"),
		sub: sub.into(),
		email: format!("{name}@example.com"),
		name: name.into(),
	};
	let fake = FakeGoogle::start(vec![user("ana", "1001"), user("bruno", "2002")]).await;
	// The folders of every case from the start: WingDrive remembers a listing for a while, and
	// would not see one that somebody adds later.
	for number in 0..40 {
		for name in ["from", "to"] {
			let mut state = fake.state.lock().unwrap();
			state.insert(&format!("{name}{number}"), FOLDER, "root", b"");
		}
	}
	std::env::set_var("WINGDRIVE_GOOGLE_ENDPOINTS_BASE", &fake.base_url);
	std::env::set_var(
		"WINGDRIVE_GOOGLE_CLIENT_ID",
		"test.apps.googleusercontent.com",
	);
	std::env::set_var("WINGDRIVE_GOOGLE_CLIENT_SECRET", "test-secret");
	let dir = TempDir::new()?;
	let core = Core::new(dir.path().join("data"))
		.await
		.map_err(|e| anyhow!(e.to_string()))?;
	let library = core
		.libraries
		.create_library("Cloud", None, core.context.clone())
		.await?;
	for name in ["ana", "bruno"] {
		connect(&core, &library, name).await?;
	}
	std::fs::create_dir(dir.path().join("here"))?;
	Ok(World {
		fake,
		library,
		dir,
		core,
		_env: env,
	})
}

async fn connect(core: &Core, library: &Arc<Library>, name: &str) -> Result<()> {
	let integrations = core.context.integrations.clone();
	let (session, url) = integrations
		.start_google_connect(
			library.clone(),
			ConnectionMode::App,
			vec![GoogleService::Drive],
			None,
		)
		.await?;
	let url = url::Url::parse(&url)?;
	let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
	let callback = format!(
		"{}?code=code-{name}&state={}",
		query["redirect_uri"], query["state"]
	);
	reqwest::get(&callback).await?;
	tokio::time::timeout(LIMIT, async {
		loop {
			match integrations.connect_status(library.id(), session).await {
				Some(ConnectStatus::Completed { .. }) => return Ok(()),
				Some(ConnectStatus::Pending) => {}
				status => return Err(anyhow!("{name} did not connect: {status:?}")),
			}
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await?
}

/// Where a path of these tests is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
	Here,
	Ana,
	Bruno,
}
use Place::{Ana, Bruno, Here};

/// Everything in the Drives by its path. A path holds more than one file when names are the same.
type Tree = BTreeMap<String, Vec<Stored>>;

#[derive(Clone, Debug, PartialEq)]
struct Stored {
	content: Vec<u8>,
	id: String,
	version: u64,
}

impl World {
	fn path(&self, place: Place, path: &str) -> WingPath {
		match place {
			Here => {
				let mut local = self.dir.path().join("here");
				local.extend(path.split('/').filter(|part| !part.is_empty()));
				WingPath::local(local)
			}
			Ana | Bruno => WingPath::Cloud {
				service: CloudServiceType::GoogleDrive,
				identifier: match place {
					Ana => "ana@example.com".into(),
					_ => "bruno@example.com".into(),
				},
				path: path.into(),
			},
		}
	}

	/// Adds a file as if somebody else had put it there, and returns its id.
	fn put(&self, place: Place, path: &str, content: &[u8]) -> String {
		if place == Here {
			let WingPath::Physical { path, .. } = self.path(Here, path) else {
				unreachable!("a local path");
			};
			std::fs::create_dir_all(path.parent().unwrap()).unwrap();
			std::fs::write(path, content).unwrap();
			return String::new();
		}
		let mut state = self.fake.state.lock().unwrap();
		let mut parent = "root".to_string();
		let mut parts: Vec<&str> = path.split('/').collect();
		let name = parts.pop().unwrap();
		for part in parts {
			let known = state.files.values().find(|file| {
				file.name == part && file.mime == FOLDER && file.parents.contains(&parent)
			});
			parent = match known.map(|file| file.id.clone()) {
				Some(id) => id,
				None => state.insert(part, FOLDER, &parent, b""),
			};
		}
		state.insert(name, "application/octet-stream", &parent, content)
	}

	fn drives(&self) -> Tree {
		let state = self.fake.state.lock().unwrap();
		let mut tree = Tree::new();
		for file in state.files.values() {
			let mut path = file.name.clone();
			let mut parent = file.parents[0].clone();
			let mut gone = file.trashed;
			while let Some(folder) = state.files.get(&parent) {
				path = format!("{}/{path}", folder.name);
				gone |= folder.trashed;
				parent = folder.parents[0].clone();
			}
			if gone {
				continue;
			}
			// A folder shows as a path with a slash at the end.
			if file.mime == FOLDER {
				path.push('/');
			}
			tree.entry(path).or_default().push(Stored {
				content: file.content.clone(),
				id: file.id.clone(),
				version: file.version,
			});
		}
		for files in tree.values_mut() {
			files.sort_by(|a, b| a.content.cmp(&b.content));
		}
		tree
	}

	/// The files below a folder with their contents, by the path in that folder.
	fn files(&self, place: Place, folder: &str) -> Vec<(String, Vec<u8>)> {
		let mut found = Vec::new();
		if place == Here {
			let WingPath::Physical { path: root, .. } = self.path(Here, folder) else {
				unreachable!("a local path");
			};
			let mut pending = vec![root.clone()];
			while let Some(path) = pending.pop() {
				if path.is_dir() {
					pending.extend(path.read_dir().unwrap().map(|entry| entry.unwrap().path()));
				} else if path.exists() {
					let name: Vec<_> = path.strip_prefix(&root).unwrap().iter().collect();
					let name: Vec<_> = name.iter().map(|part| part.to_string_lossy()).collect();
					found.push((name.join("/"), std::fs::read(&path).unwrap()));
				}
			}
		} else {
			let below = format!("{folder}/");
			for (path, files) in self.drives() {
				if let Some(path) = path.strip_prefix(&below).filter(|path| !path.is_empty()) {
					if !path.ends_with('/') {
						found.extend(files.into_iter().map(|it| (path.to_string(), it.content)));
					}
				}
			}
		}
		found.sort();
		found
	}

	/// Takes the volume of an account away, as when it is removed from the library.
	async fn disconnect(&self, place: Place) {
		let WingPath::Cloud {
			service,
			identifier,
			..
		} = self.path(place, "")
		else {
			unreachable!("a cloud path");
		};
		let volumes = &self.core.context.volume_manager;
		if let Some(volume) = volumes.find_cloud_volume(service, &identifier).await {
			volumes.unregister_cloud_volume(&volume.fingerprint).await;
		}
	}

	fn faults(&self, faults: Faults) {
		self.fake.state.lock().unwrap().faults = faults;
	}

	fn job(&self, way: Way, sources: &[&str], destination: &str, is_move: bool) -> FileCopyJob {
		let (from, to) = way.places();
		let sources = sources.iter().map(|path| self.path(from, path)).collect();
		let options = CopyOptions {
			conflict_resolution: REPLACE,
			delete_after_copy: is_move,
			move_mode: is_move.then_some(MoveMode::Move),
			..Default::default()
		};
		FileCopyJob::new(WingPathBatch::new(sources), self.path(to, destination))
			.with_options(options)
	}

	async fn start(&self, job: FileCopyJob) -> Result<(JobId, tokio::task::JoinHandle<Ended>)> {
		let handle = self.library.jobs().dispatch(job).await?;
		let id = handle.id();
		let ended = async move {
			tokio::time::timeout(LIMIT, handle.wait())
				.await
				.map_err(|_| "the job does not end".to_string())?
				.map_err(|error| error.to_string())
		};
		Ok((id, tokio::spawn(ended)))
	}

	async fn run(&self, job: FileCopyJob) -> Ended {
		let (_, ended) = self.start(job).await.unwrap();
		ended.await.unwrap()
	}

	/// Waits until a request gets no answer.
	async fn until_stalled(&self) -> Result<()> {
		self.until("a request that gets no answer", || {
			self.fake.state.lock().unwrap().stalled > 0
		})
		.await
	}

	async fn until(&self, what: &str, reached: impl Fn() -> bool) -> Result<()> {
		tokio::time::timeout(LIMIT, async {
			while !reached() {
				tokio::time::sleep(Duration::from_millis(5)).await;
			}
		})
		.await
		.map_err(|_| anyhow!("waited for {what}"))
	}

	/// Pauses the job, lets the service work again and waits until the job is at rest.
	async fn pause(&self, id: JobId) -> Result<()> {
		tokio::time::timeout(AT_ONCE, self.library.jobs().pause_job(id))
			.await
			.map_err(|_| anyhow!("the job does not pause"))??;
		self.at_rest().await;
		self.faults(Faults::default());
		self.fake.state.lock().unwrap().stalled = 0;
		Ok(())
	}

	/// Until the task of a paused job stopped, a resume would find it running.
	async fn at_rest(&self) {
		let look = || (self.drives(), self.files(Here, ""));
		let mut before = look();
		loop {
			tokio::time::sleep(Duration::from_millis(300)).await;
			let now = look();
			if now == before {
				return;
			}
			before = now;
		}
	}

	async fn cancel(&self, id: JobId, ended: tokio::task::JoinHandle<Ended>) -> Result<()> {
		tokio::time::timeout(AT_ONCE, self.library.jobs().cancel_job(id))
			.await
			.map_err(|_| anyhow!("the job does not stop"))??;
		let ended = tokio::time::timeout(AT_ONCE, ended).await??;
		assert!(ended.is_err(), "{ended:?}");
		Ok(())
	}

	/// Closing an upload is a request of its own that nobody waits for.
	async fn no_upload_is_open(&self) -> Result<()> {
		self.until("the end of every upload", || {
			self.fake.state.lock().unwrap().open_sessions() == 0
		})
		.await
	}
}

type Ended = Result<JobOutput, String>;

/// (copied, failed, skipped, bytes) of a job that finished.
fn counts(ended: &Ended) -> (usize, usize, usize, u64) {
	match ended.as_ref().unwrap() {
		JobOutput::FileCopy {
			copied_count: done,
			failed_count,
			skipped_count,
			total_bytes,
			..
		}
		| JobOutput::FileMove {
			moved_count: done,
			failed_count,
			skipped_count,
			total_bytes,
			..
		} => (*done, *failed_count, *skipped_count, *total_bytes),
		other => panic!("unexpected output {other:?}"),
	}
}

/// From where to where.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
	Upload,
	Download,
	Between,
	Inside,
}

impl Way {
	fn places(self) -> (Place, Place) {
		match self {
			Self::Upload => (Here, Ana),
			Self::Download => (Ana, Here),
			Self::Between => (Ana, Bruno),
			Self::Inside => (Ana, Ana),
		}
	}
}

const WAYS: [Way; 4] = [Way::Upload, Way::Download, Way::Between, Way::Inside];

/// More than two of the ranges that a transfer sends.
fn long(byte: u8) -> Vec<u8> {
	vec![byte; 2 * TRANSFER_CHUNK_SIZE as usize + 5]
}

/// Neither the old file nor the new one was there after a transfer that failed: the old one
/// went before the transfer began.
#[tokio::test]
async fn a_replace_that_fails_leaves_the_old_file() -> Result<()> {
	let world = world().await?;
	let middle = Some(TRANSFER_CHUNK_SIZE);
	let full = Faults {
		full_at: middle,
		..Default::default()
	};
	let unreadable = Faults {
		unreadable_at: middle,
		..Default::default()
	};
	let cases = [
		(Way::Upload, full.clone(), false),
		(Way::Download, unreadable.clone(), false),
		(Way::Between, full, false),
		(Way::Between, unreadable, true),
		(
			Way::Inside,
			Faults {
				no_copies: true,
				..Default::default()
			},
			false,
		),
		(Way::Inside, Faults::default(), true),
	];
	for (number, (way, mut faults, is_move)) in cases.into_iter().enumerate() {
		let case = format!("{way:?}, move: {is_move}, {faults:?}");
		let (from, to) = way.places();
		let (source, destination) = (format!("from{number}"), format!("to{number}"));
		let id = world.put(from, &format!("{source}/a.bin"), &long(b'n'));
		world.put(to, &format!("{destination}/a.bin"), b"the old file");
		if way == Way::Inside && is_move {
			faults.fixed = Some(id);
		}
		world.faults(faults);
		let ended = world
			.run(world.job(way, &[&format!("{source}/a.bin")], &destination, is_move))
			.await;
		world.faults(Faults::default());

		assert!(ended.is_err(), "{case}: {ended:?}");
		let there = world.files(to, &destination);
		let names: Vec<_> = there.iter().map(|(name, _)| name).collect();
		assert_eq!(names, ["a.bin"], "{case}");
		assert!(there[0].1 == b"the old file", "{case}: another content");
		assert!(
			world.files(from, &source) == [("a.bin".to_string(), long(b'n'))],
			"{case}: the source changed"
		);
		world.no_upload_is_open().await?;
	}
	Ok(())
}

/// Drive lets two files have one name. The new content is a version of the old file where the
/// service can do that, and in no case a second file.
#[tokio::test]
async fn a_replaced_file_is_there_once() -> Result<()> {
	let world = world().await?;
	for (number, (way, is_move)) in WAYS
		.into_iter()
		.flat_map(|way| [(way, false), (way, true)])
		.enumerate()
	{
		let case = format!("{way:?}, move: {is_move}");
		let (from, to) = way.places();
		let (source, destination) = (format!("from{number}"), format!("to{number}"));
		world.put(from, &format!("{source}/a.txt"), b"new");
		let old = world.put(to, &format!("{destination}/a.txt"), b"old");
		let ended = world
			.run(world.job(way, &[&format!("{source}/a.txt")], &destination, is_move))
			.await;
		assert_eq!(counts(&ended).0, 1, "{case}");
		assert_eq!(
			world.files(to, &destination),
			[("a.txt".to_string(), b"new".to_vec())],
			"{case}"
		);
		assert_eq!(world.files(from, &source).is_empty(), is_move, "{case}");
		if matches!(way, Way::Upload | Way::Between) {
			let stored = &world.drives()[&format!("{destination}/a.txt")][0];
			assert_eq!((&stored.id, stored.version), (&old, 2), "{case}");
		}
	}
	Ok(())
}

/// Replace between two files of one name on Drive takes the one that shows this name, and
/// leaves the other one.
#[tokio::test]
async fn the_other_file_of_the_same_name_stays() -> Result<()> {
	let world = world().await?;
	for (number, is_move) in [false, true].into_iter().enumerate() {
		let (source, destination) = (format!("from{number}"), format!("to{number}"));
		world.put(Ana, &format!("{source}/a.txt"), b"new");
		world.put(Ana, &format!("{destination}/a.txt"), b"first");
		world.put(Ana, &format!("{destination}/a.txt"), b"second");
		let job = world.job(
			Way::Inside,
			&[&format!("{source}/a.txt")],
			&destination,
			is_move,
		);
		let ended = world.run(job).await;
		assert_eq!(counts(&ended).0, 1);
		let found = world.files(Ana, &destination);
		let contents: Vec<_> = found
			.iter()
			.map(|(name, it)| (&name[..], &it[..]))
			.collect();
		assert_eq!(
			contents,
			[("a.txt", &b"new"[..]), ("a.txt", &b"second"[..])],
			"move: {is_move}"
		);
	}
	Ok(())
}

/// A folder over a file, and a file over a folder. Nothing replaces such an item by itself.
#[tokio::test]
async fn an_item_of_another_kind_comes_back_when_its_replacement_fails() -> Result<()> {
	let world = world().await?;
	let mut number = 0;
	for way in WAYS {
		for by_folder in [true, false] {
			for fails in [true, false] {
				number += 1;
				let case = format!("{way:?}, by a folder: {by_folder}, fails: {fails}");
				let (from, to) = way.places();
				let (source, destination) = (format!("from{number}"), format!("to{number}"));
				let new = match by_folder {
					true => vec!["photos/1.txt", "photos/deep/2.bin", "photos/deep/3.txt"],
					false => vec!["photos"],
				};
				let old = match by_folder {
					true => vec!["photos"],
					false => vec!["photos/deep/old.txt", "photos/older.txt"],
				};
				let content = |name: &str| match name.ends_with(".txt") {
					true => name.as_bytes().to_vec(),
					false => long(b'n'),
				};
				for name in &new {
					world.put(from, &format!("{source}/{name}"), &content(name));
				}
				for name in &old {
					world.put(to, &format!("{destination}/{name}"), b"old");
				}
				if fails {
					world.faults(Faults {
						full_at: Some(TRANSFER_CHUNK_SIZE),
						unreadable_at: Some(TRANSFER_CHUNK_SIZE),
						no_copies: true,
						..Default::default()
					});
				}
				let job = world.job(way, &[&format!("{source}/photos")], &destination, false);
				let ended = world.run(job).await;
				world.faults(Faults::default());

				let there = world.files(to, &destination);
				let names: Vec<_> = there.iter().map(|(name, _)| &name[..]).collect();
				if fails {
					assert_eq!(names, old, "{case}: {ended:?}");
					assert!(there.iter().all(|(_, it)| it == b"old"), "{case}");
				} else {
					assert_eq!(names, new, "{case}: {ended:?}");
					assert!(there.iter().all(|(name, it)| *it == content(name)));
					assert_eq!(counts(&ended).0, new.len(), "{case}");
				}
			}
		}
	}
	Ok(())
}

/// A job that is paused where a file gets no answer any more, and goes on later.
#[tokio::test]
async fn a_pause_within_a_file_changes_nothing_in_the_result() -> Result<()> {
	let world = world().await?;
	let mut number = 0;
	for way in [Way::Upload, Way::Download, Way::Between] {
		for is_move in [false, true] {
			let mut results = Vec::new();
			for paused in [false, true] {
				number += 1;
				let (from, to) = way.places();
				let (source, destination) = (format!("from{number}"), format!("to{number}"));
				for (name, content) in [
					("box/1.txt", b"one".to_vec()),
					("box/2.bin", long(b'n')),
					("box/3.txt", b"three".to_vec()),
				] {
					world.put(from, &format!("{source}/{name}"), &content);
				}
				world.put(to, &format!("{destination}/box/2.bin"), b"old");
				world.put(to, &format!("{destination}/box/3.txt"), b"older");
				if paused {
					let at = Some(TRANSFER_CHUNK_SIZE);
					world.faults(match way {
						Way::Download => Faults {
							downloads_stall_at: at,
							..Default::default()
						},
						_ => Faults {
							uploads_stall_at: at,
							..Default::default()
						},
					});
				}
				let job = world.job(way, &[&format!("{source}/box")], &destination, is_move);
				let (id, ended) = world.start(job).await?;
				if paused {
					world.until_stalled().await?;
					world.pause(id).await?;
					let there = world.files(to, &destination);
					let names: Vec<_> = there.iter().map(|(name, _)| &name[..]).collect();
					assert_eq!(names, ["box/1.txt", "box/2.bin", "box/3.txt"], "{way:?}");
					assert!(there[1].1 == b"old", "{way:?}: not the old file");
					world.no_upload_is_open().await?;
					world.library.jobs().resume_job(id).await?;
				}
				let ended = ended.await?;
				results.push((
					counts(&ended),
					world.files(to, &destination),
					world.files(from, &source),
				));
			}
			assert_eq!(results[0].0, (3, 0, 0, long(b'n').len() as u64 + 8));
			assert_eq!(results[0].0, results[1].0, "{way:?}, move: {is_move}");
			assert!(
				results[0] == results[1],
				"{way:?}, move: {is_move}: other files"
			);
		}
	}
	Ok(())
}

#[tokio::test]
async fn a_cancel_within_a_file_leaves_the_old_file_and_nothing_else() -> Result<()> {
	let world = world().await?;
	for (number, way) in [Way::Upload, Way::Download, Way::Between]
		.into_iter()
		.enumerate()
	{
		let (from, to) = way.places();
		let (source, destination) = (format!("from{number}"), format!("to{number}"));
		world.put(from, &format!("{source}/a.bin"), &long(b'n'));
		world.put(to, &format!("{destination}/a.bin"), b"old");
		let at = Some(TRANSFER_CHUNK_SIZE);
		world.faults(match way {
			Way::Download => Faults {
				downloads_stall_at: at,
				..Default::default()
			},
			_ => Faults {
				uploads_stall_at: at,
				..Default::default()
			},
		});
		let job = world.job(way, &[&format!("{source}/a.bin")], &destination, true);
		let (id, ended) = world.start(job).await?;
		world.until_stalled().await?;
		world.cancel(id, ended).await?;
		world.faults(Faults::default());
		world.fake.state.lock().unwrap().stalled = 0;
		assert_eq!(
			world.files(to, &destination),
			[("a.bin".to_string(), b"old".to_vec())],
			"{way:?}"
		);
		assert!(world.files(from, &source) == [("a.bin".to_string(), long(b'n'))]);
		world.no_upload_is_open().await?;
	}
	Ok(())
}

/// A pause and a cancel were only seen between two selected items, so a folder went on to its
/// last file.
#[tokio::test]
async fn a_folder_stops_between_two_files() -> Result<()> {
	const FILES: usize = 30;

	let world = world().await?;
	for number in 0..FILES {
		let name = format!("from/box/{number:02}.txt");
		world.put(Here, &name, name.as_bytes());
	}
	let whole = world.files(Here, "from");
	for (number, (is_move, pauses)) in [(false, true), (true, true), (false, false)]
		.into_iter()
		.enumerate()
	{
		let case = format!("move: {is_move}, pauses: {pauses}");
		let destination = format!("to{number}");
		world.put(Ana, &format!("{destination}/box/29.txt"), b"old");
		world.faults(Faults {
			upload_takes: Duration::from_millis(50),
			..Default::default()
		});
		let job = world.job(Way::Upload, &["from/box"], &destination, is_move);
		let (id, ended) = world.start(job).await?;
		let arrived = || world.files(Ana, &destination).len() - 1;
		world.until("the first files", || arrived() >= 3).await?;
		if pauses {
			world.pause(id).await?;
			assert!(arrived() < FILES / 2, "{case}: {} arrived", arrived());
			world.library.jobs().resume_job(id).await?;
			let bytes = whole.iter().map(|(_, it)| it.len() as u64).sum();
			assert_eq!(counts(&ended.await?), (FILES, 0, 0, bytes), "{case}");
			assert_eq!(world.files(Ana, &destination), whole, "{case}");
			assert_eq!(world.files(Here, "from").is_empty(), is_move, "{case}");
			for (name, content) in &whole {
				world.put(Here, &format!("from/{name}"), content);
			}
		} else {
			world.cancel(id, ended).await?;
			world.faults(Faults::default());
			assert!(arrived() < FILES / 2, "{case}: {} arrived", arrived());
			let there = world.files(Ana, &destination);
			assert_eq!(there.last().unwrap().1, b"old", "{case}");
			assert_eq!(world.files(Here, "from"), whole, "{case}");
		}
	}
	Ok(())
}

/// The items that a paused move finished are gone from their places. They are no failures.
#[tokio::test]
async fn a_resumed_move_of_several_items_counts_each_once() -> Result<()> {
	let world = world().await?;
	let sources = ["from/a.txt", "from/b.bin", "from/c.txt"];
	world.put(Here, sources[0], b"a");
	world.put(Here, sources[1], &long(b'b'));
	world.put(Here, sources[2], b"c");
	world.put(Ana, "to0/other.txt", b"other");
	world.faults(Faults {
		uploads_stall_at: Some(TRANSFER_CHUNK_SIZE),
		..Default::default()
	});
	let job = world.job(Way::Upload, &sources, "to0", true);
	let (id, ended) = world.start(job).await?;
	world.until_stalled().await?;
	world.pause(id).await?;
	world.library.jobs().resume_job(id).await?;
	let bytes = long(b'b').len() as u64 + 2;
	assert_eq!(counts(&ended.await?), (3, 0, 0, bytes));
	assert!(world.files(Here, "from").is_empty());
	assert_eq!(world.files(Ana, "to0").len(), 4);
	Ok(())
}

/// A selected item is on a volume that is not connected, or was moved before its volume went
/// away. A job that is paused and goes on counts it once, and names it once.
#[tokio::test]
async fn a_volume_that_is_not_connected_counts_once() -> Result<()> {
	let world = world().await?;
	for (number, was_connected) in [false, true].into_iter().enumerate() {
		let (source, destination) = (format!("from{number}"), format!("to{number}"));
		world.put(Here, &format!("{source}/big.bin"), &long(b'n'));
		world.put(Bruno, &format!("{source}/a.txt"), b"a");
		world.faults(Faults {
			uploads_stall_at: Some(TRANSFER_CHUNK_SIZE),
			..Default::default()
		});
		let mut job = world.job(Way::Upload, &[], &destination, true);
		let away = match was_connected {
			true => world.path(Bruno, &format!("{source}/a.txt")),
			false => WingPath::Cloud {
				service: CloudServiceType::GoogleDrive,
				identifier: "nobody@example.com".into(),
				path: format!("{source}/a.txt"),
			},
		};
		let big = world.path(Here, &format!("{source}/big.bin"));
		job.sources = WingPathBatch::new(vec![away, big]);
		let (id, ended) = world.start(job).await?;
		for _ in 0..2 {
			// Paused twice in the same file
			world.until_stalled().await?;
			world.pause(id).await?;
			if was_connected {
				world.disconnect(Bruno).await;
			}
			world.faults(Faults {
				uploads_stall_at: Some(TRANSFER_CHUNK_SIZE),
				..Default::default()
			});
			world.library.jobs().resume_job(id).await?;
		}
		world.until_stalled().await?;
		world.pause(id).await?;
		world.library.jobs().resume_job(id).await?;

		let ended = ended.await?;
		let (moved, failed, ..) = counts(&ended);
		let expected = if was_connected { (2, 0) } else { (1, 1) };
		assert_eq!((moved, failed), expected, "{was_connected}: {ended:?}");
		let Ok(JobOutput::FileMove { errors, .. }) = &ended else {
			unreachable!("a move");
		};
		assert_eq!(errors.len(), failed, "{errors:?}");
		assert_eq!(world.files(Ana, &destination).len(), moved);
	}
	Ok(())
}

/// The disk of the source is unplugged while a job is paused in the middle of an upload. The old
/// file is still at the place of the new one, and does not show that the new one arrived.
#[tokio::test]
async fn a_source_that_goes_during_a_pause_is_a_failure() -> Result<()> {
	let world = world().await?;
	let box_of_two = ["box/1.bin", "box/2.txt"];
	let mut number = 0;
	for is_move in [true, false] {
		for (selected, new, gone, old) in [
			("a.bin", vec!["a.bin"], "a.bin", vec!["a.bin"]),
			("box", box_of_two.to_vec(), "box", box_of_two.to_vec()),
			("box", box_of_two.to_vec(), "box", vec!["box"]),
			("box", box_of_two.to_vec(), "box/1.bin", box_of_two.to_vec()),
		] {
			number += 1;
			let case = format!("{selected} over {old:?} without {gone}, move: {is_move}");
			let (source, destination) = (format!("from{number}"), format!("to{number}"));
			for name in &new {
				let content = match name.ends_with(".bin") {
					true => long(b'n'),
					false => b"new".to_vec(),
				};
				world.put(Here, &format!("{source}/{name}"), &content);
			}
			for name in &old {
				world.put(Ana, &format!("{destination}/{name}"), b"old");
			}
			let before = world.files(Ana, &destination);
			world.faults(Faults {
				uploads_stall_at: Some(TRANSFER_CHUNK_SIZE),
				..Default::default()
			});
			let selected = format!("{source}/{selected}");
			let job = world.job(Way::Upload, &[&selected], &destination, is_move);
			let (id, ended) = world.start(job).await?;
			world.until_stalled().await?;
			world.pause(id).await?;
			let WingPath::Physical { path, .. } = world.path(Here, &format!("{source}/{gone}"))
			else {
				unreachable!("a local path");
			};
			std::fs::rename(&path, world.dir.path().join(format!("unplugged{number}")))?;
			world.library.jobs().resume_job(id).await?;

			let ended = ended.await?;
			let there = world.files(Ana, &destination);
			if gone == "box/1.bin" {
				// The other file is there to be copied.
				assert_eq!(counts(&ended), (1, 1, 0, 3), "{case}");
				let contents: Vec<_> = there.iter().map(|(_, it)| &it[..]).collect();
				assert_eq!(contents, [&b"old"[..], b"new"], "{case}");
			} else {
				let error = ended.expect_err(&case);
				assert!(error.contains("does not exist"), "{case}: {error}");
				assert!(there == before, "{case}: {there:?}");
			}
			world.no_upload_is_open().await?;
		}
	}
	Ok(())
}

/// The numbers that tell files of one name apart followed the files that were left, so the
/// last ones of a move were reported as missing.
#[tokio::test]
async fn every_file_of_one_name_is_moved() -> Result<()> {
	let world = world().await?;
	let contents = ["first", "second", "third", "fourth"];
	let names = ["a (2).txt", "a (3).txt", "a (4).txt", "a.txt"];
	let expected: Vec<_> = ["second", "third", "fourth", "first"]
		.iter()
		.zip(names)
		.map(|(content, name)| (name.to_string(), content.as_bytes().to_vec()))
		.collect();
	for (number, by_folder) in [true, false].into_iter().enumerate() {
		let source = format!("from{number}");
		for content in contents {
			world.put(Ana, &format!("{source}/box/a.txt"), content.as_bytes());
		}
		let destination = format!("to{number}");
		world.put(Here, &format!("{destination}/box/other.txt"), b"other");
		let ended = if by_folder {
			let job = world.job(
				Way::Download,
				&[&format!("{source}/box")],
				&destination,
				true,
			);
			world.run(job).await
		} else {
			// The way a person selects them: from the first one on.
			let selected = ["a.txt", "a (2).txt", "a (3).txt", "a (4).txt"];
			let selected: Vec<_> = selected
				.iter()
				.map(|name| format!("{source}/box/{name}"))
				.collect();
			let selected: Vec<&str> = selected.iter().map(String::as_str).collect();
			let to = format!("{destination}/box");
			world
				.run(world.job(Way::Download, &selected, &to, true))
				.await
		};
		let (moved, failed, ..) = counts(&ended);
		assert_eq!((moved, failed), (4, 0), "by folder: {by_folder}, {ended:?}");
		let mut there = world.files(Here, &format!("{destination}/box"));
		there.retain(|(name, _)| name != "other.txt");
		assert_eq!(there, expected, "by folder: {by_folder}");
		assert!(world.files(Ana, &source).is_empty());
	}
	Ok(())
}

/// Drive moves an item in one step. Its bytes count as done then, or the job would show 0 % until
/// it ends.
#[tokio::test]
async fn a_move_inside_a_drive_shows_how_far_it_is() -> Result<()> {
	let world = world().await?;
	for (path, size) in [("box/1.bin", 3000), ("box/2.bin", 4000), ("z.bin", 1000)] {
		world.put(Ana, &format!("from0/{path}"), &vec![b'x'; size]);
	}
	// This folder is there, so the two files move one by one.
	world.put(Ana, "to0/box/other.txt", b"other");
	let job = world.job(Way::Inside, &["from0/box", "from0/z.bin"], "to0", true);
	let handle = world.library.jobs().dispatch(job).await?;
	let mut reports = handle.subscribe_progress();
	tokio::time::timeout(LIMIT, handle.wait()).await??;
	let mut seen = Vec::new();
	while let Ok(report) = reports.try_recv() {
		if let Progress::Generic(report) = report {
			let done = report.completion;
			seen.push((done.bytes_completed, done.total_bytes));
		}
	}
	assert_eq!(seen.last(), Some(&(Some(8000), Some(8000))), "{seen:?}");
	assert!(seen.is_sorted(), "{seen:?}");
	Ok(())
}

/// A folder that is in the Drives of two accounts has a path in each of them. The file is one, so
/// a move that deletes its source would lose it.
#[tokio::test]
async fn an_item_that_two_accounts_share_stays_where_it_is() -> Result<()> {
	let world = world().await?;
	// The fake gives both accounts the same files.
	for (number, (selected, into)) in [
		("a.txt", ""),
		("box", ""),
		("box", "/box"),
		("box", "/box/deep"),
	]
	.into_iter()
	.enumerate()
	{
		let folder = format!("from{number}");
		for path in ["a.txt", "box/b.txt", "box/deep/c.txt"] {
			world.put(Ana, &format!("{folder}/{path}"), path.as_bytes());
		}
		let before = world.files(Ana, &folder);
		for is_move in [true, false] {
			let job = world.job(
				Way::Between,
				&[&format!("{folder}/{selected}")],
				&format!("{folder}{into}"),
				is_move,
			);
			let ended = world.run(job).await;
			let case = format!("{selected} to {folder}{into}, move: {is_move}: {ended:?}");
			assert_eq!(world.files(Ana, &folder), before, "{case}");
			assert!(ended.is_err(), "{case}");
		}
	}
	Ok(())
}

/// A selection can hold items of this device and of a cloud volume. Those of this device take the
/// same way then, and one of them can be where it is to go.
#[tokio::test]
async fn an_item_of_this_device_that_is_its_own_destination_stays() -> Result<()> {
	let world = world().await?;
	let mut number = 0;
	for is_move in [true, false] {
		for (selected, into) in [("x/a.txt", "x"), ("x/box/box", "x"), ("x/link/a.txt", "x")] {
			if selected.contains("link") && !cfg!(unix) {
				continue;
			}
			number += 1;
			let folder = format!("from{number}");
			for path in ["x/a.txt", "x/box/box/box/last.txt", "x/box/box/one.txt"] {
				world.put(Here, &format!("{folder}/{path}"), path.as_bytes());
			}
			world.put(Ana, &format!("{folder}/cloud.txt"), b"cloud");
			#[cfg(unix)]
			{
				let WingPath::Physical { path, .. } = world.path(Here, &format!("{folder}/x"))
				else {
					unreachable!("a local path");
				};
				std::os::unix::fs::symlink(&path, path.join("link"))?;
			}
			let mut job = world.job(Way::Download, &[], &format!("{folder}/{into}"), is_move);
			job.sources = WingPathBatch::new(vec![
				world.path(Here, &format!("{folder}/{selected}")),
				world.path(Ana, &format!("{folder}/cloud.txt")),
			]);
			let ended = world.run(job).await;
			#[cfg(unix)]
			{
				let WingPath::Physical { path, .. } = world.path(Here, &format!("{folder}/x/link"))
				else {
					unreachable!("a local path");
				};
				std::fs::remove_file(path)?;
			}
			let there = world.files(Here, &format!("{folder}/x"));
			let case = format!("{selected}, move: {is_move}: {ended:?}, {there:?}");
			for path in [
				"x/a.txt",
				"x/box/box/box/last.txt",
				"x/box/box/one.txt",
				"cloud",
			] {
				let is_there = there.iter().any(|(_, content)| content == path.as_bytes());
				assert!(is_there, "{path} is lost: {case}");
			}
			assert_eq!(counts(&ended).1, 1, "{case}");
		}
	}
	Ok(())
}

/// Drive and Linux allow a `\` in a name. Windows does not, and shows a "_" there.
#[cfg(unix)]
#[tokio::test]
async fn a_backslash_in_a_name_is_no_folder() -> Result<()> {
	let world = world().await?;
	for (number, way) in WAYS.into_iter().enumerate() {
		let (from, to) = way.places();
		for is_move in [false, true] {
			let number = 2 * number + usize::from(is_move);
			let (source, destination) = (format!("from{number}"), format!("to{number}"));
			for path in [r"a\b.txt", r"c\d/e\f.txt"] {
				world.put(from, &format!("{source}/{path}"), path.as_bytes());
			}
			world.put(to, &format!(r"{destination}/a\b.txt"), b"old");
			let selected = [format!(r"{source}/a\b.txt"), format!(r"{source}/c\d")];
			let selected = selected.each_ref().map(String::as_str);
			let ended = world
				.run(world.job(way, &selected, &destination, is_move))
				.await;
			let case = format!("{way:?}, move: {is_move}: {ended:?}");
			let expected = [r"a\b.txt", r"c\d/e\f.txt"]
				.map(|path| (path.to_string(), path.as_bytes().to_vec()));
			assert_eq!(world.files(to, &destination), expected, "{case}");
			assert_eq!(world.files(from, &source).is_empty(), is_move, "{case}");
		}
	}
	Ok(())
}

/// A service moves a folder in one step. The second folder of that name comes into it, and
/// took what the first one had brought for old files.
#[tokio::test]
async fn two_folders_of_one_name_keep_all_their_files() -> Result<()> {
	let world = world().await?;
	for (number, way, is_move) in [
		(0, Way::Inside, true),
		(1, Way::Inside, false),
		(2, Way::Upload, true),
	] {
		let (from, to) = way.places();
		let (source, destination) = (format!("from{number}"), format!("to{number}"));
		for side in ["one", "two"] {
			for name in ["a.txt", "deep/a.txt"] {
				let content = format!("{name} of {side}");
				let path = format!("{source}/{side}/Docs/{name}");
				world.put(from, &path, content.as_bytes());
			}
		}
		let sources = [format!("{source}/one/Docs"), format!("{source}/two/Docs")];
		let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
		let ended = world
			.run(world.job(way, &sources, &destination, is_move))
			.await;
		let mut contents: Vec<_> = world
			.files(to, &destination)
			.into_iter()
			.map(|(_, content)| String::from_utf8(content).unwrap())
			.collect();
		contents.sort();
		assert_eq!(
			contents,
			[
				"a.txt of one",
				"a.txt of two",
				"deep/a.txt of one",
				"deep/a.txt of two"
			],
			"{way:?}, move: {is_move}: {ended:?}"
		);
	}
	Ok(())
}

/// While a folder takes the place of a file, the file is next to it under a name that tells
/// what it is.
#[tokio::test]
async fn a_stopped_job_shows_or_gives_back_the_item_that_it_replaces() -> Result<()> {
	let world = world().await?;
	for (number, way) in [Way::Upload, Way::Download].into_iter().enumerate() {
		for pauses in [true, false] {
			let number = 2 * number + usize::from(pauses);
			let (from, to) = way.places();
			let (source, destination) = (format!("from{number}"), format!("to{number}"));
			for (name, content) in [("1.txt", b"one".to_vec()), ("2.bin", long(b'n'))] {
				world.put(from, &format!("{source}/photos/{name}"), &content);
			}
			world.put(to, &format!("{destination}/photos"), b"old");
			let at = Some(TRANSFER_CHUNK_SIZE);
			world.faults(Faults {
				uploads_stall_at: at,
				downloads_stall_at: at,
				..Default::default()
			});
			let job = world.job(way, &[&format!("{source}/photos")], &destination, false);
			let (id, ended) = world.start(job).await?;
			world.until_stalled().await?;
			let names = || {
				let files = world.files(to, &destination).into_iter();
				files.map(|(name, _)| name).collect::<Vec<_>>()
			};
			if pauses {
				world.pause(id).await?;
				assert_eq!(names(), ["photos (old)", "photos/1.txt"], "{way:?}");
				world.library.jobs().resume_job(id).await?;
				assert_eq!(counts(&ended.await?).0, 2, "{way:?}");
				assert_eq!(names(), ["photos/1.txt", "photos/2.bin"], "{way:?}");
			} else {
				world.cancel(id, ended).await?;
				world.faults(Faults::default());
				world.fake.state.lock().unwrap().stalled = 0;
				let there = world.files(to, &destination);
				assert_eq!(there, [("photos".to_string(), b"old".to_vec())], "{way:?}");
			}
			world.no_upload_is_open().await?;
		}
	}
	Ok(())
}
