use super::super::*;
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn app_for(endpoint: String) -> tauri::App<MockRuntime> {
	let mut context = mock_context(noop_assets());
	context.config_mut().plugins.0.insert(
		"updater".into(),
		serde_json::json!({
			"endpoints": [endpoint],
			"dangerousInsecureTransportProtocol": true,
			"pubkey": "fixture"
		}),
	);
	mock_builder()
		.plugin(
			tauri_plugin_updater::Builder::new()
				.target("fixture")
				.build(),
		)
		.build(context)
		.unwrap()
}

async fn endpoint(status: &str, body: &str) -> (String, tokio::task::JoinHandle<()>) {
	endpoint_at("/latest.json", status, body).await
}

async fn endpoint_at(
	path: &str,
	status: &str,
	body: &str,
) -> (String, tokio::task::JoinHandle<()>) {
	let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
	let url = format!("http://{}{path}", listener.local_addr().unwrap());
	let request_line = format!("GET {path} HTTP/1.1\r\n");
	let response = format!(
		"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
		body.len()
	);
	let serve = tokio::spawn(async move {
		let (mut stream, _) = listener.accept().await.unwrap();
		let mut request = Vec::new();
		loop {
			let mut chunk = [0; 1024];
			let read = stream.read(&mut chunk).await.unwrap();
			assert!(read > 0, "client closed before sending headers");
			request.extend_from_slice(&chunk[..read]);
			if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
				break;
			}
		}
		assert!(request.starts_with(request_line.as_bytes()));
		stream.write_all(response.as_bytes()).await.unwrap();
	});
	(url, serve)
}

async fn check(
	status: &str,
	manifest: &str,
) -> Result<Option<tauri_plugin_updater::Update>, String> {
	let (url, mut server) = endpoint(status, manifest).await;
	let app = app_for(url);
	let result = tokio::time::timeout(std::time::Duration::from_secs(5), find_update(app.handle()))
		.await
		.expect("local updater check timed out");
	tokio::time::timeout(std::time::Duration::from_secs(2), &mut server)
		.await
		.expect("updater never contacted the test endpoint")
		.unwrap();
	result
}

#[tokio::test]
async fn updater_checks_a_fixture_manifest_and_reports_the_release() {
	let update = check(
		"200 OK",
		r#"{"version":"99.0.0","notes":"Fixture release","pub_date":"2026-11-19T12:00:00Z","platforms":{"fixture":{"signature":"fixture","url":"https://example.invalid/download"}}}"#,
	)
	.await
	.unwrap()
	.unwrap();
	assert_eq!(update.version, "99.0.0");
	assert_eq!(update.body.as_deref(), Some("Fixture release"));
	assert!(update.date.is_some());
}

#[tokio::test]
async fn updater_preserves_no_release_and_reports_invalid_manifests() {
	assert!(check("204 No Content", "").await.unwrap().is_none());
	let result = check("200 OK", "{invalid").await;
	assert!(result.is_err());
}

#[test]
fn updater_info_reports_current_version_and_channel() {
	let app = mock_builder().build(mock_context(noop_assets())).unwrap();
	let info = updater_info(app.handle().clone());
	assert_eq!(info.current_version, app.package_info().version.to_string());
	assert_eq!(info.channel, channel());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn updater_commands_respect_the_appimage_boundary() {
	use std::time::Duration;

	const FIXTURE: &str = "WINGDRIVE_TEST_UPDATER_CHANNEL";
	const NO_UPDATE: &str = "WingDrive is up to date";
	match std::env::var(FIXTURE).as_deref() {
		Ok("package") => {
			// Package-manager copies learn about new releases but never install them.
			let (url, _response) = endpoint(
				"200 OK",
				r#"{"version":"99.0.0","notes":"Fixture release","pub_date":"2026-11-19T12:00:00Z","platforms":{"fixture":{"signature":"fixture","url":"https://example.invalid/download"}}}"#,
			)
			.await;
			let app = app_for(url);
			let info = updater_info(app.handle().clone());
			assert_eq!(info.channel, UpdateChannel::PackageManager);
			assert_eq!(info.current_version, app.package_info().version.to_string());
			let update = check_for_update(app.handle().clone())
				.await
				.unwrap()
				.unwrap();
			assert_eq!(update.version, "99.0.0");
			assert_eq!(
				install_update(app.handle().clone()).await.unwrap_err(),
				"Updates come from your package manager"
			);
			spawn_startup_check(app.handle().clone(), true);
			assert!(STARTUP_CHECK_DONE.load(Ordering::SeqCst));
		}
		Ok("appimage") => {
			let (url, response) = endpoint(
				"200 OK",
				r#"{"version":"99.0.0","notes":"Fixture release","pub_date":"2026-11-19T12:00:00Z","platforms":{"fixture":{"signature":"fixture","url":"https://example.invalid/download"}}}"#,
			)
			.await;
			let app = app_for(url);
			assert_eq!(
				updater_info(app.handle().clone()).channel,
				UpdateChannel::SelfUpdate
			);
			spawn_startup_check(app.handle().clone(), false);
			assert!(!STARTUP_CHECK_DONE.load(Ordering::SeqCst));
			let update = tokio::time::timeout(
				Duration::from_secs(5),
				check_for_update(app.handle().clone()),
			)
			.await
			.unwrap()
			.unwrap()
			.unwrap();
			assert_eq!(update.version, "99.0.0");
			assert_eq!(update.notes.as_deref(), Some("Fixture release"));
			assert!(update.date.is_some());
			response.await.unwrap();

			let (url, response) = endpoint("204 No Content", "").await;
			let app = app_for(url);
			assert_eq!(
				tokio::time::timeout(Duration::from_secs(5), install_update(app.handle().clone()))
					.await
					.unwrap()
					.unwrap_err(),
				NO_UPDATE
			);
			response.await.unwrap();

			let installed = std::path::PathBuf::from(std::env::var_os("APPIMAGE").unwrap());
			let original = std::fs::read(&installed).unwrap();
			let payload = "an unsigned test update";
			let (asset, served_asset) = endpoint_at("/WingDrive.AppImage", "200 OK", payload).await;
			let manifest = serde_json::json!({
				"version": "99.0.0",
				"platforms": { "fixture": { "signature": "invalid", "url": asset } }
			});
			let (url, served_manifest) = endpoint("200 OK", &manifest.to_string()).await;
			let app = app_for(url);
			let progress = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
			{
				use tauri::Listener;
				let progress = progress.clone();
				app.listen(PROGRESS_EVENT, move |event| {
					let event: serde_json::Value = serde_json::from_str(event.payload()).unwrap();
					progress.lock().unwrap().push(event);
				});
			}
			assert!(tokio::time::timeout(
				Duration::from_secs(5),
				install_update(app.handle().clone())
			)
			.await
			.unwrap()
			.is_err());
			tokio::time::timeout(Duration::from_secs(2), served_manifest)
				.await
				.unwrap()
				.unwrap();
			tokio::time::timeout(Duration::from_secs(2), served_asset)
				.await
				.unwrap()
				.unwrap();
			assert_eq!(
				progress.lock().unwrap().last(),
				Some(&serde_json::json!({ "downloaded": payload.len(), "total": payload.len() }))
			);
			assert_eq!(std::fs::read(installed).unwrap(), original);
		}
		_ => {
			let dir = tempfile::tempdir().unwrap();
			let appimage = dir.path().join("WingDrive.AppImage");
			std::fs::write(&appimage, b"fixture").unwrap();
			for channel in ["package", "appimage"] {
				crate::test_support::run_child_test(
					"updates::tests::http::updater_commands_respect_the_appimage_boundary",
					|command| {
						command
							.env(FIXTURE, channel)
							.env("NO_PROXY", "127.0.0.1")
							.env_remove("APPIMAGE");
						if channel == "appimage" {
							command.env("APPIMAGE", &appimage);
						}
					},
				);
			}
		}
	}
}

/// Records `Notify` calls on a private session bus; `fail` refuses them.
#[cfg(target_os = "linux")]
#[derive(Clone, Default)]
struct FakeNotifications {
	summaries: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
	fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(target_os = "linux")]
#[zbus::interface(name = "org.freedesktop.Notifications")]
impl FakeNotifications {
	fn get_capabilities(&self) -> Vec<String> {
		vec!["body".to_string()]
	}

	#[allow(clippy::too_many_arguments)]
	fn notify(
		&self,
		_app_name: String,
		_replaces_id: u32,
		_app_icon: String,
		summary: String,
		body: String,
		_actions: Vec<String>,
		_hints: std::collections::HashMap<String, zbus::OwnedVariant>,
		_expire_timeout: i32,
	) -> zbus::fdo::Result<u32> {
		if self.fail.load(Ordering::SeqCst) {
			return Err(zbus::fdo::Error::Failed("notifications are off".into()));
		}
		let mut summaries = self.summaries.lock().unwrap();
		summaries.push((summary, body));
		Ok(summaries.len() as u32)
	}
}

/// The startup check in a child process whose session bus, data folder and channel the
/// parent sets: it announces each version once and stays quiet when nothing is new.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_startup_check_announces_each_release_once() {
	use std::time::Duration;

	use tauri::Manager;

	const FIXTURE: &str = "WINGDRIVE_TEST_UPDATER_ANNOUNCE";
	const RELEASE: &str = r#"{"version":"99.0.0","platforms":{"fixture":{"signature":"fixture","url":"https://example.invalid/download"}}}"#;
	if std::env::var_os(FIXTURE).is_none() {
		let Some(bus) = crate::test_support::PrivateBus::start() else {
			eprintln!("dbus-daemon unavailable; skipping");
			return;
		};
		let home = tempfile::tempdir().unwrap();
		crate::test_support::run_child_test(
			"updates::tests::http::the_startup_check_announces_each_release_once",
			|command| {
				command
					.env(FIXTURE, "1")
					.env("DBUS_SESSION_BUS_ADDRESS", bus.address())
					.env("HOME", home.path())
					.env("XDG_DATA_HOME", home.path().join("data"))
					.env("XDG_DATA_DIRS", home.path().join("data-dirs"))
					.env("NO_PROXY", "127.0.0.1")
					.env_remove("APPIMAGE");
			},
		);
		return;
	}

	let fake = FakeNotifications::default();
	let _server = zbus::connection::Builder::session()
		.serve_at("/org/freedesktop/Notifications", fake.clone())
		.name("org.freedesktop.Notifications")
		.build()
		.await
		.unwrap();
	let announced = || fake.summaries.lock().unwrap().clone();

	let (url, served) = endpoint("200 OK", RELEASE).await;
	let app = app_for(url);
	app.manage(Notifier::default());
	let notified = app.path().app_data_dir().unwrap().join(NOTIFIED_FILE);
	let check = spawn_startup_check_after(app.handle().clone(), true, Duration::ZERO)
		.expect("the first check runs");
	tokio::time::timeout(Duration::from_secs(10), check)
		.await
		.unwrap()
		.unwrap();
	served.await.unwrap();
	let summaries = announced();
	assert_eq!(summaries.len(), 1);
	assert_eq!(summaries[0].0, "WingDrive 99.0.0 is available");
	assert_eq!(
		summaries[0].1,
		notification_body(UpdateChannel::PackageManager)
	);
	assert_eq!(std::fs::read_to_string(&notified).unwrap(), "99.0.0");
	// One check per run.
	assert!(spawn_startup_check_after(app.handle().clone(), true, Duration::ZERO).is_none());

	// The same version again, no release, a broken manifest: nothing new is shown.
	for (status, body) in [("200 OK", RELEASE), ("204 No Content", ""), ("200 OK", "{")] {
		let (url, served) = endpoint(status, body).await;
		let app = app_for(url);
		app.manage(Notifier::default());
		announce_update(app.handle()).await;
		served.await.unwrap();
	}
	assert_eq!(announced().len(), 1);

	// A refused notification is offered again on the next start.
	fake.fail.store(true, Ordering::SeqCst);
	let newer = RELEASE.replace("99.0.0", "99.1.0");
	let (url, served) = endpoint("200 OK", &newer).await;
	let app = app_for(url);
	app.manage(Notifier::default());
	announce_update(app.handle()).await;
	served.await.unwrap();
	assert_eq!(std::fs::read_to_string(&notified).unwrap(), "99.0.0");

	// Without a notifier the check still runs and records nothing.
	fake.fail.store(false, Ordering::SeqCst);
	let (url, served) = endpoint("200 OK", &newer).await;
	announce_update(app_for(url).handle()).await;
	served.await.unwrap();
	assert_eq!(announced().len(), 1);
	assert_eq!(std::fs::read_to_string(&notified).unwrap(), "99.0.0");
}
