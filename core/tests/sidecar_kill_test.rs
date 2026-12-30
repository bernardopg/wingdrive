//! Kills a real `wing-daemon` process while it makes sidecars, starts it again and asks
//! twice for the same ones. Everything goes through the RPC and the disk, like a client.
#![cfg(target_os = "linux")]

mod helpers;

use std::{
	path::{Path, PathBuf},
	process::{Child, Command, Stdio},
	time::Duration,
};

use anyhow::{bail, Context, Result};
use helpers::{
	media_tools::{eventually, files_below, is_whole, partial_files, MediaTools, MP4_HEADER},
	TestConfigBuilder,
};
use serde_json::{json, Value};
use uuid::Uuid;
use wing_core::{
	domain::addressing::WingPath,
	infra::daemon::{
		client::DaemonClient,
		types::{DaemonRequest, DaemonResponse},
	},
	ops::sidecar::{SidecarFormat, SidecarKind, SidecarPathBuilder, SidecarVariant},
};

/// A `wing-daemon` process with its data, home and temporary files in one folder.
struct Daemon {
	child: Child,
	client: DaemonClient,
	library: Option<Uuid>,
}

impl Daemon {
	async fn start(root: &Path, tools: &MediaTools) -> Result<Self> {
		let port = std::net::TcpListener::bind("127.0.0.1:0")?
			.local_addr()?
			.port();
		let home = root.join("home");
		let mut child = Command::new(env!("CARGO_BIN_EXE_wing-daemon"))
			.arg("--data-dir")
			.arg(root.join("data"))
			.env("WING_DAEMON_PORT", port.to_string())
			.env("PATH", tools.search_path())
			.env("HOME", &home)
			.env("XDG_CONFIG_HOME", home.join("config"))
			.env("XDG_DATA_HOME", home.join("share"))
			.env("XDG_CACHE_HOME", home.join("cache"))
			.env("TMPDIR", root.join("tmp"))
			.stdin(Stdio::null())
			.stdout(std::fs::File::create(root.join("daemon.log"))?)
			.stderr(Stdio::null())
			.spawn()?;
		let client = DaemonClient::new(format!("127.0.0.1:{port}"));
		eventually("the daemon answers", async || {
			if let Some(status) = child.try_wait().unwrap() {
				panic!("the daemon stopped: {status}");
			}
			matches!(
				client.send(&DaemonRequest::Ping).await,
				Ok(DaemonResponse::Pong)
			)
		})
		.await;
		Ok(Self {
			child,
			client,
			library: None,
		})
	}

	async fn rpc(&self, method: &str, payload: Value) -> Result<Value> {
		rpc(&self.client, self.library, method, payload).await
	}

	/// SIGKILL, so nothing in the process can clean up.
	fn kill(&mut self) {
		self.child.kill().unwrap();
		self.child.wait().unwrap();
	}
}

impl Drop for Daemon {
	fn drop(&mut self) {
		let _ = self.child.kill();
		let _ = self.child.wait();
	}
}

async fn rpc(
	client: &DaemonClient,
	library_id: Option<Uuid>,
	method: &str,
	payload: Value,
) -> Result<Value> {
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
	let reply = tokio::time::timeout(Duration::from_secs(60), client.send(&request))
		.await?
		.map_err(|e| anyhow::anyhow!("{e}"))?;
	match reply {
		DaemonResponse::JsonOk(value) => Ok(value),
		other => bail!("{request:?} answered {other:?}"),
	}
}

/// An indexed file as clients see it.
struct Indexed {
	entry: Uuid,
	content: Uuid,
}

async fn indexed(daemon: &Daemon, path: &Path) -> Result<Indexed> {
	let mut found = None;
	eventually("the file is indexed", async || {
		let file = daemon
			.rpc("query:files.by_path", json!({ "path": path }))
			.await
			.unwrap_or_default();
		let id = |value: &Value| value.as_str().and_then(|id| id.parse::<Uuid>().ok());
		found = id(&file["id"]).zip(id(&file["content_identity"]["uuid"]));
		found.is_some()
	})
	.await;
	let (entry, content) = found.unwrap();
	Ok(Indexed { entry, content })
}

/// The jobs in one of these states.
async fn jobs(daemon: &Daemon, states: &[&str]) -> Result<Vec<Value>> {
	let list = daemon
		.rpc("query:jobs.list", json!({ "status": null }))
		.await?;
	Ok(list["jobs"]
		.as_array()
		.context("a job list")?
		.iter()
		.filter(|job| {
			let status = job["status"].as_str().unwrap_or_default().to_lowercase();
			states.contains(&status.as_str())
		})
		.cloned()
		.collect())
}

/// Whether the daemon has the file open.
fn holds_open(daemon: &Daemon, path: &Path) -> bool {
	std::fs::read_dir(format!("/proc/{}/fd", daemon.child.id()))
		.unwrap()
		.flatten()
		.any(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target == path))
}

#[tokio::test]
async fn a_killed_daemon_leaves_no_partial_sidecar_and_makes_each_request_once() -> Result<()> {
	let root = tempfile::tempdir()?;
	let root = root.path();
	let media = root.join("media");
	for folder in ["home", "tmp", "data", "media"] {
		std::fs::create_dir(root.join(folder))?;
	}
	// No watcher and no network: only the requests of this test make sidecars.
	let mut config = TestConfigBuilder::new(root.join("data")).build()?;
	// A location needs the volume it is on.
	config.services.volume_monitoring_enabled = true;
	config.save()?;
	let photo = media.join("photo.png");
	image::RgbImage::from_pixel(64, 48, image::Rgb([42, 99, 160])).save(&photo)?;
	image::RgbImage::from_pixel(64, 48, image::Rgb([160, 99, 42])).save(media.join("room.png"))?;
	std::fs::write(media.join("clip.mp4"), MP4_HEADER)?;
	let tools = MediaTools::new()?;

	let mut daemon = Daemon::start(root, &tools).await?;
	let libraries = daemon
		.rpc("query:libraries.list", json!({ "include_stats": false }))
		.await?;
	let library = libraries[0]["id"].as_str().unwrap().parse()?;
	let library_path = PathBuf::from(libraries[0]["path"].as_str().unwrap());
	daemon.library = Some(library);
	let location = daemon
		.rpc(
			"action:locations.add.input",
			json!({ "path": WingPath::local(&media), "name": "Media", "mode": "Content", "job_policies": null }),
		)
		.await?;
	let indexer = location["job_id"].as_str().context("the indexing job")?;
	let photo_file = indexed(&daemon, &photo).await?;
	let room = indexed(&daemon, &media.join("room.png")).await?;
	let clip = indexed(&daemon, &media.join("clip.mp4")).await?;
	let build = |content: &Uuid, kind, variant, format| {
		SidecarPathBuilder::new(&library_path)
			.build(content, &kind, &SidecarVariant::new(variant), &format)
			.absolute_path
	};
	let splat = build(
		&room.content,
		SidecarKind::GaussianSplat,
		"ply",
		SidecarFormat::Ply,
	);
	let proxy = build(
		&clip.content,
		SidecarKind::Proxy,
		"proxy_scrub",
		SidecarFormat::Mp4,
	);
	let thumbnail = build(
		&photo_file.content,
		SidecarKind::Thumb,
		"grid@1x",
		SidecarFormat::Webp,
	);

	let splat_request = || {
		(
			"action:media.splat.generate.input",
			json!({ "entry_uuid": room.entry, "model_path": null }),
		)
	};
	let proxy_request = || {
		(
			"action:media.proxy.generate.input",
			json!({
				"entry_uuid": clip.entry, "resolution": null, "force": false,
				"use_hardware_accel": false,
			}),
		)
	};
	let thumbnail_request = || {
		(
			"action:media.thumbnail.input",
			json!({ "paths": [], "size": 256, "quality": 85 }),
		)
	};

	// Stop each generator in the middle: the programs after half of their file, and the
	// image decoder in a pipe that has no data.
	tools.hold(true);
	let (method, payload) = splat_request();
	let splat_job = daemon.rpc(method, payload).await?;
	// This request answers when the proxy is ready, so the kill cuts it off.
	let encoding = tokio::spawn({
		let (client, (method, payload)) = (daemon.client.clone(), proxy_request());
		async move { rpc(&client, Some(library), method, payload).await }
	});
	let everywhere = [root.join("data"), root.join("tmp"), media.clone()];
	let everywhere: Vec<&Path> = everywhere.iter().map(PathBuf::as_path).collect();
	eventually("the splat and proxy are half written", async || {
		partial_files(&everywhere).len() == 2
	})
	.await;
	let unfinished = partial_files(&everywhere);

	// With only one worker the held splat cannot yield its slot to the decoder.
	if std::thread::available_parallelism()?.get() < 4 {
		daemon.kill();
		daemon = Daemon::start(root, &tools).await?;
		daemon.library = Some(library);
	}
	let pixels = std::fs::read(&photo)?;
	std::fs::remove_file(&photo)?;
	assert!(Command::new("mkfifo").arg(&photo).status()?.success());
	let pipe = std::fs::OpenOptions::new()
		.read(true)
		.write(true)
		.open(&photo)?;
	let (method, payload) = thumbnail_request();
	let thumbnail_job = daemon.rpc(method, payload).await?;
	eventually("the decoder is reading the pipe", async || {
		holds_open(&daemon, &photo)
	})
	.await;
	for path in [&splat, &proxy, &thumbnail] {
		assert!(!path.exists(), "{} is visible", path.display());
	}

	daemon.kill();
	tools.hold(false);
	drop(pipe);
	assert!(encoding.await?.is_err());
	std::fs::remove_file(&photo)?;
	std::fs::write(&photo, pixels)?;
	assert_eq!((tools.runs("sharp"), tools.runs("ffmpeg")), (1, 1));
	for path in [&splat, &proxy, &thumbnail] {
		assert!(!path.exists(), "{} is visible", path.display());
	}

	let mut daemon = Daemon::start(root, &tools).await?;
	daemon.library = Some(library);
	for path in &unfinished {
		assert!(!path.exists(), "{} is still there", path.display());
	}

	// The interrupted jobs go on at the same time as two new requests for each file.
	let interrupted = jobs(&daemon, &["paused"]).await?;
	// Content IDs can be ready before the indexer finishes. Only that job may also be paused.
	let mut media_jobs: Vec<_> = interrupted
		.iter()
		.filter(|job| job["id"] != indexer)
		.map(|job| (job["name"].as_str().unwrap(), &job["id"]))
		.collect();
	media_jobs.sort_unstable_by_key(|&(name, _)| name);
	assert_eq!(
		media_jobs,
		[
			("gaussian_splat", &splat_job["job_id"]),
			("thumbnail_generation", &thumbnail_job["id"]),
		]
	);
	for job in &interrupted {
		let reply = daemon
			.rpc("action:jobs.resume.input", json!({ "job_id": job["id"] }))
			.await?;
		assert_eq!(reply["success"], true, "could not resume {job}");
	}
	let send = async |(method, payload)| daemon.rpc(method, payload).await;
	let (a, b, c, d, e, f) = tokio::join!(
		send(splat_request()),
		send(splat_request()),
		send(proxy_request()),
		send(proxy_request()),
		send(thumbnail_request()),
		send(thumbnail_request()),
	);
	for reply in [a, b, c, d, e, f] {
		reply?;
	}
	eventually("every job ended", async || {
		jobs(&daemon, &["queued", "running", "paused"])
			.await
			.unwrap()
			.is_empty()
	})
	.await;
	let failed = jobs(&daemon, &["failed"]).await?;
	assert!(failed.is_empty(), "{failed:?}");

	assert!(is_whole(&splat));
	assert!(is_whole(&proxy));
	assert_eq!(image::open(&thumbnail)?.width(), 256);
	// One run was killed, and one made the file for the resumed job and both requests.
	assert_eq!((tools.runs("sharp"), tools.runs("ffmpeg")), (2, 2));
	for (file, kind) in [
		(&room, "gaussian_splat"),
		(&clip, "proxy"),
		(&photo_file, "thumb"),
	] {
		let file = daemon
			.rpc("query:files.by_id", json!({ "file_id": file.entry }))
			.await?;
		let rows: Vec<_> = file["sidecars"]
			.as_array()
			.unwrap()
			.iter()
			.filter(|row| row["kind"] == kind)
			.map(|row| (row["variant"].as_str().unwrap(), row["status"].clone()))
			.collect();
		assert_eq!(rows.len(), 1, "{kind}: {rows:?}");
		assert_eq!(rows[0].1, "ready", "{kind}: {rows:?}");
	}
	assert_eq!(partial_files(&everywhere), [] as [PathBuf; 0]);
	let sidecars = library_path.join("sidecars");
	assert_eq!(
		files_below(&[&sidecars.join(".generating")]),
		[] as [PathBuf; 0]
	);
	Ok(())
}
