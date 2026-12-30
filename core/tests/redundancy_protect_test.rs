//! A verified second copy on another disk (RED-001), against a real `wing-daemon`.
//!
//! Each case mounts ext4 images on loop devices and talks to the daemon like a client. A loop
//! device hides the disk under it, so the physical disks are written into the library, as
//! detection would, and a trigger keeps them there. Everything else is real: the disks fill up,
//! leave and return, and the daemon is killed with SIGKILL. `WINGDRIVE_JOB_HOLDS` stops the job
//! at a step, so that nothing here depends on timing.
//!
//! Mounting needs root, directly or through `sudo -n`. Without either, the cases say so and
//! return, except in CI, where they fail.
//!
//! ```bash
//! cargo test -p wing-core --test redundancy_protect_test -- --test-threads=1
//! ```

#![cfg(target_os = "linux")]

mod helpers;

use std::{
	collections::BTreeMap,
	path::{Path, PathBuf},
	process::{Child, Command, Stdio},
	time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use helpers::{
	media_tools::{eventually, files_below},
	TestConfigBuilder,
};
use sea_orm::ConnectionTrait;
use serde_json::{json, Value};
use tempfile::TempDir;
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::daemon::{
		client::DaemonClient,
		types::{DaemonRequest, DaemonResponse},
	},
};

const LIMIT: Duration = Duration::from_secs(60);
const MIB: u64 = 1 << 20;

fn root_command(args: &[&str]) -> Result<()> {
	// SAFETY: geteuid has no preconditions.
	let mut command = if unsafe { libc::geteuid() } == 0 {
		Command::new(args[0])
	} else {
		let mut sudo = Command::new("sudo");
		sudo.arg("-n").arg(args[0]);
		sudo
	};
	let output = command.args(&args[1..]).output()?;
	ensure!(
		output.status.success(),
		"{args:?}: {}",
		String::from_utf8_lossy(&output.stderr)
	);
	Ok(())
}

/// Whether this machine can mount the disk images. CI has to.
fn can_mount() -> bool {
	if root_command(&["true"]).is_ok() {
		return true;
	}
	assert!(
		std::env::var_os("CI").is_none(),
		"CI must be able to mount loop devices"
	);
	eprintln!("SKIPPED: mounting a disk image needs root or passwordless sudo");
	false
}

fn arg(path: &Path) -> &str {
	path.to_str().expect("a UTF-8 path")
}

/// An ext4 image with a place to mount it. The file is sparse, so its size costs nothing.
struct Disk {
	image: PathBuf,
	point: PathBuf,
}

impl Disk {
	fn new(root: &Path, name: &str) -> Result<Self> {
		let disk = Self {
			image: root.join(format!("{name}.img")),
			point: root.join(name),
		};
		std::fs::create_dir(&disk.point)?;
		std::fs::File::create(&disk.image)?.set_len(700 * MIB)?;
		// SAFETY: neither call has preconditions.
		let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
		let made = Command::new("mkfs.ext4")
			.args(["-q", "-F", "-m", "0", "-E"])
			.arg(format!("root_owner={uid}:{gid}"))
			.arg(&disk.image)
			.output()?;
		ensure!(made.status.success(), "mkfs.ext4 failed");
		disk.mount()?;
		Ok(disk)
	}

	fn mount(&self) -> Result<()> {
		self.mount_at(&self.point)
	}

	fn mount_at(&self, point: &Path) -> Result<()> {
		root_command(&["mount", "-o", "loop", arg(&self.image), arg(point)])
	}

	/// The path loses the disk at once, whoever still uses it, like a disk that is pulled.
	fn pull(&self) -> Result<()> {
		root_command(&["umount", "-l", arg(&self.point)])
	}

	/// Files on the disk, or below the empty mount point.
	fn files(&self) -> Vec<PathBuf> {
		files_below(&[&self.point])
	}

	/// Copies of a content on the disk, finished or not.
	fn copies_of(&self, content: &[u8]) -> Vec<PathBuf> {
		let mut found: Vec<PathBuf> = self
			.files()
			.into_iter()
			.filter(|path| std::fs::read(path).is_ok_and(|bytes| bytes == content))
			.collect();
		found.sort();
		found
	}

	fn unfinished(&self) -> Vec<PathBuf> {
		let is_partial = |path: &PathBuf| {
			let name = path.file_name().unwrap().to_string_lossy();
			name.starts_with(".wing-protect-")
		};
		self.files().into_iter().filter(is_partial).collect()
	}
}

impl Drop for Disk {
	fn drop(&mut self) {
		while self.pull().is_ok() {}
	}
}

/// A daemon with the disks that a case needs. Its parts are dropped in this order: the process
/// lets go of the disks before they are unmounted, and the folder goes last.
struct Lab {
	daemon: Option<Child>,
	client: DaemonClient,
	library: Uuid,
	database: PathBuf,
	disks: BTreeMap<&'static str, Disk>,
	dir: TempDir,
}

impl Drop for Lab {
	fn drop(&mut self) {
		self.kill();
	}
}

impl Lab {
	/// Starts a daemon with two disks: `a` with the location Photos and `b` with Backup.
	///
	/// `files` go to Photos before it is indexed.
	async fn new(files: &[(&str, &[u8])]) -> Result<Self> {
		Self::with_disks(
			files,
			&[("a", Some("v2:sdisk-a")), ("b", Some("v2:sdisk-b"))],
		)
		.await
	}

	/// The location on disk `a` is Photos. Every other disk is a location with its name, `b` is
	/// Backup.
	async fn with_disks(
		files: &[(&str, &[u8])],
		disks: &[(&'static str, Option<&str>)],
	) -> Result<Self> {
		let dir = tempfile::tempdir()?;
		let root = dir.path().canonicalize()?;
		for folder in ["home", "tmp", "data", "holds"] {
			std::fs::create_dir(root.join(folder))?;
		}
		let mut config = TestConfigBuilder::new(root.join("data")).build()?;
		// As in daily use: the watcher indexes files on its own while the job works.
		config.services.fs_watcher_enabled = true;
		config.services.volume_monitoring_enabled = true;
		config.save()?;

		let mut mounted = BTreeMap::new();
		for (name, _) in disks {
			mounted.insert(*name, Disk::new(&root, name)?);
		}
		let mut lab = Self {
			daemon: None,
			client: DaemonClient::new(String::new()),
			library: Uuid::nil(),
			database: PathBuf::new(),
			disks: mounted,
			dir,
		};
		for (name, content) in files {
			lab.write("a", &format!("photos/{name}"), content)?;
		}
		std::fs::create_dir_all(lab.path("a", "photos"))?;
		lab.start().await?;
		let libraries = lab
			.rpc("query:libraries.list", json!({ "include_stats": false }))
			.await?;
		lab.library = libraries[0]["id"].as_str().context("a library")?.parse()?;
		lab.database =
			Path::new(libraries[0]["path"].as_str().context("a path")?).join("library.db");
		for (name, _) in disks {
			let (label, path) = match *name {
				"a" => ("Photos", lab.path("a", "photos")),
				"b" => ("Backup", lab.path("b", "")),
				other => (other, lab.path(other, "")),
			};
			lab.rpc(
				"action:locations.add.input",
				json!({ "path": WingPath::local(path), "name": label, "mode": "Content", "job_policies": null }),
			)
			.await?;
		}
		lab.name_disks(disks).await?;
		let expected = files.iter().filter(|(_, content)| !content.is_empty());
		lab.wait_for("AtRisk", expected.count()).await;
		Ok(lab)
	}

	/// Writes the physical disks into the library. The daemon finds none behind a loop device and
	/// would clear them at the next check.
	async fn name_disks(&self, disks: &[(&str, Option<&str>)]) -> Result<()> {
		let url = format!("sqlite://{}?mode=rw", self.database.display());
		let db = sea_orm::Database::connect(url).await?;
		for (name, disk) in disks {
			let disk = disk.map_or("NULL".to_string(), |disk| format!("'{disk}'"));
			let point = &self.disks[name].point;
			db.execute_unprepared(&format!(
				"UPDATE volumes SET physical_disk = {disk} WHERE mount_point = '{}'",
				point.display()
			))
			.await?;
		}
		db.execute_unprepared(
			"CREATE TRIGGER IF NOT EXISTS keep_disk AFTER UPDATE OF physical_disk ON volumes \
			 WHEN OLD.physical_disk LIKE 'v2:%' AND NEW.physical_disk IS NULL \
			 BEGIN UPDATE volumes SET physical_disk = OLD.physical_disk WHERE id = NEW.id; END",
		)
		.await?;
		db.close().await?;
		Ok(())
	}

	fn root(&self) -> PathBuf {
		self.dir.path().canonicalize().unwrap()
	}

	fn path(&self, disk: &str, below: &str) -> PathBuf {
		let mut path = self.disks[disk].point.clone();
		path.extend(below.split('/').filter(|part| !part.is_empty()));
		path
	}

	fn write(&self, disk: &str, below: &str, content: &[u8]) -> Result<PathBuf> {
		let path = self.path(disk, below);
		std::fs::create_dir_all(path.parent().unwrap())?;
		std::fs::write(&path, content)?;
		Ok(path)
	}

	async fn start(&mut self) -> Result<()> {
		let root = self.root();
		let port = std::net::TcpListener::bind("127.0.0.1:0")?
			.local_addr()?
			.port();
		let home = root.join("home");
		let mut child = Command::new(env!("CARGO_BIN_EXE_wing-daemon"))
			.arg("--data-dir")
			.arg(root.join("data"))
			.env("WING_DAEMON_PORT", port.to_string())
			.env("WINGDRIVE_JOB_HOLDS", root.join("holds"))
			.env("HOME", &home)
			.env("XDG_CONFIG_HOME", home.join("config"))
			.env("XDG_DATA_HOME", home.join("share"))
			.env("XDG_CACHE_HOME", home.join("cache"))
			.env("TMPDIR", root.join("tmp"))
			.stdin(Stdio::null())
			.stdout(std::fs::File::create(root.join("daemon.log"))?)
			.stderr(Stdio::null())
			.spawn()?;
		self.client = DaemonClient::new(format!("127.0.0.1:{port}"));
		eventually("the daemon answers", async || {
			if let Some(status) = child.try_wait().unwrap() {
				panic!("the daemon stopped: {status}");
			}
			matches!(
				self.client.send(&DaemonRequest::Ping).await,
				Ok(DaemonResponse::Pong)
			)
		})
		.await;
		self.daemon = Some(child);
		Ok(())
	}

	/// SIGKILL, so nothing in the process can clean up.
	fn kill(&mut self) {
		if let Some(mut daemon) = self.daemon.take() {
			daemon.kill().unwrap();
			daemon.wait().unwrap();
		}
	}

	async fn rpc(&self, method: &str, payload: Value) -> Result<Value> {
		let library_id = (!self.library.is_nil()).then_some(self.library);
		let method = method.to_string();
		let request = if method.starts_with("query:") {
			DaemonRequest::Query {
				method,
				library_id,
				payload,
			}
		} else {
			DaemonRequest::Action {
				method,
				library_id,
				payload,
			}
		};
		let reply = tokio::time::timeout(LIMIT, self.client.send(&request))
			.await?
			.map_err(|error| anyhow::anyhow!("{error}"))?;
		match reply {
			DaemonResponse::JsonOk(value) => Ok(value),
			DaemonResponse::Error(error) => bail!("{error}"),
			other => bail!("{request:?} answered {other:?}"),
		}
	}

	/// The files with a status, as the list of the interface gets them.
	async fn list(&self, status: &str) -> Result<Vec<Value>> {
		let page = self
			.rpc(
				"query:search.files",
				json!({
					"query": "", "scope": "Library", "mode": "Fast",
					"filters": { "redundancy": [status] },
					"sort": { "field": "Name", "direction": "Asc" },
					"pagination": { "limit": 100, "offset": 0 },
				}),
			)
			.await?;
		Ok(page["files"].as_array().context("files")?.clone())
	}

	/// Names of the files with a status.
	async fn files(&self, status: &str) -> Result<Vec<String>> {
		let files = self.list(status).await?;
		Ok(files
			.iter()
			.map(|file| {
				let name = file["name"].as_str().unwrap_or_default();
				match file["extension"].as_str().filter(|text| !text.is_empty()) {
					Some(extension) => format!("{name}.{extension}"),
					None => name.to_string(),
				}
			})
			.collect())
	}

	async fn wait_for(&self, status: &str, count: usize) {
		eventually(&format!("{count} files are {status}"), async || {
			self.files(status)
				.await
				.is_ok_and(|files| files.len() == count)
		})
		.await;
	}

	/// Scans a location from the start and waits for the end.
	async fn rescan(&self, location: &str) -> Result<()> {
		let list = self.rpc("query:locations.list", json!({})).await?;
		let locations = list["locations"].as_array().context("locations")?;
		let id = locations
			.iter()
			.find(|item| item["name"] == location)
			.context("the location")?["id"]
			.clone();
		let scan = self
			.rpc(
				"action:locations.rescan.input",
				json!({ "location_id": id, "full_rescan": true }),
			)
			.await?;
		eventually("the scan ended", async || {
			let list = self
				.rpc("query:jobs.list", json!({ "status": null }))
				.await
				.unwrap();
			let jobs = list["jobs"].as_array().unwrap();
			jobs.iter()
				.any(|job| job["id"] == scan["job_id"] && job["status"] == "completed")
		})
		.await;
		Ok(())
	}

	async fn preview(&self, selection: Value, target: &Path) -> Result<Value> {
		self.rpc(
			"query:redundancy.protect_preview",
			json!({ "selection": selection, "target": target }),
		)
		.await
	}

	/// Starts what a preview showed.
	async fn protect(&self, selection: Value, target: &Path, plan: &Value) -> Result<Value> {
		self.rpc(
			"action:redundancy.protect.input",
			json!({ "selection": selection, "target": target, "plan": plan }),
		)
		.await
	}

	/// Previews and starts a run to Backup.
	async fn begin(&self, selection: Value) -> Result<Value> {
		let target = self.path("b", "");
		let preview = self.preview(selection.clone(), &target).await?;
		ensure!(preview["can_start"] == true, "{preview}");
		self.protect(selection, &target, &preview["plan"]).await
	}

	async fn run(&self, started: &Value) -> Result<Value> {
		let runs = self
			.rpc(
				"query:redundancy.protect_runs",
				json!({ "run_id": started["run_id"] }),
			)
			.await?;
		Ok(runs["runs"][0].clone())
	}

	/// Waits until the job of a run ended and returns the run.
	async fn end(&self, started: &Value) -> Result<Value> {
		let mut run = Value::Null;
		eventually("the run ended", async || {
			run = self.run(started).await.unwrap_or_default();
			let status = run["job_status"].as_str().unwrap_or_default();
			!run["finished_at"].is_null() && matches!(status, "completed" | "failed")
		})
		.await;
		Ok(run)
	}

	/// Asks the next job that reaches a step to stop there.
	fn hold(&self, step: &str) -> Result<()> {
		std::fs::write(self.root().join("holds").join(step), [])?;
		Ok(())
	}

	/// Waits until a job stopped at a step and returns the path it works on.
	async fn held(&self, step: &str) -> PathBuf {
		let reached = self.root().join("holds").join(format!("{step}.reached"));
		eventually(&format!("the job is at `{step}`"), async || {
			reached.exists()
		})
		.await;
		std::fs::read_to_string(&reached).unwrap().into()
	}

	fn release(&self, step: &str) -> Result<()> {
		let reached = self.root().join("holds").join(format!("{step}.reached"));
		std::fs::remove_file(reached)?;
		Ok(())
	}

	/// Pauses a run whose job is held at a step, which it leaves with that.
	///
	/// The pause returns when the job stopped, so it needs the release first.
	async fn pause(&self, started: &Value, step: &str) -> Result<()> {
		let pause = self.rpc(
			"action:jobs.pause.input",
			json!({ "job_id": started["job_id"] }),
		);
		let release = async {
			eventually("the job is asked to pause", async || {
				let list = self
					.rpc("query:jobs.list", json!({ "status": null }))
					.await
					.unwrap();
				let jobs = list["jobs"].as_array().unwrap();
				jobs.iter()
					.any(|item| item["id"] == started["job_id"] && item["status"] == "paused")
			})
			.await;
			self.release(step)
		};
		let (paused, released) = tokio::join!(pause, release);
		paused?;
		released?;
		eventually("the job is paused", async || {
			self.run(started).await.unwrap()["job_status"] == "paused"
		})
		.await;
		Ok(())
	}

	/// The only failure of a run, as `(problem, path)`.
	fn failure(run: &Value) -> (&str, &str) {
		assert_eq!(run["failed_count"], 1, "{run}");
		let failure = &run["failures"][0];
		(
			failure["problem"].as_str().unwrap(),
			failure["path"].as_str().unwrap(),
		)
	}

	/// The content is on `b` once, under a real name, and nothing unfinished is left.
	fn assert_one_copy(&self, content: &[u8], when: &str) -> PathBuf {
		let copies = self.disks["b"].copies_of(content);
		assert_eq!(copies.len(), 1, "{when}: {copies:?}");
		assert_eq!(self.disks["b"].unfinished(), [] as [PathBuf; 0], "{when}");
		copies.into_iter().next().unwrap()
	}
}

/// Content that no other file has, larger than what the index samples.
fn content(seed: u8, length: usize) -> Vec<u8> {
	(0..length)
		.map(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()[3] ^ seed)
		.collect()
}

#[tokio::test]
async fn a_preview_and_a_run_protect_what_is_on_one_disk() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let beach = content(1, 300_000);
	let lab = Lab::with_disks(
		&[
			("2019/beach.jpg", &beach),
			("2019/same beach.jpg", &beach),
			("notes.txt", b"only here"),
			("empty.txt", b""),
		],
		&[
			("a", Some("v2:sdisk-a")),
			("b", Some("v2:sdisk-b")),
			// Another partition of the first disk, and a disk that hides its identity.
			("partition", Some("v2:sdisk-a")),
			("unknown", None),
		],
	)
	.await?;
	let risk = json!("AtRisk");
	let backup = lab.path("b", "copies");

	// Which folders can receive copies.
	let targets = lab
		.rpc("query:redundancy.protect_targets", json!({}))
		.await?;
	let problems: BTreeMap<&str, &Value> = targets["targets"]
		.as_array()
		.unwrap()
		.iter()
		.map(|target| (target["name"].as_str().unwrap(), &target["problem"]))
		.collect();
	assert_eq!(
		json!(problems),
		json!({
			"Backup": null, "Photos": "SameDisk", "partition": "SameDisk", "unknown": "DiskUnknown",
		})
	);
	for (folder, problem) in [
		(lab.path("partition", ""), "SameDisk"),
		(lab.path("unknown", ""), "DiskUnknown"),
		(lab.root().join("home"), "NotInLocation"),
	] {
		let preview = lab.preview(risk.clone(), &folder).await?;
		assert_eq!(preview["problem"], problem, "{preview}");
		assert_eq!(preview["can_start"], false, "{preview}");
		let refused = lab
			.protect(risk.clone(), &folder, &preview["plan"])
			.await
			.unwrap_err()
			.to_string();
		assert!(refused.contains("target"), "{refused}");
	}

	// The interface sends the ids of the list that it shows.
	let listed = lab.list("AtRisk").await?;
	let chosen = listed.iter().find(|file| file["name"] == "notes").unwrap();
	let selected = lab
		.preview(json!({ "Files": [chosen["id"]] }), &backup)
		.await?;
	assert_eq!(selected["file_count"], 1, "{selected}");
	assert_eq!(selected["files"][0]["file_id"], chosen["id"]);
	assert_eq!(
		selected["files"][0]["source"],
		json!(lab.path("a", "photos/notes.txt"))
	);

	// One copy for each content, and the preview writes nothing.
	let preview = lab.preview(risk.clone(), &backup).await?;
	assert_eq!(preview["can_start"], true, "{preview}");
	assert_eq!(preview["file_count"], 2);
	assert_eq!(preview["covered_count"], 1);
	assert_eq!(preview["total_bytes"], 300_000 + 9);
	assert_eq!(preview["reserve_bytes"], 256 * MIB);
	assert!(preview["available_bytes"].as_u64().unwrap() > 400 * MIB);
	let planned: Vec<&str> = preview["files"]
		.as_array()
		.unwrap()
		.iter()
		.map(|file| file["destination"].as_str().unwrap())
		.collect();
	let notes = backup.join("Photos").join("notes.txt");
	assert!(planned.contains(&arg(&notes)), "{planned:?}");
	assert!(!backup.exists() && lab.disks["b"].files().is_empty());

	use std::os::unix::fs::PermissionsExt;
	let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
	let private = std::fs::Permissions::from_mode(0o700);
	std::fs::set_permissions(lab.path("a", "photos/2019"), private)?;
	let started = lab.protect(risk, &backup, &preview["plan"]).await?;
	let run = lab.end(&started).await?;
	assert_eq!(run["job_status"], "completed", "{run}");
	assert_eq!(mode(&backup.join("Photos").join("2019")), 0o700);
	assert_eq!(
		mode(&backup.join("Photos")),
		mode(&lab.path("a", "photos")),
		"a private folder stays private"
	);
	assert_eq!(run["protected_count"], 2, "{run}");
	assert_eq!(run["protected_bytes"], 300_000 + 9);
	assert_eq!(run["failures"], json!([]));

	let copy = lab.assert_one_copy(&beach, "after the run");
	assert_eq!(
		copy.parent().unwrap(),
		backup.join("Photos").join("2019"),
		"the folders stay"
	);
	assert_eq!(std::fs::read(&notes)?, b"only here");
	let time = |path: &Path| path.metadata().unwrap().modified().unwrap();
	assert_eq!(time(&notes), time(&lab.path("a", "photos/notes.txt")));

	// Both paths on the first disk left the list with the one copy.
	assert_eq!(lab.files("AtRisk").await?, [] as [String; 0]);
	assert_eq!(
		lab.files("Redundant").await?.len(),
		5,
		"three files and two copies"
	);
	let summary = lab.rpc("query:redundancy.summary", json!({})).await?;
	assert_eq!(summary["library_totals"]["at_risk_file_count"], 0);

	// There is nothing left to do, and asking again says why. The selection is by the id that the
	// list of the interface has.
	let again = lab
		.preview(
			json!({ "Files": [preview["files"][0]["file_id"]] }),
			&backup,
		)
		.await?;
	assert_eq!(again["can_start"], false);
	assert_eq!(
		again["blocked"][0]["problem"], "AlreadyProtected",
		"{again}"
	);
	Ok(())
}

#[tokio::test]
async fn a_copy_that_reads_back_wrong_is_deleted_and_the_retry_makes_one() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let photo = content(2, 200_000);
	let lab = Lab::new(&[("photo.jpg", &photo), ("other.txt", b"goes on")]).await?;
	let disk = &lab.disks["b"];

	lab.hold("written")?;
	let started = lab.begin(json!("AtRisk")).await?;
	let partial = lab.held("written").await;
	// The bytes are complete and on the disk. Not even a full scan may count them yet.
	assert_eq!(disk.unfinished(), std::slice::from_ref(&partial));
	let first = std::fs::read(&partial)?;
	assert!(first == photo || first == b"goes on");
	lab.rescan("Backup").await?;
	assert_eq!(lab.files("AtRisk").await?.len(), 2);

	// One bad byte.
	let mut bad = first.clone();
	bad[5] ^= 1;
	{
		use std::os::unix::fs::FileExt;
		let file = std::fs::OpenOptions::new().write(true).open(&partial)?;
		file.write_all_at(&bad[5..6], 5)?;
		file.sync_all()?;
	}
	lab.release("written")?;
	let run = lab.end(&started).await?;
	assert_eq!(Lab::failure(&run).0, "VerificationFailed", "{run}");
	assert_eq!(run["protected_count"], 1, "the other file is not affected");
	assert_eq!(disk.copies_of(&first), [] as [PathBuf; 0]);
	assert_eq!(
		disk.copies_of(&bad),
		[] as [PathBuf; 0],
		"nothing bad stays"
	);
	assert_eq!(disk.unfinished(), [] as [PathBuf; 0]);
	assert_eq!(lab.files("AtRisk").await?.len(), 1);

	let retry = lab.begin(json!({ "Run": started["run_id"] })).await?;
	assert_eq!(retry["file_count"], 1, "only the file that failed");
	let run = lab.end(&retry).await?;
	assert_eq!(run["protected_count"], 1, "{run}");
	lab.assert_one_copy(&first, "after the retry");
	assert_eq!(lab.files("AtRisk").await?, [] as [String; 0]);
	let old = lab.run(&started).await?;
	assert_eq!(
		old["failed_count"], 0,
		"the retry took the file over: {old}"
	);
	assert_eq!(old["retried_count"], 1);
	Ok(())
}

#[tokio::test]
async fn a_disk_that_leaves_ends_the_run_and_the_retry_makes_one_copy() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let photo = content(3, 200_000);
	let lab = Lab::new(&[("photo.jpg", &photo)]).await?;
	let disk = &lab.disks["b"];
	let mut selection = json!("AtRisk");
	for step in ["planned", "written", "verified", "published"] {
		lab.hold(step)?;
		let started = lab.begin(selection).await?;
		lab.held(step).await;
		disk.pull()?;
		lab.release(step)?;
		let run = lab.end(&started).await?;
		assert_eq!(run["job_status"], "failed", "{step}: {run}");
		assert_eq!(Lab::failure(&run).0, "TargetUnavailable", "{step}: {run}");
		assert_eq!(
			disk.files(),
			[] as [PathBuf; 0],
			"{step}: nothing goes to the disk below the mount point"
		);
		assert_eq!(std::fs::read_dir(&disk.point)?.count(), 0, "{step}");
		assert_eq!(lab.files("AtRisk").await?, ["photo.jpg"], "{step}");

		disk.mount()?;
		selection = json!({ "Run": started["run_id"] });
		// The copy that got its final name counts after the next scan too, but the risk went
		// only after the bytes were compared.
		if step == "published" {
			break;
		}
		assert_eq!(
			disk.copies_of(&photo).len(),
			disk.unfinished().len(),
			"{step}"
		);
	}
	// The recovery scan and the retry both can find the copy. There is one in any case.
	let target = lab.path("b", "");
	eventually("the returned disk can be used", async || {
		let preview = lab.preview(selection.clone(), &target).await.unwrap();
		preview["problem"].is_null()
	})
	.await;
	let preview = lab.preview(selection.clone(), &target).await?;
	if preview["can_start"] == true {
		let retry = lab.protect(selection, &target, &preview["plan"]).await?;
		let run = lab.end(&retry).await?;
		assert_eq!(run["protected_count"], 1, "{run}");
	}
	lab.wait_for("AtRisk", 0).await;
	lab.assert_one_copy(&photo, "after the retry");
	Ok(())
}

#[tokio::test]
async fn another_disk_at_the_same_place_gets_no_copy() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let lab = Lab::new(&[("one.txt", b"first file"), ("two.txt", b"second file")]).await?;
	let stranger = Disk::new(&lab.root(), "stranger")?;
	stranger.pull()?;
	let disk = &lab.disks["b"];

	lab.hold("indexed")?;
	let started = lab.begin(json!("AtRisk")).await?;
	lab.held("indexed").await;
	disk.pull()?;
	stranger.mount_at(&disk.point)?;
	lab.release("indexed")?;

	let run = lab.end(&started).await?;
	assert_eq!(run["job_status"], "failed", "{run}");
	assert_eq!(run["protected_count"], 1, "{run}");
	assert_eq!(Lab::failure(&run).0, "TargetUnavailable", "{run}");
	assert_eq!(
		disk.files(),
		[] as [PathBuf; 0],
		"the other disk is untouched"
	);
	Ok(())
}

#[tokio::test]
async fn a_full_disk_leaves_the_file_at_risk_until_there_is_room() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let video = content(4, 48 * MIB as usize);
	let lab = Lab::new(&[("video.mp4", &video)]).await?;
	let disk = &lab.disks["b"];
	let target = lab.path("b", "");

	// Somebody else fills the disk between the check and the last byte.
	let fill = |free: u64| -> Result<PathBuf> {
		// The watcher skips hidden names, so this one stays out of the lists.
		let filler = lab.root().join("b").join(".filler");
		let available = wing_core::infra::fs::free_space::available_bytes(&target).unwrap();
		let status = Command::new("fallocate")
			.arg("-l")
			.arg((available - free).to_string())
			.arg(&filler)
			.status()?;
		ensure!(status.success(), "fallocate failed");
		Ok(filler)
	};
	lab.hold("planned")?;
	let started = lab.begin(json!("AtRisk")).await?;
	lab.held("planned").await;
	let filler = fill(16 * MIB)?;
	lab.release("planned")?;
	let run = lab.end(&started).await?;
	assert_eq!(Lab::failure(&run).0, "NoSpace", "{run}");
	assert_eq!(disk.unfinished(), [] as [PathBuf; 0]);
	assert_eq!(lab.files("AtRisk").await?, ["video.mp4"]);

	// The preview keeps the reserve free, so it refuses long before the disk is full.
	std::fs::remove_file(&filler)?;
	let filler = fill(280 * MIB)?;
	let selection = json!({ "Run": started["run_id"] });
	let preview = lab.preview(selection.clone(), &target).await?;
	assert_eq!(preview["problem"], "NoSpace", "{preview}");
	assert_eq!(
		preview["file_count"], 1,
		"it still says what would be copied"
	);
	let refused = lab
		.protect(selection.clone(), &target, &preview["plan"])
		.await
		.unwrap_err();
	assert!(refused.to_string().contains("space"), "{refused}");

	std::fs::remove_file(&filler)?;
	let retry = lab.begin(selection).await?;
	assert_eq!(lab.end(&retry).await?["protected_count"], 1);
	lab.assert_one_copy(&video, "after the retry");
	assert_eq!(lab.files("AtRisk").await?, [] as [String; 0]);
	Ok(())
}

#[tokio::test]
async fn a_killed_daemon_finishes_the_run_with_one_copy_after_any_step() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	const STEPS: [&str; 6] = [
		"planned",
		"written",
		"verified",
		"published",
		"indexed",
		"finished",
	];
	let mut lab = Lab::new(&[]).await?;
	for (number, step) in STEPS.into_iter().enumerate() {
		let bytes = content(10 + number as u8, 150_000);
		lab.write("a", &format!("photos/{step}.jpg"), &bytes)?;
		lab.wait_for("AtRisk", 1).await;

		lab.hold(step)?;
		let started = lab.begin(json!("AtRisk")).await?;
		lab.held(step).await;
		lab.kill();
		lab.release(step)?;
		lab.start().await?;

		// Nobody has to ask for it.
		let run = lab.end(&started).await?;
		assert_eq!(run["job_status"], "completed", "{step}: {run}");
		assert_eq!(run["protected_count"], 1, "{step}: {run}");
		assert_eq!(run["failures"], json!([]), "{step}");
		let copy = lab.assert_one_copy(&bytes, step);
		assert_eq!(copy, lab.path("b", &format!("Photos/{step}.jpg")));
		assert_eq!(lab.files("AtRisk").await?, [] as [String; 0], "{step}");
	}
	Ok(())
}

#[tokio::test]
async fn a_paused_run_continues_with_one_copy() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let video = content(5, 64 * MIB as usize);
	let mut lab = Lab::new(&[("video.mp4", &video)]).await?;
	lab.hold("planned")?;
	let started = lab.begin(json!("AtRisk")).await?;
	lab.held("planned").await;
	let job = json!({ "job_id": started["job_id"] });
	lab.pause(&started, "planned").await?;
	eventually("the unfinished copy is gone", async || {
		lab.disks["b"].files().is_empty()
	})
	.await;
	assert_eq!(lab.files("AtRisk").await?, ["video.mp4"]);
	assert_eq!(lab.run(&started).await?["waiting_count"], 1);

	// A pause is a decision of the person. A restart does not undo it.
	lab.kill();
	lab.start().await?;
	assert_eq!(lab.run(&started).await?["job_status"], "paused");
	lab.rpc("action:jobs.resume.input", job).await?;
	let run = lab.end(&started).await?;
	assert_eq!(run["protected_count"], 1, "{run}");
	lab.assert_one_copy(&video, "after the pause");
	Ok(())
}

#[tokio::test]
async fn a_source_that_changes_is_not_counted() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let old = content(6, 200_000);
	let lab = Lab::new(&[("photo.jpg", &old)]).await?;
	let photo = lab.path("a", "photos/photo.jpg");
	let target = lab.path("b", "");

	// Between the preview and the start.
	let preview = lab.preview(json!("AtRisk"), &target).await?;
	let new = content(7, 200_001);
	std::fs::write(&photo, &new)?;
	eventually("the index has the new size", async || {
		let now = lab.preview(json!("AtRisk"), &target).await.unwrap();
		now["total_bytes"] == 200_001
	})
	.await;
	let refused = lab
		.protect(json!("AtRisk"), &target, &preview["plan"])
		.await
		.unwrap_err()
		.to_string();
	assert!(refused.contains("changed since the preview"), "{refused}");
	assert_eq!(lab.disks["b"].files(), [] as [PathBuf; 0]);

	// While it is copied. The program puts the time back, and the size stays.
	lab.hold("verified")?;
	let started = lab.begin(json!("AtRisk")).await?;
	lab.held("verified").await;
	let time = photo.metadata()?.modified()?;
	let newest = content(8, 200_001);
	std::fs::write(&photo, &newest)?;
	std::fs::File::options()
		.write(true)
		.open(&photo)?
		.set_modified(time)?;
	lab.release("verified")?;
	let run = lab.end(&started).await?;
	assert_eq!(Lab::failure(&run).0, "SourceChanged", "{run}");
	assert_eq!(lab.disks["b"].files(), [] as [PathBuf; 0]);
	assert_eq!(lab.files("AtRisk").await?, ["photo.jpg"]);

	// The retry copies what is there now, although the time of the file says nothing changed.
	let retry = lab.begin(json!({ "Run": started["run_id"] })).await?;
	assert_eq!(lab.end(&retry).await?["protected_count"], 1);
	let copy = lab.assert_one_copy(&newest, "after the retry");
	assert_eq!(copy, lab.path("b", "Photos/photo.jpg"));
	assert_eq!(lab.files("AtRisk").await?, [] as [String; 0]);
	Ok(())
}

#[tokio::test]
async fn a_name_that_is_taken_is_never_replaced() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let photo = content(9, 120_000);
	let lab = Lab::new(&[("equal.jpg", &photo)]).await?;

	// An equal file takes the name while the copy is made. It is the copy.
	lab.hold("verified")?;
	let started = lab.begin(json!("AtRisk")).await?;
	lab.held("verified").await;
	let equal = lab.write("b", "Photos/equal.jpg", &photo)?;
	let inode = |path: &Path| std::os::unix::fs::MetadataExt::ino(&path.metadata().unwrap());
	let before = inode(&equal);
	lab.release("verified")?;
	let run = lab.end(&started).await?;
	assert_eq!(run["protected_count"], 1, "{run}");
	assert_eq!(lab.assert_one_copy(&photo, "equal"), equal);
	assert_eq!(inode(&equal), before, "the file that was there stays");

	// Another file has the name, one before the preview and one after it.
	lab.write("b", "Photos/name.txt", b"somebody else")?;
	lab.write("a", "photos/name.txt", b"my notes")?;
	eventually("both files are indexed", async || {
		lab.files("AtRisk").await.unwrap() == ["name.txt", "name.txt"]
	})
	.await;
	let volumes = lab
		.rpc("query:volumes.list", json!({ "filter": "All" }))
		.await?;
	let volume = volumes["volumes"]
		.as_array()
		.unwrap()
		.iter()
		.find(|volume| volume["mount_point"] == json!(lab.path("a", "")))
		.unwrap()["id"]
		.clone();
	let selection = json!({ "Volume": volume });
	let preview = lab.preview(selection.clone(), &lab.path("b", "")).await?;
	assert_eq!(preview["file_count"], 1, "{preview}");
	assert_eq!(preview["files"][0]["is_name_taken"], true, "{preview}");
	lab.hold("verified")?;
	let started = lab.begin(selection).await?;
	lab.held("verified").await;
	lab.write("b", "Photos/name (1).txt", b"a third one")?;
	lab.release("verified")?;
	let run = lab.end(&started).await?;
	assert_eq!(run["protected_count"], 1, "{run}");
	let read = |name: &str| std::fs::read(lab.path("b", &format!("Photos/{name}"))).unwrap();
	assert_eq!(read("name.txt"), b"somebody else");
	assert_eq!(read("name (1).txt"), b"a third one");
	assert_eq!(read("name (2).txt"), b"my notes");
	Ok(())
}

#[tokio::test]
async fn links_and_mounts_cannot_lead_a_copy_to_another_place() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let lab = Lab::new(&[("album/photo.jpg", b"a photo")]).await?;
	let (inside, elsewhere) = (lab.path("b", "Photos"), lab.path("a", "elsewhere"));
	std::fs::create_dir(&elsewhere)?;

	// A link with the name of a folder that the copy needs leads back to the first disk.
	std::os::unix::fs::symlink(&elsewhere, &inside)?;
	let started = lab.begin(json!("AtRisk")).await?;
	let run = lab.end(&started).await?;
	assert_eq!(Lab::failure(&run).0, "FolderTaken", "{run}");
	assert_eq!(std::fs::read_dir(&elsewhere)?.count(), 0);
	let preview = lab.preview(json!("AtRisk"), &inside).await?;
	assert_eq!(preview["problem"], "OtherDisk", "{preview}");
	std::fs::remove_file(&inside)?;

	// The first disk is mounted inside the location of the second one.
	let nested = lab.path("b", "nested");
	std::fs::create_dir(&nested)?;
	let point = lab.path("a", "");
	root_command(&["mount", "--bind", arg(&point), arg(&nested)])?;
	let preview = lab.preview(json!("AtRisk"), &nested).await;
	root_command(&["umount", arg(&nested)])?;
	assert_eq!(preview?["problem"], "OtherDisk");
	assert_eq!(lab.files("AtRisk").await?, ["photo.jpg"]);
	Ok(())
}

/// Two runs with the same two files. The first one is held at a step of its first copy, and the
/// second one has started.
struct TwoRuns {
	lab: Lab,
	contents: [Vec<u8>; 2],
	/// The unfinished copy of the first run.
	partial: PathBuf,
	first: Value,
	second: Value,
}

impl TwoRuns {
	async fn with_first_at(step: &str) -> Result<Self> {
		let contents = [content(20, 200_000), content(22, 150_000)];
		let files: [(&str, &[u8]); 2] = [("a.jpg", &contents[0]), ("b.jpg", &contents[1])];
		let lab = Lab::new(&files).await?;
		lab.hold(step)?;
		let first = lab.begin(json!("AtRisk")).await?;
		let partial = lab.held(step).await;
		lab.hold("cleaning")?;
		let second = lab.begin(json!("AtRisk")).await?;
		lab.held("cleaning").await;
		Ok(Self {
			lab,
			contents,
			partial,
			first,
			second,
		})
	}

	async fn job(&self, step: &str, run: &Value) -> Result<()> {
		let job = json!({ "job_id": run["job_id"] });
		let method = format!("action:jobs.{step}.input");
		self.lab.rpc(&method, job).await?;
		Ok(())
	}

	/// Waits for a run that has to protect both files.
	async fn protects_both(&self, run: &Value) -> Result<()> {
		let run = self.lab.end(run).await?;
		assert_eq!(run["job_status"], "completed", "{run}");
		assert_eq!(run["protected_count"], 2, "{run}");
		assert_eq!(run["retried_count"], 0, "{run}");
		self.one_copy_of_each("after the run").await
	}

	async fn one_copy_of_each(&self, when: &str) -> Result<()> {
		for content in &self.contents {
			self.lab.assert_one_copy(content, when);
		}
		assert_eq!(self.lab.files("AtRisk").await?, [] as [String; 0], "{when}");
		Ok(())
	}
}

/// The defect: the second run took the files over, so the first one ended without them, and nobody
/// had them when the second one was cancelled.
#[tokio::test]
async fn a_second_run_that_is_cancelled_takes_nothing_from_the_first() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let runs = TwoRuns::with_first_at("written").await?;
	// The pause ends only when the job is past the point where it would delete the file, or
	// waits for its turn there.
	runs.lab.pause(&runs.second, "cleaning").await?;
	assert!(
		runs.partial.exists(),
		"the first run still writes this file"
	);
	runs.job("cancel", &runs.second).await?;
	assert!(
		runs.partial.exists(),
		"the first run still writes this file"
	);

	runs.lab.release("written")?;
	runs.protects_both(&runs.first).await?;
	// The cancelled run has nothing left to try again.
	let cancelled = runs.lab.run(&runs.second).await?;
	assert_eq!(cancelled["waiting_count"], 0, "{cancelled}");
	assert_eq!(cancelled["failed_count"], 0, "{cancelled}");
	Ok(())
}

#[tokio::test]
async fn a_second_run_that_is_paused_finds_the_copies_of_the_first() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let runs = TwoRuns::with_first_at("written").await?;
	runs.lab.pause(&runs.second, "cleaning").await?;
	assert!(
		runs.partial.exists(),
		"the first run still writes this file"
	);
	runs.lab.release("written")?;
	runs.protects_both(&runs.first).await?;
	assert_eq!(runs.lab.run(&runs.second).await?["waiting_count"], 2);

	runs.job("resume", &runs.second).await?;
	runs.protects_both(&runs.second).await
}

#[tokio::test]
async fn a_run_that_waits_finds_the_copies_of_one_that_finished_first() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let runs = TwoRuns::with_first_at("planned").await?;
	runs.lab.pause(&runs.first, "planned").await?;
	runs.lab.release("cleaning")?;
	runs.protects_both(&runs.second).await?;
	let waiting = runs.lab.run(&runs.first).await?;
	assert_eq!(waiting["waiting_count"], 2, "{waiting}");
	assert_eq!(waiting["retried_count"], 0, "{waiting}");

	runs.job("resume", &runs.first).await?;
	runs.protects_both(&runs.first).await
}

#[tokio::test]
async fn the_unfinished_copy_of_a_cancelled_run_goes_with_the_next_one() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	let video = content(21, 300_000);
	let mut lab = Lab::new(&[("video.mp4", &video), ("other.txt", b"another file")]).await?;
	let files = lab.list("AtRisk").await?;
	let only = |name: &str| {
		let file = files.iter().find(|file| file["name"] == name).unwrap();
		json!({ "Files": [file["id"]] })
	};
	lab.hold("written")?;
	let started = lab.begin(only("video")).await?;
	lab.held("written").await;
	lab.kill();
	lab.release("written")?;
	// The power went while the person paused the job, so it does not continue by itself.
	let url = format!(
		"sqlite://{}?mode=rw",
		lab.database.with_file_name("jobs.db").display()
	);
	let db = sea_orm::Database::connect(url).await?;
	db.execute_unprepared("UPDATE jobs SET status = 'paused' WHERE name = 'redundancy_protect'")
		.await?;
	db.close().await?;
	lab.start().await?;
	assert_eq!(lab.run(&started).await?["job_status"], "paused");
	let job = json!({ "job_id": started["job_id"] });
	lab.rpc("action:jobs.cancel.input", job).await?;
	assert_eq!(lab.disks["b"].unfinished().len(), 1);

	// The next run has nothing to do with the file of the cancelled one.
	let next = lab.begin(only("other")).await?;
	assert_eq!(lab.end(&next).await?["protected_count"], 1);
	lab.assert_one_copy(b"another file", "after the next run");
	assert_eq!(lab.files("AtRisk").await?, ["video.mp4"]);
	Ok(())
}

#[tokio::test]
async fn a_name_that_the_target_cannot_store_is_the_reason() -> Result<()> {
	if !can_mount() {
		return Ok(());
	}
	// The longest name that ext4 stores. It is taken, and `name (1).jpg` is too long.
	let name = format!("{}.jpg", "a".repeat(251));
	let lab = Lab::new(&[(&name, b"mine"), ("next.txt", b"goes on")]).await?;
	let taken = lab.write("b", &format!("Photos/{name}"), b"somebody else")?;
	let started = lab.begin(json!("AtRisk")).await?;
	let run = lab.end(&started).await?;
	let (problem, path) = Lab::failure(&run);
	assert_eq!(problem, "NameRefused", "{run}");
	assert!(path.ends_with(&name));
	assert_eq!(run["protected_count"], 1, "the other file is not affected");
	assert_eq!(std::fs::read(&taken)?, b"somebody else");
	assert_eq!(lab.disks["b"].unfinished(), [] as [PathBuf; 0]);
	Ok(())
}
