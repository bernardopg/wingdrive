//! Folder copies between two paired devices, and to disks that ignore case.
//!
//! Two cores are paired in this process over the local network. Names that a disk treats as
//! one are copied to real disks of that kind (`helpers/folding_disk.rs`). An older WingDrive on
//! the other side is played by `Gate`, which drops the messages that 3.20.0 does not know.
//!
//! ```bash
//! cargo test -p wing-core --test folder_copy_test -- --test-threads=1
//! ```

#[path = "helpers/folding_disk.rs"]
mod folding_disk;

use std::{
	collections::{BTreeMap, HashMap},
	path::{Path, PathBuf},
	pin::Pin,
	sync::{
		atomic::{AtomicBool, AtomicUsize, Ordering},
		Arc, Mutex,
	},
	task::Poll,
	time::Duration,
};

use anyhow::{anyhow, Context, Result};
use folding_disk::{as_root, folding_disks, folds_case, folds_unicode_forms, FoldingDisk};
use iroh::EndpointId;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;
use wing_core::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::{
		daemon::rpc::RpcServer,
		job::{
			output::JobOutput,
			progress::Progress,
			types::{JobId, JobStatus},
		},
	},
	library::Library,
	ops::files::{
		copy::{
			action::FileConflictResolution,
			cloud::{transfer_tree, Endpoint, TransferJournal, TransferTotals},
			input::CopyMethod,
			job::{CopyOptions, FileCopyJob, MoveMode},
		},
		undo::FileUndoJob,
	},
	service::network::protocol::{
		FileTransferMessage, FileTransferProtocolHandler, ProtocolEvent, ProtocolHandler,
	},
	volume::LocalBackend,
	Core,
};

/// Limit for everything that waits for another task.
const LIMIT: Duration = Duration::from_secs(120);

/// The messages that WingDrive 3.20.0 knows.
const KNOWN_TO_3_20: [&str; 16] = [
	"TransferRequest",
	"TransferResponse",
	"FileChunk",
	"ChunkAck",
	"TransferComplete",
	"TransferError",
	"TransferFinalAck",
	"PullRequest",
	"PullResponse",
	"DigestRequest",
	"DigestResponse",
	"CreateFolders",
	"CreateFoldersResponse",
	"TargetsRequest",
	"TargetsResponse",
	"FolderContents",
];

/// What the other device does with the messages it gets.
#[derive(Clone, Default)]
struct Rules {
	/// Skip what 3.20.0 cannot read, as it does.
	old: bool,
	/// Refuse to send or take the file with this name.
	refused: Option<&'static str>,
	/// Do what `CopyStep::Begin` asks, and never answer it.
	silent: bool,
	/// Send so many bytes of what a pull asks for, and then nothing more.
	stalls_after: Option<usize>,
}

/// What the `steps` of a [`Gate`] say when it sends nothing more.
const STALLED: &str = "Stalled";

/// Stands before the file transfer handler of a device.
struct Gate {
	inner: Arc<dyn ProtocolHandler>,
	rules: Arc<Mutex<Rules>>,
	/// The steps of copies that arrived
	steps: Arc<Mutex<Vec<String>>>,
	/// Streams without an answer. The other side would see the end of one that is dropped.
	unanswered: Arc<Mutex<Vec<Box<dyn AsyncWrite + Send + Unpin>>>>,
}

/// Loses what is written while `muted` is set, and keeps the stream open. Takes only as many
/// bytes as are `left`.
struct Mutable {
	inner: Option<Box<dyn AsyncWrite + Send + Unpin>>,
	muted: Arc<AtomicBool>,
	left: Arc<AtomicUsize>,
	steps: Arc<Mutex<Vec<String>>>,
	unanswered: Arc<Mutex<Vec<Box<dyn AsyncWrite + Send + Unpin>>>>,
}

impl AsyncWrite for Mutable {
	fn poll_write(
		mut self: Pin<&mut Self>,
		cx: &mut std::task::Context<'_>,
		bytes: &[u8],
	) -> Poll<std::io::Result<usize>> {
		if self.muted.load(Ordering::SeqCst) {
			return Poll::Ready(Ok(bytes.len()));
		}
		let left = self.left.load(Ordering::SeqCst);
		if left == 0 {
			// Nobody wakes this up again.
			self.steps.lock().unwrap().push(STALLED.into());
			return Poll::Pending;
		}
		let bytes = &bytes[..bytes.len().min(left)];
		let written = Pin::new(self.inner.as_mut().unwrap()).poll_write(cx, bytes);
		if let Poll::Ready(Ok(count)) = &written {
			self.left.fetch_sub(*count, Ordering::SeqCst);
		}
		written
	}

	fn poll_flush(
		mut self: Pin<&mut Self>,
		cx: &mut std::task::Context<'_>,
	) -> Poll<std::io::Result<()>> {
		Pin::new(self.inner.as_mut().unwrap()).poll_flush(cx)
	}

	fn poll_shutdown(
		mut self: Pin<&mut Self>,
		cx: &mut std::task::Context<'_>,
	) -> Poll<std::io::Result<()>> {
		Pin::new(self.inner.as_mut().unwrap()).poll_shutdown(cx)
	}
}

impl Drop for Mutable {
	fn drop(&mut self) {
		if self.muted.load(Ordering::SeqCst) {
			let mut unanswered = self.unanswered.lock().unwrap();
			unanswered.extend(self.inner.take());
		}
	}
}

impl Gate {
	/// What reaches the handler of the message that arrived.
	fn pass(&self, frame: Vec<u8>, muted: &AtomicBool, left: &AtomicUsize) -> Option<Vec<u8>> {
		let rules = self.rules.lock().unwrap().clone();
		left.store(rules.stalls_after.unwrap_or(usize::MAX), Ordering::SeqCst);
		if let Ok(FileTransferMessage::Copy { step, .. }) = rmp_serde::from_slice(&frame) {
			let step = format!("{step:?}");
			muted.store(rules.silent && step.starts_with("Begin"), Ordering::SeqCst);
			self.steps.lock().unwrap().push(step);
		}
		let name = rmp_serde::from_slice::<HashMap<String, serde::de::IgnoredAny>>(&frame)
			.ok()
			.and_then(|message| message.into_keys().next())
			.unwrap_or_default();
		if rules.old && !KNOWN_TO_3_20.contains(&name.as_str()) {
			return None;
		}
		let Some(refused) = rules.refused else {
			return Some(frame);
		};
		let mut message = rmp_serde::from_slice::<FileTransferMessage>(&frame).ok()?;
		match &mut message {
			FileTransferMessage::TransferRequest {
				destination_path, ..
			} if destination_path.ends_with(refused) => {
				*destination_path = "/nowhere/refused".into();
			}
			FileTransferMessage::PullRequest { source_path, .. }
				if source_path.ends_with(refused) =>
			{
				*source_path = "/nowhere/refused".into();
			}
			_ => return Some(frame),
		}
		Some(rmp_serde::to_vec(&message).unwrap())
	}
}

#[async_trait::async_trait]
impl ProtocolHandler for Gate {
	fn protocol_name(&self) -> &str {
		self.inner.protocol_name()
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self.inner.as_any()
	}

	async fn handle_stream(
		&self,
		send: Box<dyn AsyncWrite + Send + Unpin>,
		mut recv: Box<dyn AsyncRead + Send + Unpin>,
		node: EndpointId,
	) {
		let (mut forward, arrives) = tokio::io::duplex(1 << 20);
		let muted = Arc::new(AtomicBool::new(false));
		let left = Arc::new(AtomicUsize::new(usize::MAX));
		let send = Box::new(Mutable {
			inner: Some(send),
			muted: muted.clone(),
			left: left.clone(),
			steps: self.steps.clone(),
			unanswered: self.unanswered.clone(),
		});
		let pump = async {
			while let Ok(kind) = recv.read_u8().await {
				let Ok(size) = recv.read_u32().await else {
					break;
				};
				let mut frame = vec![0; size as usize];
				if recv.read_exact(&mut frame).await.is_err() {
					break;
				}
				if let Some(frame) = self.pass(frame, &muted, &left) {
					let mut bytes = vec![kind];
					bytes.extend_from_slice(&(frame.len() as u32).to_be_bytes());
					bytes.extend_from_slice(&frame);
					if forward.write_all(&bytes).await.is_err() {
						break;
					}
				}
			}
			drop(forward);
		};
		tokio::join!(
			pump,
			self.inner.handle_stream(send, Box::new(arrives), node)
		);
	}

	async fn handle_request(
		&self,
		from: Uuid,
		data: Vec<u8>,
	) -> wing_core::service::network::Result<Vec<u8>> {
		self.inner.handle_request(from, data).await
	}

	async fn handle_response(
		&self,
		from: Uuid,
		node: EndpointId,
		data: Vec<u8>,
	) -> wing_core::service::network::Result<()> {
		self.inner.handle_response(from, node, data).await
	}

	async fn handle_event(&self, event: ProtocolEvent) -> wing_core::service::network::Result<()> {
		self.inner.handle_event(event).await
	}
}

struct Node {
	core: Arc<Core>,
	_dir: TempDir,
}

async fn node(name: &str) -> Result<Node> {
	let dir = TempDir::new()?;
	let core = Core::new(dir.path().to_path_buf())
		.await
		.map_err(|e| anyhow!(e.to_string()))?;
	core.device.set_name(name.to_string())?;
	Ok(Node {
		core: Arc::new(core),
		_dir: dir,
	})
}

async fn rpc(core: &Arc<Core>, library: Option<Uuid>, method: &str, input: Value) -> Result<Value> {
	RpcServer::execute_json_operation(method, library, input, core)
		.await
		.map_err(anyhow::Error::msg)
}

async fn wait_for_paired(core: &Arc<Core>, device: Uuid) -> Result<()> {
	tokio::time::timeout(LIMIT, async {
		loop {
			let devices = rpc(core, None, "query:network.devices.list", json!({})).await?;
			let known = devices["devices"]
				.as_array()
				.is_some_and(|devices| devices.iter().any(|d| d["id"] == json!(device)));
			if known {
				return Ok(());
			}
			tokio::time::sleep(Duration::from_millis(50)).await;
		}
	})
	.await?
}

/// Two paired devices. The jobs run on `here`; `there` only answers.
struct Devices {
	here: Node,
	there: Node,
	library: Arc<Library>,
	rules: Arc<Mutex<Rules>>,
	steps: Arc<Mutex<Vec<String>>>,
	dir: TempDir,
}

async fn devices() -> Result<Devices> {
	tokio::time::timeout(LIMIT, pair_two_devices())
		.await
		.map_err(|_| anyhow!("the devices did not pair in time"))?
}

async fn pair_two_devices() -> Result<Devices> {
	// "Local" is what the core that started last calls itself, so this one runs the jobs.
	let there = node("There").await?;
	// Before the devices pair: an open connection keeps the registry to itself.
	let rules = Arc::new(Mutex::new(Rules::default()));
	let steps = Arc::new(Mutex::new(Vec::new()));
	{
		let registry = there.core.networking().unwrap().protocol_registry();
		let mut registry = registry.write().await;
		let inner = registry.get_handler("file_transfer").unwrap();
		registry.unregister_handler("file_transfer")?;
		registry.register_handler(Arc::new(Gate {
			inner,
			rules: rules.clone(),
			steps: steps.clone(),
			unanswered: Default::default(),
		}))?;
	}
	there
		.core
		.libraries
		.create_library("There".to_string(), None, there.core.context.clone())
		.await?;
	let here = node("Here").await?;
	let library = here
		.core
		.libraries
		.create_library("Here".to_string(), None, here.core.context.clone())
		.await?;

	let code = rpc(
		&there.core,
		None,
		"action:network.pair.generate.input",
		json!({}),
	)
	.await?;
	tokio::time::timeout(
		LIMIT,
		rpc(
			&here.core,
			None,
			"action:network.pair.join.input",
			json!({ "code": code["qr_json"], "node_id": null }),
		),
	)
	.await??;
	wait_for_paired(&there.core, here.core.device.device_id()?).await?;
	wait_for_paired(&here.core, there.core.device.device_id()?).await?;

	let dir = TempDir::new()?;
	let devices = Devices {
		here,
		there,
		library,
		rules,
		steps,
		dir,
	};
	let root = devices.dir.path().canonicalize()?;
	devices.share(&root).await;
	Ok(devices)
}

/// How a job ended, and every progress report it sent.
#[derive(Debug)]
struct Ended {
	result: Result<JobOutput, String>,
	progress: Vec<Report>,
}

#[derive(Debug, Clone)]
struct Report {
	files: (u64, u64),
	/// Without a total while the size of a folder is not known
	bytes: (u64, Option<u64>),
	percentage: f32,
	message: String,
}

impl Ended {
	/// (copied, failed, skipped) of a job that finished.
	fn counts(&self) -> (usize, usize, usize) {
		match self.result.as_ref().unwrap() {
			JobOutput::FileCopy {
				copied_count,
				failed_count,
				skipped_count,
				..
			} => (*copied_count, *failed_count, *skipped_count),
			JobOutput::FileMove {
				moved_count,
				failed_count,
				skipped_count,
				..
			} => (*moved_count, *failed_count, *skipped_count),
			other => panic!("unexpected output {other:?}"),
		}
	}

	fn error(&self) -> &str {
		match &self.result {
			Err(error) => error,
			Ok(output) => panic!("the job did not fail: {output:?}"),
		}
	}

	fn never_passes_its_total(&self) {
		for report in &self.progress {
			assert!(report.files.0 <= report.files.1, "{report:?}");
			assert!(
				report.bytes.1.is_none_or(|total| report.bytes.0 <= total),
				"{report:?}"
			);
			assert!((0.0..=1.0).contains(&report.percentage), "{report:?}");
		}
	}

	fn last(&self) -> &Report {
		self.progress.last().expect("a job reports its progress")
	}
}

impl Devices {
	/// Lets `here` read and write below `path` on `there`.
	async fn share(&self, path: &Path) {
		let registry = self.there.core.networking().unwrap().protocol_registry();
		let handler = registry.read().await.get_handler("file_transfer").unwrap();
		handler
			.as_any()
			.downcast_ref::<FileTransferProtocolHandler>()
			.unwrap()
			.add_allowed_path(path.to_path_buf());
	}

	fn set(&self, rules: Rules) {
		*self.rules.lock().unwrap() = rules;
	}

	/// An empty folder in the temporary directory, which both devices use.
	fn folder(&self, name: &str) -> PathBuf {
		let folder = self.dir.path().canonicalize().unwrap().join(name);
		std::fs::create_dir_all(&folder).unwrap();
		folder
	}

	async fn start(&self, job: FileCopyJob) -> (JobId, tokio::task::JoinHandle<Ended>) {
		let handle = self.library.jobs().dispatch(job).await.unwrap();
		let id = handle.id();
		(id, tokio::spawn(watch(handle)))
	}

	async fn run(&self, job: FileCopyJob) -> Ended {
		let (_, ended) = self.start(job).await;
		ended.await.unwrap()
	}

	/// Undoes the newest operation on `there`. The folders of these tests belong to no location,
	/// so any of its libraries may have it.
	async fn undo_there(&self) -> Result<()> {
		for library in self.there.core.libraries.list().await {
			let receipt = rpc(
				&self.there.core,
				Some(library.id()),
				"action:files.undo.input",
				json!({}),
			)
			.await;
			let Ok(receipt) = receipt else {
				continue;
			};
			let id: Uuid = serde_json::from_value(receipt["id"].clone())?;
			return tokio::time::timeout(LIMIT, async {
				while let Some(info) = library.jobs().get_job_info(id).await? {
					if info.status.is_terminal() {
						anyhow::ensure!(info.status == JobStatus::Completed, "{info:?}");
						return Ok(());
					}
					tokio::time::sleep(Duration::from_millis(20)).await;
				}
				Err(anyhow!("the undo job is gone"))
			})
			.await?;
		}
		Err(anyhow!("nothing to undo"))
	}
}

async fn watch(handle: wing_core::infra::job::handle::JobHandle) -> Ended {
	let mut reports = handle.subscribe_progress();
	let mut progress = Vec::new();
	let mut note = |update: Progress| {
		if let Progress::Generic(update) = update {
			progress.push(Report {
				files: (update.completion.completed, update.completion.total),
				bytes: (
					update.completion.bytes_completed.unwrap_or(0),
					update.completion.total_bytes,
				),
				percentage: update.percentage,
				message: update.message,
			});
		}
	};
	let ended = tokio::time::timeout(LIMIT, async {
		let done = handle.wait();
		tokio::pin!(done);
		loop {
			tokio::select! {
				biased;
				update = reports.recv() => match update {
					Ok(update) => note(update),
					Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
					Err(_) => break done.await,
				},
				result = &mut done => {
					// The last reports may still be on their way.
					while let Ok(Ok(update)) =
						tokio::time::timeout(Duration::from_millis(200), reports.recv()).await
					{
						note(update);
					}
					break result;
				}
			}
		}
	})
	.await
	.expect("the job ends");
	Ended {
		result: ended.map_err(|error| error.to_string()),
		progress,
	}
}

/// Which way the files go.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
	/// From `here` to `there`
	Push,
	/// From `there` to `here`
	Pull,
	/// On `here`
	Local,
}

const WAYS: [Way; 3] = [Way::Push, Way::Pull, Way::Local];
const BETWEEN_DEVICES: [Way; 2] = [Way::Push, Way::Pull];

impl Way {
	fn source(self, path: &Path) -> WingPath {
		match self {
			Way::Pull => WingPath::physical("there".to_string(), path),
			_ => WingPath::local(path),
		}
	}

	fn destination(self, path: &Path) -> WingPath {
		match self {
			Way::Push => WingPath::physical("there".to_string(), path),
			_ => WingPath::local(path),
		}
	}

	fn job(
		self,
		sources: &[&Path],
		destination: &Path,
		policy: Option<FileConflictResolution>,
	) -> FileCopyJob {
		FileCopyJob::new(
			WingPathBatch::new(sources.iter().map(|path| self.source(path)).collect()),
			self.destination(destination),
		)
		.with_options(CopyOptions {
			conflict_resolution: policy,
			overwrite: policy == Some(FileConflictResolution::Overwrite),
			..Default::default()
		})
	}
}

const REPLACE: Option<FileConflictResolution> = Some(FileConflictResolution::Overwrite);

fn write(path: &Path, content: &str) {
	std::fs::create_dir_all(path.parent().unwrap()).unwrap();
	std::fs::write(path, content).unwrap();
}

/// Every file below `root` with its content, undo stashes left out. Nothing may be half
/// written.
fn files(root: &Path) -> BTreeMap<PathBuf, String> {
	let found = files_so_far(root);
	for path in found.keys() {
		let name = path.file_name().unwrap().to_string_lossy();
		assert!(!name.starts_with(".wing-part-"), "{path:?} was left behind");
	}
	found
}

fn files_so_far(root: &Path) -> BTreeMap<PathBuf, String> {
	let mut found = BTreeMap::new();
	let mut pending = vec![root.to_path_buf()];
	while let Some(folder) = pending.pop() {
		for entry in std::fs::read_dir(&folder).unwrap() {
			let path = entry.unwrap().path();
			let name = path.file_name().unwrap().to_string_lossy().into_owned();
			if name.starts_with(".wing-undo-") {
				continue;
			}
			if path.is_dir() {
				pending.push(path);
			} else if let Ok(content) = std::fs::read(&path) {
				found.insert(
					path.strip_prefix(root).unwrap().to_path_buf(),
					String::from_utf8_lossy(&content).into_owned(),
				);
			}
		}
	}
	found
}

/// The contents below `root`, whatever their files are called.
fn contents(root: &Path) -> Vec<String> {
	let mut contents: Vec<_> = files(root).into_values().collect();
	contents.sort();
	contents
}

/// A folder where a disk that ignores case sees one name for two files, more than once.
fn colliding(root: &Path) -> PathBuf {
	let folder = root.join("photos");
	for (name, content) in [
		("a.txt", "lower a"),
		("A.txt", "upper A"),
		("plain.txt", "plain"),
		("Docs/x.txt", "x in Docs"),
		("docs/x.txt", "x in docs"),
		("docs/only.txt", "only in docs"),
		("deep/er/Name.md", "Name"),
		("deep/er/NAME.md", "NAME"),
		("deep/er/name.md", "name"),
		// One name in two Unicode forms.
		("caf\u{e9}.txt", "precomposed"),
		("cafe\u{301}.txt", "decomposed"),
	] {
		let mut path = folder.clone();
		path.extend(name.split('/'));
		write(&path, content);
	}
	folder
}

/// Copies a folder with names that the disk treats as one, every way there is. Every content
/// arrives, and the job says how many files there are.
#[tokio::test]
async fn names_that_the_disk_treats_as_one_lose_no_content() -> Result<()> {
	let devices = devices().await?;
	if folds_case(&devices.folder("probe")) {
		// The source of this case needs a disk that tells the names apart.
		return Ok(());
	}
	let source = colliding(&devices.folder("source"));
	let expected = contents(&source);
	for disk in folding_disks() {
		devices.share(&disk.root).await;
		for way in WAYS {
			let destination = disk.folder(&format!("{way:?}"));
			let ended = devices.run(way.job(&[&source], &destination, None)).await;
			let arrived = files(&destination);
			assert_eq!(
				contents(&destination),
				expected,
				"{} {way:?}: {ended:?} left {arrived:?}",
				disk.kind
			);
			assert_eq!(ended.counts(), (expected.len(), 0, 0), "{way:?}");
			ended.never_passes_its_total();
			// The last message says so.
			let message = &ended.last().message;
			assert!(message.contains("one name"), "{way:?}: {message}");
		}
	}
	Ok(())
}

/// Cloud volumes have a way of their own. The service is a folder here, as the disk that gets
/// the files decides.
#[tokio::test]
async fn a_cloud_folder_loses_no_content_on_a_disk_that_ignores_case() -> Result<()> {
	let dir = TempDir::new()?;
	if folds_case(dir.path()) {
		return Ok(());
	}
	let expected = contents(&colliding(dir.path()));
	let cloud = Endpoint::Cloud {
		backend: Arc::new(LocalBackend::new(dir.path())),
		path: "photos".into(),
		volume: "gdrive://account".into(),
	};
	for disk in folding_disks() {
		for conflict in [None, REPLACE] {
			let destination = disk.folder(&format!("cloud-{conflict:?}"));
			let mut totals = TransferTotals::default();
			transfer_tree(
				&cloud,
				&Endpoint::Local(destination.join("photos")),
				false,
				conflict,
				&mut totals,
				&|_: &str, _: &TransferTotals| {},
				&mut TransferJournal::none(),
			)
			.await?;
			let case = format!("{} {conflict:?}", disk.kind);
			assert_eq!(contents(&destination), expected, "{case}");
			assert_eq!((totals.copied, totals.failed.len()), (11, 0), "{case}");
		}
	}
	Ok(())
}

/// A move deletes its source, so a content that did not arrive would be gone for good.
#[tokio::test]
async fn a_move_to_a_disk_that_ignores_case_loses_no_content() -> Result<()> {
	let devices = devices().await?;
	if folds_case(&devices.folder("probe")) {
		return Ok(());
	}
	for disk in folding_disks() {
		devices.share(&disk.root).await;
		for way in [Way::Local, Way::Push] {
			let root = devices.folder(&format!("{}-{way:?}", disk.kind));
			let source = colliding(&root);
			let expected = contents(&source);
			let destination = disk.folder(&format!("move-{way:?}"));
			let mut job = way.job(&[&source], &destination, None);
			job.options.delete_after_copy = true;
			job.options.move_mode = Some(MoveMode::Move);
			let ended = devices.run(job).await;
			assert_eq!(
				contents(&destination),
				expected,
				"{} {way:?}: {ended:?}, and the source is there: {}",
				disk.kind,
				source.exists()
			);
			assert_eq!(ended.counts(), (expected.len(), 0, 0), "{way:?}");
			assert!(!source.exists(), "{way:?}: moved, but still there");
		}
	}
	Ok(())
}

/// The items of one selection, chosen in two folders, land in one.
#[tokio::test]
async fn items_of_one_selection_never_replace_each_other() -> Result<()> {
	let devices = devices().await?;
	let root = devices.folder("selection");
	let mut sources = Vec::new();
	for (folder, name) in [("one", "a.txt"), ("two", "A.txt"), ("three", "a.txt")] {
		let path = root.join(folder).join(name);
		write(&path, &format!("{name} of {folder}"));
		sources.push(path);
	}
	for (folder, name) in [("one", "Docs"), ("two", "docs")] {
		let path = root.join(folder).join(name);
		write(&path.join("x.txt"), &format!("{name} of {folder}"));
		sources.push(path);
	}
	let sources: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
	let expected = contents(&root);
	assert_eq!(expected.len(), 5);

	let disks = folding_disks();
	let mut places: Vec<(String, PathBuf)> = disks
		.iter()
		.map(|disk| (disk.kind.to_string(), disk.folder("selections")))
		.collect();
	places.push(("this disk".into(), devices.folder("selections")));
	for (kind, place) in &places {
		devices.share(place).await;
		for way in WAYS {
			for (index, policy) in [
				None,
				REPLACE,
				Some(FileConflictResolution::Skip),
				Some(FileConflictResolution::AutoModifyName),
			]
			.into_iter()
			.enumerate()
			{
				let destination = place.join(format!("{way:?}-{index}"));
				std::fs::create_dir(&destination)?;
				let ended = devices.run(way.job(&sources, &destination, policy)).await;
				assert_eq!(
					contents(&destination),
					expected,
					"{kind} {way:?} {policy:?}: {ended:?}"
				);
				assert_eq!(ended.counts(), (5, 0, 0), "{kind} {way:?} {policy:?}");
			}
		}
	}
	Ok(())
}

/// What was at the destination before goes when Replace was chosen, and only that.
#[tokio::test]
async fn a_merge_replaces_old_files_but_none_of_its_own() -> Result<()> {
	let devices = devices().await?;
	if folds_case(&devices.folder("probe")) {
		return Ok(());
	}
	let source = devices.folder("merge").join("photos");
	write(&source.join("a.txt"), "new lower");
	write(&source.join("A.txt"), "new upper");
	write(&source.join("same.txt"), "new same");
	for disk in folding_disks() {
		devices.share(&disk.root).await;
		for way in WAYS {
			for (index, old) in ["a.txt", "A.txt", "A.TXT"].into_iter().enumerate() {
				let destination = disk.folder(&format!("merge-{way:?}-{index}"));
				let folder = destination.join("photos");
				write(&folder.join(old), "old");
				write(&folder.join("same.txt"), "old same");
				write(&folder.join("kept.txt"), "kept");
				let ended = devices
					.run(way.job(&[&source], &destination, REPLACE))
					.await;
				let mut arrived = contents(&destination);
				// Some disks do not say how they spell a name; the old file stays there then.
				arrived.retain(|content| content != "old");
				assert_eq!(
					arrived,
					["kept", "new lower", "new same", "new upper"],
					"{} {way:?} over {old}: {ended:?}",
					disk.kind
				);
				assert_eq!(ended.counts(), (3, 0, 0));
			}
		}
	}
	Ok(())
}

/// Names that a disk tells apart arrive as they are, and nothing is said about them.
#[tokio::test]
async fn a_disk_that_tells_names_apart_gets_every_name() -> Result<()> {
	let devices = devices().await?;
	let probe = devices.folder("probe");
	if folds_case(&probe) || folds_unicode_forms(&probe) {
		return Ok(());
	}
	let source = colliding(&devices.folder("source"));
	for way in WAYS {
		let destination = devices.folder(&format!("apart-{way:?}"));
		// The second time everything is there already.
		for policy in [None, REPLACE] {
			let ended = devices.run(way.job(&[&source], &destination, policy)).await;
			assert_eq!(
				files(&destination.join("photos")),
				files(&source),
				"{way:?}"
			);
			assert_eq!(ended.counts(), (11, 0, 0), "{way:?}");
			let message = &ended.last().message;
			assert!(!message.contains("one name"), "{way:?}: {message}");
		}
	}
	Ok(())
}

/// Waits until so many files are below `folder`, which may not be there yet.
async fn wait_for_files(folder: &Path, count: usize) {
	tokio::time::timeout(LIMIT, async {
		while !folder.is_dir() || files_so_far(folder).len() < count {
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
	})
	.await
	.expect("the job starts to copy");
}

/// Waits until so many files are at the destination, then pauses the job.
async fn pause_after(devices: &Devices, id: JobId, destination: &Path, count: usize) {
	wait_for_files(destination, count).await;
	tokio::time::timeout(LIMIT, async {
		devices.library.jobs().pause_job(id).await.unwrap();
		until_nothing_arrives(destination).await;
	})
	.await
	.expect("the job stops");
}

/// Until the task of a paused job stopped, a resume would find it running.
async fn until_nothing_arrives(destination: &Path) {
	let mut before = files_so_far(destination).len();
	loop {
		tokio::time::sleep(Duration::from_millis(300)).await;
		let now = files_so_far(destination).len();
		if now == before {
			break;
		}
		before = now;
	}
}

/// A paused copy that goes on ends like one that was never paused: every content once.
#[tokio::test]
async fn a_resumed_copy_keeps_both_files_and_counts_each_once() -> Result<()> {
	const FILES: usize = 60;

	let devices = devices().await?;
	if folds_case(&devices.folder("probe")) {
		return Ok(());
	}
	// Two folders, so that one is finished when the job stops.
	let root = devices.folder("resumed");
	let mut sources = Vec::new();
	for folder in ["first", "second"] {
		let source = root.join(folder);
		for pair in 0..FILES / 2 {
			for name in [format!("file {pair:02}"), format!("FILE {pair:02}")] {
				let content = format!("{folder} {name} ").repeat(8 * 1024);
				write(&source.join(name), &content);
			}
		}
		sources.push(source);
	}
	let sources: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
	let expected = contents(&root);
	let disks: Vec<FoldingDisk> = folding_disks();
	for disk in &disks {
		devices.share(&disk.root).await;
		for way in WAYS {
			let destination = disk.folder(&format!("resumed-{way:?}"));
			let (id, ended) = devices.start(way.job(&sources, &destination, None)).await;
			pause_after(&devices, id, &destination, FILES + 7).await;
			assert!(
				contents(&destination).len() < expected.len(),
				"{way:?}: the copy was over before the pause"
			);
			devices.library.jobs().resume_job(id).await?;
			let ended = ended.await?;
			let (arrived, wanted) = (contents(&destination), &expected);
			assert!(
				&arrived == wanted,
				"{} {way:?}: {} of {} files, {:?}",
				disk.kind,
				arrived.len(),
				wanted.len(),
				ended.result
			);
			assert_eq!(ended.counts(), (2 * FILES, 0, 0), "{way:?}");
			ended.never_passes_its_total();
			assert_eq!(ended.last().files, (2 * FILES as u64, 2 * FILES as u64));
		}
	}
	Ok(())
}

/// The files of a folder on another device are known only when its list arrives.
#[tokio::test]
async fn a_folder_from_another_device_counts_all_its_files() -> Result<()> {
	let devices = devices().await?;
	let root = devices.folder("counted");
	let folder = root.join("photos");
	for file in 0..200 {
		write(
			&folder.join(format!("{}", file % 7)).join(format!("{file}")),
			&format!("{file} ").repeat(500),
		);
	}
	let single = root.join("single.txt");
	write(&single, "one file");
	std::fs::create_dir_all(root.join("hollow").join("inner"))?;

	for way in BETWEEN_DEVICES {
		let destination = devices.folder(&format!("counted-{way:?}"));
		let ended = devices.run(way.job(&[&folder], &destination, None)).await;
		assert_eq!(files(&destination.join("photos")), files(&folder));
		assert_eq!(ended.counts(), (200, 0, 0), "{way:?}");
		ended.never_passes_its_total();
		assert_eq!(ended.last().files, (200, 200), "{way:?}");
		assert_eq!(ended.last().percentage, 1.0, "{way:?}");
		assert!(
			ended.progress.iter().any(|r| (1..200).contains(&r.files.0)),
			"{way:?}: no progress while the files arrive"
		);

		// With a file and an empty folder in the same selection.
		let destination = devices.folder(&format!("mixed-{way:?}"));
		let ended = devices
			.run(way.job(
				&[&single, &folder, &root.join("hollow")],
				&destination,
				None,
			))
			.await;
		assert!(destination.join("hollow").join("inner").is_dir());
		assert_eq!(ended.counts(), (201, 0, 0), "{way:?}");
		ended.never_passes_its_total();
		assert_eq!(ended.last().files, (201, 201), "{way:?}");

		// An empty folder holds no file.
		let destination = devices.folder(&format!("hollow-{way:?}"));
		let ended = devices
			.run(way.job(&[&root.join("hollow")], &destination, None))
			.await;
		assert!(destination.join("hollow").join("inner").is_dir());
		assert_eq!(ended.counts(), (0, 0, 0), "{way:?}");
		assert_eq!(ended.last().files, (0, 0), "{way:?}");
	}
	Ok(())
}

/// One file in the middle cannot be sent. The files that arrived count, and so does the
/// failure.
#[tokio::test]
async fn a_folder_that_fails_in_the_middle_counts_what_arrived() -> Result<()> {
	let devices = devices().await?;
	let root = devices.folder("broken");
	let folder = root.join("photos");
	for file in 0..20 {
		write(&folder.join(format!("{file:02}.txt")), &format!("{file}"));
	}
	let single = root.join("single.txt");
	write(&single, "one file");
	devices.set(Rules {
		refused: Some("12.txt"),
		..Default::default()
	});
	for way in BETWEEN_DEVICES {
		let destination = devices.folder(&format!("broken-{way:?}"));
		let ended = devices
			.run(way.job(&[&folder, &single], &destination, None))
			.await;
		assert_eq!(files(&destination.join("photos")).len(), 12, "{way:?}");
		assert_eq!(ended.counts(), (13, 1, 0), "{way:?}: {ended:?}");
		ended.never_passes_its_total();
		assert_eq!(ended.last().files, (13, 21), "{way:?}");

		// Alone, the job fails, and its reason has the numbers.
		let destination = devices.folder(&format!("alone-{way:?}"));
		let ended = devices.run(way.job(&[&folder], &destination, None)).await;
		assert!(
			ended.error().contains("12.txt") && ended.error().contains("12 of 20 files"),
			"{way:?}: {}",
			ended.error()
		);
	}
	Ok(())
}

/// A folder takes the place of a file, and a file that of a folder, when Replace was chosen.
#[tokio::test]
async fn an_item_replaces_one_of_another_kind() -> Result<()> {
	let devices = devices().await?;
	let root = devices.folder("kinds");
	let folder = root.join("folder").join("photos");
	write(&folder.join("a.txt"), "a");
	write(&folder.join("deep").join("b.txt"), "b");
	let file = root.join("file").join("photos");
	write(&file, "a file");

	for way in WAYS {
		let destination = devices.folder(&format!("folder-over-file-{way:?}"));
		write(&destination.join("photos"), "the old file");
		let ended = devices
			.run(way.job(&[&folder], &destination, REPLACE))
			.await;
		assert!(ended.result.is_ok(), "{way:?}: {ended:?}");
		assert_eq!(ended.counts(), (2, 0, 0), "{way:?}");
		assert_eq!(
			files(&destination.join("photos")),
			files(&folder),
			"{way:?}"
		);
		if way == Way::Push {
			devices.undo_there().await?;
			assert_eq!(contents(&destination), ["the old file"]);
		}

		let destination = devices.folder(&format!("file-over-folder-{way:?}"));
		write(
			&destination.join("photos").join("old.txt"),
			"in the old folder",
		);
		let ended = devices.run(way.job(&[&file], &destination, REPLACE)).await;
		assert!(ended.result.is_ok(), "{way:?}: {ended:?}");
		assert_eq!(ended.counts(), (1, 0, 0), "{way:?}");
		assert_eq!(contents(&destination), ["a file"], "{way:?}");
		if way == Way::Push {
			devices.undo_there().await?;
			assert_eq!(contents(&destination), ["in the old folder"]);
		}
	}
	Ok(())
}

/// The other policies leave what is there alone, whatever its kind.
#[tokio::test]
async fn skip_and_keep_both_leave_an_item_of_another_kind() -> Result<()> {
	let devices = devices().await?;
	let root = devices.folder("policies");
	let folder = root.join("folder").join("photos");
	write(&folder.join("a.txt"), "a");
	let file = root.join("file").join("photos");
	write(&file, "a file");
	for way in WAYS {
		for (source, old) in [(&folder, "photos"), (&file, "photos/old.txt")] {
			let kind = old.len();
			let place = |policy: &str| {
				let destination = devices.folder(&format!("{policy}-{way:?}-{kind}"));
				let mut path = destination.clone();
				path.extend(old.split('/'));
				write(&path, "old");
				(destination, path)
			};
			let (destination, kept) = place("skip");
			let ended = devices
				.run(way.job(&[source], &destination, Some(FileConflictResolution::Skip)))
				.await;
			assert_eq!(ended.counts(), (0, 0, 1), "{way:?}");
			assert_eq!(contents(&destination), ["old"], "{way:?}");
			assert_eq!(std::fs::read_to_string(kept)?, "old");

			let (destination, kept) = place("both");
			let policy = Some(FileConflictResolution::AutoModifyName);
			let ended = devices.run(way.job(&[source], &destination, policy)).await;
			assert_eq!(ended.counts(), (1, 0, 0), "{way:?}");
			assert_eq!(std::fs::read_to_string(kept)?, "old");
			assert!(destination.join("photos (1)").exists(), "{way:?}");

			let (destination, kept) = place("ask");
			let ended = devices.run(way.job(&[source], &destination, None)).await;
			assert!(ended.error().contains("already exists"), "{way:?}");
			assert_eq!(std::fs::read_to_string(kept)?, "old");
		}
	}
	Ok(())
}

/// A copy that breaks puts back what it had set aside.
#[tokio::test]
async fn a_broken_copy_puts_the_old_item_back() -> Result<()> {
	let devices = devices().await?;
	let root = devices.folder("back");
	let folder = root.join("folder").join("photos");
	for name in ["1.txt", "2.txt", "refused.bin", "z.txt"] {
		write(&folder.join("deep").join(name), name);
	}
	let file = root.join("file").join("refused.bin");
	write(&file, "a file");
	devices.set(Rules {
		refused: Some("refused.bin"),
		..Default::default()
	});
	for way in BETWEEN_DEVICES {
		let destination = devices.folder(&format!("back-folder-{way:?}"));
		write(&destination.join("photos"), "the old file");
		let ended = devices
			.run(way.job(&[&folder], &destination, REPLACE))
			.await;
		assert!(ended.error().contains("refused.bin"), "{}", ended.error());
		assert_eq!(contents(&destination), ["the old file"], "{way:?}");
		assert!(destination.join("photos").is_file());
		assert_eq!(
			std::fs::read_dir(&destination)?.count(),
			1,
			"{way:?}: something is left of the copy"
		);

		let destination = devices.folder(&format!("back-file-{way:?}"));
		write(&destination.join("refused.bin").join("old.txt"), "old");
		let ended = devices.run(way.job(&[&file], &destination, REPLACE)).await;
		ended.error();
		assert_eq!(contents(&destination), ["old"], "{way:?}");
		assert_eq!(std::fs::read_dir(&destination)?.count(), 1, "{way:?}");
	}
	Ok(())
}

/// A folder that takes the place of a file is stopped in the middle. A cancel puts the file
/// back, and a pause keeps what arrived, so that the copy can go on.
#[tokio::test]
async fn a_stopped_copy_keeps_the_old_item() -> Result<()> {
	const FILES: usize = 150;

	let devices = devices().await?;
	let folder = devices.folder("stopped").join("photos");
	for file in 0..FILES {
		let content = format!("{file} ").repeat(16 * 1024);
		write(&folder.join(format!("{file:03}")), &content);
	}
	for way in WAYS {
		let destination = devices.folder(&format!("cancelled-{way:?}"));
		let old = destination.join("photos");
		write(&old, "the old file");
		let (id, ended) = devices
			.start(way.job(&[&folder], &destination, REPLACE))
			.await;
		wait_for_files(&old, 5).await;
		devices.library.jobs().cancel_job(id).await?;
		assert!(ended.await?.result.is_err(), "{way:?}");
		until_only_a_file_is_left(&old)
			.await
			.with_context(|| format!("{way:?}"))?;
		assert_eq!(contents(&destination), ["the old file"], "{way:?}");

		let destination = devices.folder(&format!("paused-{way:?}"));
		let new = destination.join("photos");
		write(&new, "the old file");
		let (id, ended) = devices
			.start(way.job(&[&folder], &destination, REPLACE))
			.await;
		pause_after(&devices, id, &new, 5).await;
		assert!(files(&new).len() < FILES, "{way:?}: over before the pause");
		let kept = std::fs::read_dir(&destination)?
			.map(|entry| entry.unwrap().path())
			.find(|path| *path != new)
			.expect("the old file is in the undo history");
		assert_eq!(contents(&kept), ["the old file"], "{way:?}");
		devices.library.jobs().resume_job(id).await?;
		let ended = ended.await?;
		assert_eq!(ended.counts(), (FILES, 0, 0), "{way:?}");
		ended.never_passes_its_total();
		assert!(files(&new) == files(&folder), "{way:?}: other files");
	}
	Ok(())
}

/// Waits until `path` is a file and nothing else is next to it. The other device puts an item
/// back in its own time, and removes the folder that held it after that.
async fn until_only_a_file_is_left(path: &Path) -> Result<()> {
	let names = || -> Vec<_> {
		std::fs::read_dir(path.parent().unwrap())
			.unwrap()
			.map(|entry| entry.unwrap().file_name())
			.collect()
	};
	tokio::time::timeout(LIMIT, async {
		while !(path.is_file() && names().len() == 1) {
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	})
	.await
	.map_err(|_| anyhow!("the old file is not back, or not alone: {:?}", names()))
}

/// When a cancel reaches a copy that was asked to pause.
#[derive(Clone, Copy, Debug)]
enum CancelComes {
	/// At once, so before the job stopped, or right after that
	WithThePause,
	WhilePaused,
	AfterTheResume,
}

/// A pause may keep a half folder and what it replaces, as the copy goes on later. A cancel ends
/// the copy as if it had never been paused.
#[tokio::test]
async fn a_cancel_takes_back_what_a_pause_kept() -> Result<()> {
	const FILES: usize = 150;

	let devices = devices().await?;
	let folder = devices.folder("taken-back").join("photos");
	for file in 0..FILES {
		let content = format!("{file} ").repeat(16 * 1024);
		write(&folder.join(format!("{file:03}")), &content);
	}
	for way in WAYS {
		for comes in [
			CancelComes::WithThePause,
			CancelComes::WhilePaused,
			CancelComes::AfterTheResume,
		] {
			let case = format!("{way:?}-{comes:?}");
			let destination = devices.folder(&case);
			let place = destination.join("photos");
			write(&place, "the old file");
			devices.steps.lock().unwrap().clear();
			let (id, ended) = devices
				.start(way.job(&[&folder], &destination, REPLACE))
				.await;
			let jobs = devices.library.jobs();
			match comes {
				CancelComes::WithThePause => {
					let job = jobs.get_job(id).await.unwrap();
					wait_for_files(&place, 5).await;
					let cancel = async {
						while job.status() != JobStatus::Paused {
							tokio::task::yield_now().await;
						}
						jobs.cancel_job(id).await
					};
					let (_, cancelled) = tokio::join!(jobs.pause_job(id), cancel);
					cancelled?;
				}
				CancelComes::WhilePaused => {
					pause_after(&devices, id, &place, 5).await;
					assert!(place.is_dir(), "{case}: a pause keeps what arrived");
					jobs.cancel_job(id).await?;
				}
				CancelComes::AfterTheResume => {
					pause_after(&devices, id, &place, 5).await;
					let arrived = files_so_far(&place).len();
					jobs.resume_job(id).await?;
					wait_for_files(&place, arrived + 3).await;
					jobs.cancel_job(id).await?;
				}
			}
			assert!(ended.await?.result.is_err(), "{case}");
			until_only_a_file_is_left(&place)
				.await
				.with_context(|| case.clone())?;
			assert_eq!(contents(&destination), ["the old file"], "{case}");

			if way == Way::Push {
				let steps = || devices.steps.lock().unwrap().clone();
				tokio::time::timeout(LIMIT, async {
					while steps().last().is_none_or(|step| step != "Close") {
						tokio::time::sleep(Duration::from_millis(20)).await;
					}
				})
				.await
				.map_err(|_| anyhow!("{case}: the copy was not closed: {:?}", steps()))?;
				let count = |what: &str| steps().iter().filter(|step| step.contains(what)).count();
				assert_eq!(count("arrived: false"), 1, "{case}: {:?}", steps());
				assert_eq!(count("Close"), 1, "{case}: {:?}", steps());
			}
		}
	}
	Ok(())
}

/// A pause and a cancel stop a pull within a file, also when the other device sends nothing
/// any more.
#[tokio::test]
async fn a_pull_stops_within_a_file() -> Result<()> {
	let devices = devices().await?;
	let source = devices.folder("long").join("long.txt");
	write(&source, &"long ".repeat(1 << 20));
	for pause in [true, false] {
		devices.set(Rules {
			stalls_after: Some(2 << 20),
			..Default::default()
		});
		devices.steps.lock().unwrap().clear();
		let destination = devices.folder(&format!("long-{pause}"));
		write(&destination.join("long.txt"), "the old file");
		let (id, ended) = devices
			.start(Way::Pull.job(&[&source], &destination, REPLACE))
			.await;
		let has_partial = || {
			let found = files_so_far(&destination);
			found
				.keys()
				.any(|path| path.to_string_lossy().starts_with(".wing-part-"))
		};
		let has_stalled = || devices.steps.lock().unwrap().iter().any(|s| s == STALLED);
		tokio::time::timeout(LIMIT, async {
			while !has_stalled() || !has_partial() {
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		})
		.await
		.map_err(|_| anyhow!("the pull does not start"))?;

		tokio::time::timeout(Duration::from_secs(20), async {
			if pause {
				devices.library.jobs().pause_job(id).await?;
			} else {
				devices.library.jobs().cancel_job(id).await?;
			}
			while has_partial() {
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
			anyhow::Ok(())
		})
		.await
		.map_err(|_| anyhow!("the pull goes on, pause: {pause}"))??;

		devices.set(Rules::default());
		if pause {
			until_nothing_arrives(&destination).await;
			devices.library.jobs().resume_job(id).await?;
			assert_eq!(ended.await?.counts(), (1, 0, 0));
			assert!(contents(&destination) == contents(source.parent().unwrap()));
		} else {
			ended.await?.error();
			assert_eq!(contents(&destination), ["the old file"]);
		}
	}
	Ok(())
}

/// The other device sets the old file aside, and its answer is lost. The sender takes back
/// what it began, or says where the old file is.
#[tokio::test]
async fn an_item_without_an_answer_is_taken_back() -> Result<()> {
	let devices = devices().await?;
	let root = devices.folder("unanswered");
	let folder = root.join("photos");
	write(&folder.join("a.txt"), "a");
	devices.set(Rules {
		silent: true,
		..Default::default()
	});

	let destination = devices.folder("unanswered-back");
	write(&destination.join("photos"), "the old file");
	let ended = devices
		.run(Way::Push.job(&[&folder], &destination, REPLACE))
		.await;
	assert!(ended.error().contains("did not answer"), "{ended:?}");
	assert_eq!(contents(&destination), ["the old file"]);
	assert!(destination.join("photos").is_file());
	assert_eq!(std::fs::read_dir(&destination)?.count(), 1);

	// Somebody took the place in the meantime, so the old file cannot come back.
	let destination = devices.folder("unanswered-taken");
	let place = destination.join("photos");
	write(&place, "the old file");
	let (_, ended) = devices
		.start(Way::Push.job(&[&folder], &destination, REPLACE))
		.await;
	tokio::time::timeout(LIMIT, async {
		while place.exists() {
			tokio::time::sleep(Duration::from_millis(5)).await;
		}
	})
	.await?;
	write(&place, "from somebody else");
	let ended = ended.await?;
	assert!(ended.error().contains("undo history"), "{ended:?}");
	assert_eq!(contents(&destination), ["from somebody else"]);
	Ok(())
}

/// The other device forgets a copy when its job is over, and not while it is paused.
#[tokio::test]
async fn a_job_that_ends_closes_its_copy() -> Result<()> {
	const FILES: usize = 100;

	let devices = devices().await?;
	let folder = devices.folder("closing").join("photos");
	for file in 0..FILES {
		let content = format!("{file} ").repeat(16 * 1024);
		write(&folder.join(format!("{file:03}")), &content);
	}
	let small = devices.folder("closing").join("small.txt");
	write(&small, "small");
	let closed = || {
		let steps = devices.steps.lock().unwrap();
		steps
			.iter()
			.filter(|step| step.starts_with("Close"))
			.count()
	};
	let closes = async |count: usize| {
		tokio::time::timeout(Duration::from_secs(20), async {
			while closed() < count {
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		})
		.await
		.map_err(|_| anyhow!("{} of {count} copies were closed", closed()))
	};

	// Done, failed and cancelled.
	let destination = devices.folder("closing-done");
	let ended = devices
		.run(Way::Push.job(&[&small], &destination, None))
		.await;
	assert_eq!(ended.counts(), (1, 0, 0));
	closes(1).await?;
	devices.set(Rules {
		refused: Some("small.txt"),
		..Default::default()
	});
	let ended = devices
		.run(Way::Push.job(&[&small], &destination, REPLACE))
		.await;
	ended.error();
	closes(2).await?;
	devices.set(Rules::default());
	let destination = devices.folder("closing-cancelled");
	let (id, ended) = devices
		.start(Way::Push.job(&[&folder], &destination, None))
		.await;
	wait_for_files(&destination, 3).await;
	devices.library.jobs().cancel_job(id).await?;
	ended.await?.error();
	closes(3).await?;

	// Paused, resumed and done.
	let destination = devices.folder("closing-paused");
	let (id, ended) = devices
		.start(Way::Push.job(&[&folder], &destination, None))
		.await;
	pause_after(&devices, id, &destination, 3).await;
	assert_eq!(closed(), 3, "a paused job goes on later");
	devices.library.jobs().resume_job(id).await?;
	assert_eq!(ended.await?.counts(), (FILES, 0, 0));
	closes(4).await?;

	// Neither device counts a transfer as one that goes on, or it would never forget it.
	for node in [&devices.here, &devices.there] {
		let registry = node.core.networking().unwrap().protocol_registry();
		let handler = registry.read().await.get_handler("file_transfer").unwrap();
		let handler = handler
			.as_any()
			.downcast_ref::<FileTransferProtocolHandler>()
			.unwrap();
		tokio::time::timeout(LIMIT, async {
			while !handler.get_active_transfers().is_empty() {
				tokio::time::sleep(Duration::from_millis(20)).await;
			}
		})
		.await
		.map_err(|_| anyhow!("{:?}", handler.get_active_transfers()))?;
	}
	Ok(())
}

/// The device that receives runs 3.20.0. What it can do still works, and what it cannot is
/// refused with the reason, before anything is written.
#[tokio::test]
async fn an_older_device_gets_what_it_can_take_and_a_reason_otherwise() -> Result<()> {
	let devices = devices().await?;
	devices.set(Rules {
		old: true,
		..Default::default()
	});
	let root = devices.folder("older");
	let folder = root.join("folder").join("photos");
	write(&folder.join("a.txt"), "a");
	write(&folder.join("b.txt"), "b");
	let file = root.join("file").join("photos");
	write(&file, "a file");

	for way in BETWEEN_DEVICES {
		let destination = devices.folder(&format!("older-{way:?}"));
		let ended = devices.run(way.job(&[&folder], &destination, None)).await;
		assert_eq!(ended.counts(), (2, 0, 0), "{way:?}: {ended:?}");
		let ended = devices
			.run(way.job(&[&folder], &destination, REPLACE))
			.await;
		assert_eq!(ended.counts(), (2, 0, 0), "{way:?}: {ended:?}");
		assert_eq!(files(&destination.join("photos")), files(&folder));
	}

	// A device that only sends needs no new message.
	let destination = devices.folder("older-kinds-pull");
	write(&destination.join("photos"), "the old file");
	let ended = devices
		.run(Way::Pull.job(&[&folder], &destination, REPLACE))
		.await;
	assert_eq!(ended.counts(), (2, 0, 0), "{ended:?}");

	for (source, old) in [(&folder, "photos"), (&file, "photos/old.txt")] {
		let destination = devices.folder(&format!("older-kinds-{}", old.len()));
		let mut path = destination.clone();
		path.extend(old.split('/'));
		write(&path, "old");
		let ended = devices
			.run(Way::Push.job(&[source], &destination, REPLACE))
			.await;
		let error = ended.error();
		assert!(error.contains("older WingDrive"), "{error}");
		assert!(!error.contains("Could not make the folder"), "{error}");
		assert_eq!(contents(&destination), ["old"]);

		// The action says so before it starts a job.
		let refused = rpc(
			&devices.here.core,
			Some(devices.library.id()),
			"action:files.copy.input",
			json!({
				"sources": { "paths": [Way::Push.source(source)] },
				"destination": Way::Push.destination(&destination),
				"overwrite": true,
				"verify_checksum": false,
				"preserve_timestamps": true,
				"move_files": false,
				"copy_method": "Auto",
				"on_conflict": "Overwrite",
			}),
		)
		.await
		.unwrap_err()
		.to_string();
		assert!(refused.contains("older WingDrive"), "{refused}");
	}
	Ok(())
}

/// 3.20.0 writes over a file that it just got. The sender asks it first, so nothing is lost.
#[tokio::test]
async fn an_older_device_with_a_disk_that_ignores_case_loses_no_content() -> Result<()> {
	let devices = devices().await?;
	if folds_case(&devices.folder("probe")) {
		return Ok(());
	}
	devices.set(Rules {
		old: true,
		..Default::default()
	});
	let root = devices.folder("older-case");
	let source = colliding(&root);
	let twin = root.join("other").join("PHOTOS");
	write(&twin.join("twin.txt"), "twin");
	let mut expected = contents(&source);
	expected.push("twin".into());
	expected.sort();
	for disk in folding_disks() {
		devices.share(&disk.root).await;
		let destination = disk.folder("older");
		let ended = devices
			.run(Way::Push.job(&[&source, &twin], &destination, REPLACE))
			.await;
		assert_eq!(contents(&destination), expected, "{}: {ended:?}", disk.kind);
		assert_eq!(ended.counts(), (expected.len(), 0, 0));
	}
	Ok(())
}

/// The two streaming methods of a copy on one device share the rule.
#[tokio::test]
async fn every_local_method_keeps_both_files() -> Result<()> {
	let devices = devices().await?;
	if folds_case(&devices.folder("probe")) {
		return Ok(());
	}
	let source = colliding(&devices.folder("methods"));
	let expected = contents(&source);
	for disk in folding_disks() {
		for method in [CopyMethod::Auto, CopyMethod::Atomic, CopyMethod::Streaming] {
			let destination = disk.folder(&format!("{method:?}"));
			let mut job = Way::Local.job(&[&source], &destination, None);
			job.options.copy_method = method.clone();
			job.options.verify_checksum = true;
			let ended = devices.run(job).await;
			assert_eq!(contents(&destination), expected, "{} {method:?}", disk.kind);
			assert_eq!(ended.counts(), (expected.len(), 0, 0), "{method:?}");
		}
	}
	Ok(())
}

/// A second path to a folder, which goes away when it is dropped.
#[cfg(unix)]
struct Alias {
	kind: &'static str,
	path: PathBuf,
}

#[cfg(unix)]
impl Drop for Alias {
	fn drop(&mut self) {
		if self.kind == BIND_MOUNT {
			let _ = as_root(&["umount", "-l", self.path.to_str().unwrap()]);
		}
	}
}

#[cfg(unix)]
const BIND_MOUNT: &str = "bind mount";

/// Second paths to `folder`, made in the empty folder `place`: a link, and a bind mount where
/// this machine can make one. A rename to a bind mount fails as if it were another disk.
#[cfg(unix)]
fn aliases(folder: &Path, place: &Path) -> Vec<Alias> {
	let link = place.join("link");
	std::os::unix::fs::symlink(folder, &link).unwrap();
	let mut aliases = vec![Alias {
		kind: "link",
		path: link,
	}];
	if cfg!(target_os = "linux") {
		let path = place.join("mount");
		std::fs::create_dir(&path).unwrap();
		let (from, to) = (folder.to_str().unwrap(), path.to_str().unwrap());
		match as_root(&["mount", "--bind", from, to]) {
			Ok(_) => aliases.push(Alias {
				kind: BIND_MOUNT,
				path,
			}),
			Err(reason) => {
				assert!(std::env::var_os("CI").is_none(), "CI must mount: {reason}");
				eprintln!("no bind mount: {reason}");
			}
		}
	}
	aliases
}

#[cfg(unix)]
const METHODS: [CopyMethod; 3] = [CopyMethod::Auto, CopyMethod::Atomic, CopyMethod::Streaming];

#[cfg(unix)]
fn local_job(source: &Path, to: &Path, moves: bool, method: &CopyMethod) -> FileCopyJob {
	let mut job = Way::Local.job(&[source], to, REPLACE);
	job.options.copy_method = method.clone();
	job.options.delete_after_copy = moves;
	job.options.move_mode = moves.then_some(MoveMode::Move);
	job
}

/// The destination is the folder that the item is in, by another path. The item is the only
/// one there is, so a move that deletes its source would lose it.
#[cfg(unix)]
#[tokio::test]
async fn a_move_to_where_the_item_is_keeps_it() -> Result<()> {
	let devices = devices().await?;
	let real = devices.folder("same/real");
	write(&real.join("note.txt"), "note");
	write(&real.join("box/inner.txt"), "inner");
	let before = files(&real);
	for alias in aliases(&real, &devices.folder("same/aliases")) {
		for (from, to) in [(&real, &alias.path), (&alias.path, &real)] {
			for item in ["note.txt", "box"] {
				for method in METHODS {
					let ended = devices
						.run(local_job(&from.join(item), to, true, &method))
						.await;
					let case = format!("{} {item} {method:?}", alias.kind);
					assert_eq!(files(&real), before, "{case}");
					ended.error();
				}
			}
		}
	}
	Ok(())
}

/// The destination is inside the source, or holds it, and only the disk can tell.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_does_not_go_into_itself_through_another_path() -> Result<()> {
	let devices = devices().await?;
	let real = devices.folder("nested/real");
	write(&real.join("box/inner.txt"), "inner");
	// What is in the inner box at `deep/box` belongs in the outer one at the place of the inner box.
	write(&real.join("box/deep/box/deep/box/last.txt"), "last");
	let before = files(&real);
	let inside = aliases(&real.join("box/deep"), &devices.folder("nested/inside"));
	let around = aliases(&real, &devices.folder("nested/around"));
	let cases = inside.iter().map(|alias| (alias, real.join("box"))).chain(
		around
			.iter()
			.map(|alias| (alias, real.join("box/deep/box"))),
	);
	for (alias, source) in cases {
		for moves in [true, false] {
			for method in METHODS {
				let ended = devices
					.run(local_job(&source, &alias.path, moves, &method))
					.await;
				let case = format!("{source:?} to {:?} {moves} {method:?}", alias.path);
				let after = files(&real);
				for (path, content) in &before {
					assert_eq!(after.get(path), Some(content), "{case}: {path:?}");
				}
				assert!(after.len() < 20, "{case}: {after:?}");
				ended.error();
			}
		}
	}
	Ok(())
}

/// Two hard links are two items: one goes, and the other one stays with the content.
#[cfg(unix)]
#[tokio::test]
async fn a_move_over_another_link_to_the_file_removes_the_source() -> Result<()> {
	let devices = devices().await?;
	for method in METHODS {
		let from = devices.folder(&format!("links/{method:?}/from"));
		let to = devices.folder(&format!("links/{method:?}/to"));
		write(&from.join("note.txt"), "note");
		std::fs::hard_link(from.join("note.txt"), to.join("note.txt"))?;
		let ended = devices
			.run(local_job(&from.join("note.txt"), &to, true, &method))
			.await;
		assert_eq!(ended.counts(), (1, 0, 0), "{method:?}");
		assert!(files(&from).is_empty(), "{method:?}");
		assert_eq!(contents(&to), ["note"], "{method:?}");
	}
	Ok(())
}

#[tokio::test]
async fn a_rename_that_changes_only_the_case_keeps_the_item() -> Result<()> {
	let devices = devices().await?;
	for disk in folding_disks() {
		let folder = disk.folder("rename");
		write(&folder.join("photo.JPG"), "photo");
		write(&folder.join("trips/one.txt"), "one");
		let is_named = |name: &str| {
			let mut names = std::fs::read_dir(&folder).unwrap();
			names.any(|entry| entry.unwrap().file_name().to_str() == Some(name))
		};
		for (old, new) in [("photo.JPG", "photo.jpg"), ("trips", "Trips")] {
			let case = format!("{} {new}", disk.kind);
			let job = FileCopyJob::new_rename(WingPath::local(folder.join(old)), new.into());
			let (id, ended) = devices.start(job).await;
			let ended = ended.await?;
			assert_eq!(contents(&folder), ["one", "photo"], "{case}");
			assert_eq!(ended.counts().1, 0, "{case}");
			assert!(is_named(new), "{case}");

			let undo = devices
				.library
				.jobs()
				.dispatch(FileUndoJob { job_id: id.0 })
				.await?;
			assert!(
				matches!(
					undo.wait().await?,
					JobOutput::FileUndo {
						undone_count: 1,
						..
					}
				),
				"{case}"
			);
			assert_eq!(contents(&folder), ["one", "photo"], "{case}");
			assert!(is_named(old), "{case}");
		}
	}
	Ok(())
}
