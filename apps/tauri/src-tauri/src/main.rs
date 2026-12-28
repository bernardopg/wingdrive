// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod admin;
mod appearance;
mod background;
mod clipboard;
mod drag;
#[cfg(target_os = "linux")]
mod file_chooser;
mod file_drag;
mod file_opening;
#[cfg(target_os = "linux")]
mod filemanager1;
mod files;
#[cfg(target_os = "linux")]
mod gvfs;
mod keybinds;
mod launch;
mod nearby;
#[cfg(target_os = "linux")]
mod network_discovery;
// Off Windows only the tests use it.
#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod scheduled_task;
// The Notify and portal builders serve only the Linux sender; Windows sends a toast.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod notifications;
mod server;
mod terminal;
#[cfg(all(test, target_os = "linux"))]
#[path = "main/tests/support.rs"]
mod test_support;
mod updates;
mod windows;

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::menu::MenuItem;
use tauri::Emitter;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::ShortcutState;
use tokio::sync::oneshot;
use tokio::sync::RwLock;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
#[cfg(target_os = "linux")]
use wing_tauri_core::systemd_exec_argument;

/// Default event subscription list - mirrors `DEFAULT_EVENT_SUBSCRIPTION` in
/// packages/ts-client/src/event-filter.ts, which a test keeps in step.
/// Excludes the noisy LogMessage and IndexingProgress events.
fn get_default_event_subscription() -> Vec<&'static str> {
	vec![
		// Core lifecycle
		"CoreStarted",
		"CoreShutdown",
		// Library events
		"LibraryCreated",
		"LibraryOpened",
		"LibraryClosed",
		"LibraryDeleted",
		"LibraryStatisticsUpdated",
		// Entry events
		"EntryCreated",
		"EntryModified",
		"EntryDeleted",
		"EntryMoved",
		// Raw filesystem changes
		"FsRawChange",
		// Volume events
		"VolumeAdded",
		"VolumeRemoved",
		"VolumeUpdated",
		"VolumeSpeedTested",
		"VolumeMountChanged",
		"VolumeError",
		// Job lifecycle
		"JobQueued",
		"SearchResultsReady",
		"JobStarted",
		"JobProgress",
		"JobCompleted",
		"JobFailed",
		"JobCancelled",
		"JobPaused",
		"JobResumed",
		// Indexing lifecycle (no progress spam)
		"IndexingStarted",
		"IndexingCompleted",
		"IndexingFailed",
		// Device events
		"DeviceConnected",
		"DeviceDisconnected",
		// Resource events
		"ResourceChanged",
		"ResourceChangedBatch",
		"ResourceDeleted",
		// Legacy compatibility
		"LocationAdded",
		"LocationRemoved",
		"FilesIndexed",
		"ThumbnailsGenerated",
		"FileOperationCompleted",
		"FilesModified",
		// Wingdrop offers and their outcome
		"WingdropOffered",
		"WingdropUpdated",
		"WingdropSendUpdated",
		"WingdropTrustChanged",
		"WingdropHistoryCleared",
		// Which devices are paired, and whether both sides know it
		"PairedDevicesChanged",
	]
}

/// Daemon state - tracks if we started it or connected to existing one
struct DaemonState {
	started_by_us: bool,
	socket_addr: String,
	/// Effective directory for this daemon instance.
	data_dir: PathBuf,
	/// Root passed to `wing-daemon --data-dir`; named instances derive their own child directory.
	base_data_dir: PathBuf,
	instance: Option<String>,
	server_url: Option<String>,
	/// Per-session token guarding the local file streaming endpoint
	server_token: Option<String>,
	#[allow(dead_code)]
	server_shutdown: Option<tokio::sync::mpsc::Sender<()>>,
	daemon_process: Option<std::sync::Arc<tokio::sync::Mutex<Option<std::process::Child>>>>,
	/// How a daemon this app started stopped before it answered. The process is gone by
	/// then, so the "Daemon Did Not Start" screen has no other way to learn it.
	startup_exit: Option<DaemonExit>,
	/// Whether the daemon at `socket_addr` was found to serve `data_dir`. Until then a daemon
	/// that answers there may belong to another installation.
	identified: std::sync::atomic::AtomicBool,
}

impl DaemonState {
	/// Uses the daemon at `socket_addr` from now on.
	fn use_address(&mut self, socket_addr: &str) {
		self.socket_addr = socket_addr.to_string();
		*self.identified.get_mut() = false;
	}
}

/// How a daemon process ended: with an exit code, or on Unix by a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DaemonExit {
	code: Option<i32>,
	signal: Option<i32>,
}

impl From<std::process::ExitStatus> for DaemonExit {
	fn from(status: std::process::ExitStatus) -> Self {
		#[cfg(unix)]
		let signal = std::os::unix::process::ExitStatusExt::signal(&status);
		#[cfg(not(unix))]
		let signal = None;
		Self {
			code: status.code(),
			signal,
		}
	}
}

/// Why a daemon this app started is not running.
#[derive(Debug)]
struct DaemonStartError {
	message: String,
	/// How a daemon that stopped during startup ended.
	exit: Option<DaemonExit>,
}

impl DaemonStartError {
	fn new(message: impl Into<String>) -> Self {
		Self {
			message: message.into(),
			exit: None,
		}
	}
}

impl std::fmt::Display for DaemonStartError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.message)
	}
}

impl From<DaemonStartError> for String {
	fn from(error: DaemonStartError) -> Self {
		error.message
	}
}

const DATA_DIR_ENV: &str = "WINGDRIVE_DATA_DIR";
const INSTANCE_ENV: &str = "WINGDRIVE_INSTANCE";

/// Where the daemon that runs without an instance name listens.
const DEFAULT_DAEMON_ADDRESS: &str = "127.0.0.1:6969";

/// Where this app's daemon listens when a daemon of another installation holds
/// `DEFAULT_DAEMON_ADDRESS`. The list is fixed so the next launch finds a daemon left there.
/// Named instances use the ports from 6970 up (`wing-daemon-address`).
const FALLBACK_DAEMON_ADDRESSES: &[&str] = &["127.0.0.1:6968", "127.0.0.1:6967", "127.0.0.1:6966"];

struct DaemonRuntimeConfig {
	base_data_dir: PathBuf,
	data_dir: PathBuf,
	socket_addr: String,
	instance: Option<String>,
}

fn validate_instance_name(instance: &str) -> Result<(), String> {
	if instance.is_empty() {
		return Err("WINGDRIVE_INSTANCE cannot be empty".to_string());
	}
	if instance.len() > 64 {
		return Err("WINGDRIVE_INSTANCE is too long (max 64 characters)".to_string());
	}
	if !instance
		.chars()
		.all(|character| character.is_alphanumeric() || character == '-' || character == '_')
	{
		return Err(
			"WINGDRIVE_INSTANCE may contain only letters, numbers, hyphens, and underscores"
				.to_string(),
		);
	}
	Ok(())
}

fn daemon_runtime_config() -> Result<DaemonRuntimeConfig, String> {
	daemon_runtime_config_from_env(
		std::env::var_os(DATA_DIR_ENV),
		std::env::var(INSTANCE_ENV).ok(),
	)
}

/// Builds the configuration from the values of `WINGDRIVE_DATA_DIR` and
/// `WINGDRIVE_INSTANCE`, so tests need not change the process environment.
fn daemon_runtime_config_from_env(
	data_dir: Option<std::ffi::OsString>,
	instance: Option<String>,
) -> Result<DaemonRuntimeConfig, String> {
	let base_data_dir = match data_dir {
		Some(value) if !value.is_empty() => PathBuf::from(value),
		Some(_) => return Err(format!("{DATA_DIR_ENV} cannot be empty")),
		None => wing_tauri_core::default_data_dir()
			.map_err(|error| format!("Failed to resolve data directory: {error}"))?,
	};

	daemon_runtime_config_for(base_data_dir, instance)
}

fn daemon_runtime_config_for(
	base_data_dir: PathBuf,
	instance: Option<String>,
) -> Result<DaemonRuntimeConfig, String> {
	if let Some(instance) = instance.as_deref() {
		validate_instance_name(instance)?;
	}

	let data_dir = wing_daemon_address::instance_data_dir(&base_data_dir, instance.as_deref());
	// The daemon of a named instance can take another port; its record tells which.
	let socket_addr = match instance.as_deref() {
		Some(instance) => {
			format!(
				"127.0.0.1:{}",
				wing_daemon_address::preferred_port(instance)
			)
		}
		None => DEFAULT_DAEMON_ADDRESS.to_string(),
	};

	Ok(DaemonRuntimeConfig {
		base_data_dir,
		data_dir,
		socket_addr,
		instance,
	})
}

#[cfg(test)]
mod daemon_runtime_config_tests {
	use super::*;

	#[test]
	fn named_instance_uses_its_own_directory_and_port() {
		let config = daemon_runtime_config_for(
			PathBuf::from("/tmp/wingdrive-dev"),
			Some("desktop-dev".to_string()),
		)
		.expect("valid runtime configuration");

		assert_eq!(
			config.data_dir,
			PathBuf::from("/tmp/wingdrive-dev/instances/desktop-dev")
		);
		assert_eq!(config.socket_addr, "127.0.0.1:7096");
	}

	#[test]
	fn invalid_instance_is_rejected() {
		let result = daemon_runtime_config_for(
			PathBuf::from("/tmp/wingdrive-dev"),
			Some("../production".to_string()),
		);

		assert!(matches!(result, Err(error) if error.contains("letters, numbers")));
	}
}

/// Daemon connection pool - maintains ONE persistent connection for all subscriptions
/// Multiplexes Subscribe/Unsubscribe messages over a single TCP connection
#[allow(dead_code)]
struct DaemonConnectionPool {
	socket_addr: std::sync::RwLock<String>,
	writer: Arc<tokio::sync::Mutex<Option<tokio::net::tcp::OwnedWriteHalf>>>,
	subscriptions: Arc<RwLock<HashMap<u64, ()>>>,
	counter: std::sync::atomic::AtomicU64,
	initialized: Arc<tokio::sync::Mutex<bool>>,
}

#[allow(dead_code)]
impl DaemonConnectionPool {
	fn new(socket_addr: String) -> Self {
		Self {
			socket_addr: std::sync::RwLock::new(socket_addr),
			writer: Arc::new(tokio::sync::Mutex::new(None)),
			subscriptions: Arc::new(RwLock::new(HashMap::new())),
			counter: std::sync::atomic::AtomicU64::new(0),
			initialized: Arc::new(tokio::sync::Mutex::new(false)),
		}
	}

	fn address(&self) -> String {
		self.socket_addr
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	fn set_address(&self, socket_addr: &str) {
		*self
			.socket_addr
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = socket_addr.to_string();
	}

	async fn reset(&self) {
		let mut initialized = self.initialized.lock().await;
		*initialized = false;
		*self.writer.lock().await = None;
		self.subscriptions.write().await.clear();
		tracing::info!("Connection pool reset");
	}

	async fn ensure_connected<R: Runtime>(&self, app: &AppHandle<R>) -> Result<(), String> {
		let mut initialized = self.initialized.lock().await;

		if *initialized {
			return Ok(());
		}

		tracing::info!("Initializing persistent daemon connection");

		use tokio::io::{AsyncBufReadExt, BufReader};
		use tokio::net::TcpStream;

		let stream = TcpStream::connect(self.address())
			.await
			.map_err(|e| format!("Failed to connect to daemon: {}", e))?;

		let (reader, writer) = stream.into_split();

		*self.writer.lock().await = Some(writer);

		// Emit connection event
		let _ = app.emit("daemon-connected", ());

		// Spawn persistent reader task that broadcasts to all listeners
		let app_clone = app.clone();
		tokio::spawn(async move {
			let mut reader = BufReader::new(reader);
			let mut buffer = String::new();

			loop {
				buffer.clear();
				match reader.read_line(&mut buffer).await {
					Ok(0) => {
						tracing::warn!("Daemon connection closed");
						let _ = app_clone.emit("daemon-disconnected", ());
						break;
					}
					Ok(_) => {
						let line = buffer.trim();
						if line.is_empty() {
							continue;
						}

						match serde_json::from_str::<serde_json::Value>(line) {
							Ok(response) => {
								if let Some(event) = response.get("Event") {
									// Broadcast to all frontend listeners
									let _ = app_clone.emit("core-event", event);
								}
							}
							Err(e) => {
								tracing::error!("Failed to parse event: {}", e);
							}
						}
					}
					Err(e) => {
						tracing::error!("Failed to read from daemon: {}", e);
						let _ = app_clone.emit("daemon-disconnected", ());
						break;
					}
				}
			}

			tracing::warn!("Daemon connection reader ended");
		});

		*initialized = true;
		tracing::info!("Persistent daemon connection ready");
		Ok(())
	}

	fn next_id(&self) -> u64 {
		self.counter
			.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
	}

	async fn subscribe(
		&self,
		subscription_id: u64,
		event_types: Vec<String>,
		filter: Option<serde_json::Value>,
	) -> Result<(), String> {
		use tokio::io::AsyncWriteExt;

		let mut writer_guard = self.writer.lock().await;
		let writer = writer_guard.as_mut().ok_or("Connection not initialized")?;

		let subscribe_request = json!({
			"Subscribe": {
				"event_types": event_types,
				"filter": filter
			}
		});

		let request_line = format!("{}\n", serde_json::to_string(&subscribe_request).unwrap());
		writer
			.write_all(request_line.as_bytes())
			.await
			.map_err(|e| format!("Failed to send Subscribe: {}", e))?;

		self.subscriptions.write().await.insert(subscription_id, ());

		let total = self.subscriptions.read().await.len();
		tracing::info!(
			subscription_id = subscription_id,
			total_subscriptions = total,
			"Subscribe sent over persistent connection"
		);

		Ok(())
	}

	async fn unsubscribe(&self, subscription_id: u64) -> Result<(), String> {
		use tokio::io::AsyncWriteExt;

		if self
			.subscriptions
			.write()
			.await
			.remove(&subscription_id)
			.is_none()
		{
			return Err(format!("Subscription {} not found", subscription_id));
		}

		let mut writer_guard = self.writer.lock().await;
		let writer = writer_guard.as_mut().ok_or("Connection not initialized")?;

		let unsubscribe_request = json!("Unsubscribe");
		let request_line = format!("{}\n", serde_json::to_string(&unsubscribe_request).unwrap());

		writer
			.write_all(request_line.as_bytes())
			.await
			.map_err(|e| format!("Failed to send Unsubscribe: {}", e))?;

		let remaining = self.subscriptions.read().await.len();
		tracing::info!(
			subscription_id = subscription_id,
			remaining_subscriptions = remaining,
			"Unsubscribe sent over persistent connection"
		);

		Ok(())
	}
}

/// Manages active subscriptions and their cancellation channels.
///
/// Each subscription remembers the window that opened it, so closing or
/// reloading one window cancels only its own streams instead of silencing
/// every other window.
/// Subscription id -> (owning window label, cancellation sender).
type SubscriptionMap = Arc<RwLock<HashMap<u64, (String, oneshot::Sender<()>)>>>;

#[cfg(test)]
#[path = "subscription_test.rs"]
mod subscription_tests;

#[cfg(test)]
#[path = "main/tests/mod.rs"]
mod command_tests;

struct SubscriptionManager {
	subscriptions: SubscriptionMap,
	counter: std::sync::atomic::AtomicU64,
}

impl SubscriptionManager {
	fn new() -> Self {
		Self {
			subscriptions: Arc::new(RwLock::new(HashMap::new())),
			counter: std::sync::atomic::AtomicU64::new(0),
		}
	}

	fn next_id(&self) -> u64 {
		self.counter
			.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
	}

	async fn register(&self, subscription_id: u64, window: String, cancel_tx: oneshot::Sender<()>) {
		self.subscriptions
			.write()
			.await
			.insert(subscription_id, (window, cancel_tx));
	}

	async fn cancel(&self, subscription_id: u64) -> bool {
		if let Some((_, cancel_tx)) = self.subscriptions.write().await.remove(&subscription_id) {
			// Send cancellation signal (ignore if receiver is already dropped)
			let _ = cancel_tx.send(());
			true
		} else {
			false
		}
	}

	async fn cancel_window(&self, window: &str) -> usize {
		let mut subscriptions = self.subscriptions.write().await;
		let ids: Vec<u64> = subscriptions
			.iter()
			.filter(|(_, (label, _))| label == window)
			.map(|(id, _)| *id)
			.collect();
		for id in &ids {
			if let Some((_, cancel_tx)) = subscriptions.remove(id) {
				let _ = cancel_tx.send(());
			}
		}
		ids.len()
	}

	async fn get_active_count(&self) -> usize {
		self.subscriptions.read().await.len()
	}
}

/// App state - stores global application state shared across all windows
struct AppState {
	current_library_id: Arc<RwLock<Option<String>>>,
	selected_file_ids: Arc<RwLock<Vec<String>>>,
	connection_pool: Arc<DaemonConnectionPool>,
	subscription_manager: SubscriptionManager,
}

/// Daemon status for frontend
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DaemonStatusResponse {
	is_running: bool,
	socket_addr: String,
	server_url: Option<String>,
	/// Token for the local file and thumbnail endpoints
	server_token: Option<String>,
	started_by_us: bool,
	/// Exit code of a daemon this app started that has already stopped. On Windows,
	/// `0xC0000135` (-1073741515) means a DLL it needs is missing and it stopped before
	/// writing a log line.
	exit_code: Option<i32>,
	/// Signal that ended a daemon this app started, which then has no exit code. Unix only.
	exit_signal: Option<i32>,
	/// Folder holding the daemon's log files.
	logs_folder: PathBuf,
}

/// Menu item state from frontend
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MenuItemState {
	id: String,
	enabled: bool,
}

/// Menu state - stores references to menu items for dynamic updates
struct MenuState<R: Runtime = tauri::Wry> {
	items: Arc<RwLock<HashMap<String, MenuItem<R>>>>,
}

/// Called from frontend when app is ready to be shown
#[tauri::command]
fn app_ready<R: Runtime>(
	window: tauri::Window<R>,
	start_hidden: tauri::State<'_, launch::StartHidden>,
	desktop_settings: tauri::State<'_, background::DesktopSettingsState>,
) {
	// A login entry written before "Keep running in the background" was turned off may still
	// pass --hidden; without the tray the window must show.
	if window.label() == "main"
		&& start_hidden.consume()
		&& desktop_settings.get().keep_in_background
	{
		return;
	}
	window.show().ok();
	window.set_focus().ok();
}

/// Get the daemon socket address for the frontend to connect
#[tauri::command]
async fn get_daemon_socket(
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<String, String> {
	let state = state.read().await;
	Ok(state.socket_addr.clone())
}

/// Get the HTTP server URL for serving files/sidecars
#[tauri::command]
async fn get_server_url(
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<String, String> {
	let state = state.read().await;
	state
		.server_url
		.clone()
		.ok_or_else(|| "Server not started".to_string())
}

/// Builds a loopback URL that streams a local file to the webview.
///
/// Media elements cannot use the asset protocol on Linux: playback is handled
/// by GStreamer, which fetches the URI itself and has no knowledge of the
/// webview's custom scheme handler. The local HTTP server serves the bytes with
/// range support instead, which also makes seeking work.
#[tauri::command]
async fn get_file_stream_url(
	path: String,
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<String, String> {
	let state = state.read().await;

	let server_url = state
		.server_url
		.clone()
		.ok_or_else(|| "Server not started".to_string())?;
	let token = state
		.server_token
		.clone()
		.ok_or_else(|| "Server token unavailable".to_string())?;

	let url = format!(
		"{}/file?path={}&token={}",
		server_url,
		percent_encode_query(&path),
		token
	);

	tracing::debug!(%url, "Built file stream URL");

	Ok(url)
}

/// Percent-encodes everything outside the unreserved set so paths with spaces,
/// `&`, `#` or non-ASCII characters survive the query string.
fn percent_encode_query(value: &str) -> String {
	let mut encoded = String::with_capacity(value.len());
	for byte in value.as_bytes() {
		match byte {
			b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
				encoded.push(*byte as char)
			}
			_ => encoded.push_str(&format!("%{:02X}", byte)),
		}
	}
	encoded
}

/// Script that publishes the server URL and library ID as window globals.
///
/// Both values are written as JSON string literals, so a quote or a newline in
/// either one cannot end the string and run as script.
fn globals_script(server_url: &str, library_id: &str) -> String {
	let quote = |value: &str| serde_json::Value::from(value).to_string();
	format!(
		"window.__WINGDRIVE_SERVER_URL__ = {}; window.__WINGDRIVE_LIBRARY_ID__ = {};",
		quote(server_url),
		quote(library_id)
	)
}

/// Set the current library ID in the window (legacy - injects into main window only)
#[tauri::command]
async fn set_library_id<R: Runtime>(
	app: AppHandle<R>,
	library_id: String,
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<(), String> {
	if let Some(window) = app.get_webview_window("main") {
		let server_url = {
			let state = state.read().await;
			state.server_url.clone()
		};

		if let Some(server_url) = server_url {
			let script = globals_script(&server_url, &library_id);
			window.eval(&script).map_err(|e| e.to_string())?;
			tracing::debug!("Injected library ID and server URL into window");
		}
	}
	Ok(())
}

/// Get the current library ID from app state (accessible by all windows)
#[tauri::command]
async fn get_current_library_id(app_state: tauri::State<'_, AppState>) -> Result<String, String> {
	let library_id = app_state.current_library_id.read().await;
	library_id
		.clone()
		.ok_or_else(|| "No library selected".to_string())
}

/// Set the current library ID in app state and emit to all windows
#[tauri::command]
async fn set_current_library_id<R: Runtime>(
	app: AppHandle<R>,
	library_id: String,
	app_state: tauri::State<'_, AppState>,
	daemon_state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<(), String> {
	// Update app state
	*app_state.current_library_id.write().await = Some(library_id.clone());

	tracing::debug!("Library ID updated to: {}", library_id);

	// Persist library ID to disk for next app launch
	let data_dir = {
		let state = daemon_state.read().await;
		state.data_dir.clone()
	};
	let library_id_file = data_dir.join("current_library_id.txt");
	if let Err(e) = tokio::fs::write(&library_id_file, &library_id).await {
		tracing::warn!("Failed to persist library ID to disk: {}", e);
	} else {
		tracing::debug!("Persisted library ID to: {:?}", library_id_file);
	}

	// Also inject into all current windows for backwards compatibility
	let server_url = {
		let state = daemon_state.read().await;
		state.server_url.clone()
	};

	if let Some(server_url) = server_url {
		let script = globals_script(&server_url, &library_id);

		// Inject into all windows
		for window in app.webview_windows().values() {
			if let Err(e) = window.eval(&script) {
				tracing::warn!(
					"Failed to inject globals into window {}: {}",
					window.label(),
					e
				);
			}
		}
	}

	// Emit library-changed event to all windows
	app.emit("library-changed", &library_id)
		.map_err(|e| format!("Failed to emit library-changed event: {}", e))?;

	tracing::debug!("Emitted library-changed event to all windows");

	Ok(())
}

/// Validate that the current library exists, reset state if it doesn't
async fn validate_and_reset_library_if_needed<R: Runtime>(
	app: AppHandle<R>,
	current_library_id_arc: &Arc<RwLock<Option<String>>>,
	daemon_state: &Arc<RwLock<DaemonState>>,
	data_dir: &std::path::Path,
) -> Result<(), String> {
	let current_library_id = {
		let library_id = current_library_id_arc.read().await;
		library_id.clone()
	};

	let Some(library_id) = current_library_id else {
		// No library selected, nothing to validate
		return Ok(());
	};

	// Query daemon for list of libraries
	let request = json!({
		"Query": {
			"method": "query:libraries.list",
			"library_id": null,
			"payload": {
				"include_stats": false
			}
		}
	});

	let socket_addr = {
		let state = daemon_state.read().await;
		state.socket_addr.clone()
	};

	// Use direct TCP communication (same as daemon_request but without Tauri State)
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpStream;

	let mut stream = TcpStream::connect(&socket_addr)
		.await
		.map_err(|e| format!("Failed to connect to daemon: {}", e))?;

	let request_line = serde_json::to_string(&request)
		.map_err(|e| format!("Failed to serialize request: {}", e))?;

	stream
		.write_all(format!("{}\n", request_line).as_bytes())
		.await
		.map_err(|e| format!("Failed to write request: {}", e))?;

	let mut reader = BufReader::new(stream);
	let mut response_line = String::new();

	reader
		.read_line(&mut response_line)
		.await
		.map_err(|e| format!("Failed to read response: {}", e))?;

	let response: serde_json::Value = serde_json::from_str(&response_line).map_err(|e| {
		format!(
			"Failed to parse response: {}. Raw: {}",
			e,
			response_line.trim()
		)
	})?;

	// Parse response to get library list
	let libraries: Vec<serde_json::Value> = response
		.get("JsonOk")
		.or_else(|| response.get("result"))
		.and_then(|r| r.as_array())
		.ok_or_else(|| {
			format!(
				"Invalid response format from libraries.list query. Raw: {}",
				response_line.trim()
			)
		})?
		.clone();

	// Check if current library ID exists in the list
	let library_exists = libraries.iter().any(|lib| {
		lib.get("id")
			.and_then(|id| id.as_str())
			.map(|id| id == library_id)
			.unwrap_or(false)
	});

	if !library_exists {
		tracing::warn!(
			"Current library {} no longer exists, resetting library state",
			library_id
		);

		// Clear library ID from app state
		*current_library_id_arc.write().await = None;

		// Remove persisted library ID file
		let library_id_file = data_dir.join("current_library_id.txt");
		if let Err(e) = tokio::fs::remove_file(&library_id_file).await {
			tracing::warn!("Failed to remove persisted library ID file: {}", e);
		} else {
			tracing::debug!("Removed persisted library ID file: {:?}", library_id_file);
		}

		// Emit library-changed event with empty string to indicate no library (frontend uses Platform abstraction)
		if let Err(e) = app.emit("library-changed", "") {
			tracing::warn!("Failed to emit library-changed event: {}", e);
		}
	}

	Ok(())
}

/// Get selected file IDs from app state
#[tauri::command]
async fn get_selected_file_ids(
	app_state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
	let file_ids = app_state.selected_file_ids.read().await;
	Ok(file_ids.clone())
}

/// Set selected file IDs in app state and emit to all windows
#[tauri::command]
async fn set_selected_file_ids<R: Runtime>(
	app: AppHandle<R>,
	file_ids: Vec<String>,
	app_state: tauri::State<'_, AppState>,
) -> Result<(), String> {
	// Update app state
	*app_state.selected_file_ids.write().await = file_ids.clone();

	tracing::debug!("Selected file IDs updated: {} files", file_ids.len());

	// Emit selected-files-changed event to all windows
	app.emit("selected-files-changed", &file_ids)
		.map_err(|e| format!("Failed to emit selected-files-changed event: {}", e))?;

	Ok(())
}

/// Proxy daemon requests from frontend
#[tauri::command]
async fn daemon_request(
	request: serde_json::Value,
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<serde_json::Value, String> {
	// Release the lock before the request: a reply can take as long as the daemon needs, and a
	// writer waiting behind a held read lock (a daemon restart) would stop every later request.
	let socket_addr = state.read().await.socket_addr.clone();

	// Requests can carry library passwords. Keep payloads out of diagnostics.

	// Connect to daemon via TCP
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpStream;

	let stream = TcpStream::connect(&socket_addr)
		.await
		.map_err(|e| format!("Failed to connect to daemon: {}", e))?;

	let (reader, mut writer) = stream.into_split();

	// Send request
	let request_line = serde_json::to_string(&request)
		.map_err(|e| format!("Failed to serialize request: {}", e))?;

	writer
		.write_all(format!("{}\n", request_line).as_bytes())
		.await
		.map_err(|e| format!("Failed to write request: {}", e))?;

	// Read response
	let mut buf_reader = BufReader::new(reader);
	let mut response_line = String::new();

	buf_reader
		.read_line(&mut response_line)
		.await
		.map_err(|e| format!("Failed to read response: {}", e))?;

	tracing::debug!(bytes = response_line.len(), "Received daemon response");

	// The daemon closes a connection it cannot take, for example at its connection limit.
	if response_line.trim().is_empty() {
		return Err("The daemon closed the connection without answering".to_string());
	}

	// Explicitly close the connection by dropping both halves
	drop(writer);
	drop(buf_reader);

	serde_json::from_str(&response_line).map_err(|e| {
		format!(
			"Failed to parse response: {}. Raw: {}",
			e,
			response_line.trim()
		)
	})
}

/// Subscribe to daemon events and forward them to the frontend
/// Returns a subscription ID that can be used to unsubscribe
#[tauri::command]
#[allow(non_snake_case)]
async fn subscribe_to_events<R: Runtime>(
	app: tauri::AppHandle<R>,
	window: tauri::WebviewWindow<R>,
	daemon_state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
	app_state: tauri::State<'_, AppState>,
	eventTypes: Option<Vec<String>>,
	filter: Option<serde_json::Value>,
	channel: Option<String>,
) -> Result<u64, String> {
	// A per-subscription channel delivered only to the calling window keeps
	// filters meaningful; the shared "core-event" name reached every listener
	// in every window.
	if let Some(name) = &channel {
		let valid = !name.is_empty()
			&& name
				.chars()
				.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '/' | ':' | '_'));
		if !valid {
			return Err(format!("Invalid event channel: {name}"));
		}
	}
	let window_label = window.label().to_string();
	let daemon_state = daemon_state.read().await;

	// Generate unique subscription ID
	let subscription_id = app_state.subscription_manager.next_id();

	tracing::info!(
		subscription_id = subscription_id,
		"Starting event subscription with filter: {:?}, eventTypes: {:?}",
		filter,
		eventTypes
	);

	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpStream;
	use tokio::sync::oneshot;

	let socket_addr = daemon_state.socket_addr.clone();

	// Create cancellation channel
	let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();

	// Register the cancellation sender
	app_state
		.subscription_manager
		.register(subscription_id, window_label.clone(), cancel_tx)
		.await;
	let subscriptions = app_state.subscription_manager.subscriptions.clone();

	// Spawn background task to listen for events
	tauri::async_runtime::spawn(async move {
		tracing::debug!(
			subscription_id = subscription_id,
			"Creating TCP connection for subscription"
		);
		// Tells the window its stream ended so the client can resubscribe, for
		// example after the daemon restarts. Cancellation by the window is quiet.
		let notify_closed = |reason: String| {
			let app = app.clone();
			let subscriptions = subscriptions.clone();
			let window_label = window_label.clone();
			let channel = channel.clone();
			async move {
				subscriptions.write().await.remove(&subscription_id);
				if let Some(channel) = channel {
					let _ =
						app.emit_to(window_label.as_str(), &format!("{channel}:closed"), reason);
				}
			}
		};

		let mut stream = match TcpStream::connect(&socket_addr).await {
			Ok(s) => s,
			Err(e) => {
				tracing::error!("Failed to connect for events: {}", e);
				notify_closed(format!("connect failed: {e}")).await;
				return;
			}
		};

		let (reader, mut writer) = stream.split();

		// Send subscription request
		// Frontend controls which events to subscribe to via eventTypes parameter
		// Falls back to default list if not provided (for backwards compatibility)
		let events = eventTypes.unwrap_or_else(|| {
			get_default_event_subscription()
				.iter()
				.map(|s| s.to_string())
				.collect()
		});

		let subscribe_request = json!({
			"Subscribe": {
				"event_types": events,
				"filter": filter
			}
		});

		let request_line = format!("{}\n", serde_json::to_string(&subscribe_request).unwrap());
		if let Err(e) = writer.write_all(request_line.as_bytes()).await {
			tracing::error!("Failed to send subscription: {}", e);
			notify_closed(format!("subscribe failed: {e}")).await;
			return;
		}

		tracing::info!(
			subscription_id = subscription_id,
			"Event subscription active"
		);

		// Listen for events and emit to frontend
		let mut reader = BufReader::new(reader);
		let mut buffer = String::new();
		let mut ended: Option<String> = None;

		loop {
			buffer.clear();

			tokio::select! {
				// Check for cancellation
				_ = &mut cancel_rx => {
					tracing::info!(subscription_id = subscription_id, "Subscription cancelled by frontend");
					break;
				}

				// Read events from daemon
				result = reader.read_line(&mut buffer) => {
					match result {
						Ok(0) => {
							tracing::warn!(subscription_id = subscription_id, "Event stream closed");
							ended = Some("event stream closed".to_string());
							break;
						}
						Ok(_) => {
							let line = buffer.trim();
							if line.is_empty() {
								continue;
							}

							match serde_json::from_str::<serde_json::Value>(line) {
								Ok(response) => {
									if let Some(event) = response.get("Event") {
										let emitted = match &channel {
											Some(channel) => app.emit_to(window_label.as_str(), channel, event),
											None => app.emit("core-event", event),
										};
										if let Err(e) = emitted {
											tracing::error!(subscription_id = subscription_id, "Failed to emit event: {}", e);
										}
									} else if response == "Subscribed" {
										// This command returned before the daemon was reached. A window
										// that lost its stream reads its data again when it is back.
										if let Some(channel) = &channel {
											let _ = app.emit_to(
												window_label.as_str(),
												&format!("{channel}:subscribed"),
												(),
											);
										}
									}
								}
								Err(e) => {
									tracing::error!(subscription_id = subscription_id, "Failed to parse event: {}. Raw: {}", e, line);
								}
							}
						}
						Err(e) => {
							tracing::error!(subscription_id = subscription_id, "Failed to read event: {}", e);
							ended = Some(format!("read failed: {e}"));
							break;
						}
					}
				}
			}
		}

		tracing::info!(
			subscription_id = subscription_id,
			"Event subscription ended, sending Unsubscribe"
		);

		// Send Unsubscribe request to daemon to clean up connection
		let unsubscribe_request = json!("Unsubscribe");
		let unsubscribe_line =
			format!("{}\n", serde_json::to_string(&unsubscribe_request).unwrap());
		if let Err(e) = writer.write_all(unsubscribe_line.as_bytes()).await {
			tracing::warn!(
				subscription_id = subscription_id,
				"Failed to send Unsubscribe: {}",
				e
			);
		} else {
			tracing::info!(
				subscription_id = subscription_id,
				"Unsubscribe sent successfully"
			);
		}

		// Shut down the write half and drop the stream to close the TCP
		// connection (the borrowed halves themselves own nothing)
		let _ = writer.shutdown().await;
		drop(reader);
		drop(stream);
		tracing::info!(subscription_id = subscription_id, "TCP connection closed");

		if let Some(reason) = ended {
			notify_closed(reason).await;
		}
	});

	Ok(subscription_id)
}

/// Unsubscribe from daemon events
#[tauri::command]
async fn unsubscribe_from_events(
	app_state: tauri::State<'_, AppState>,
	subscription_id: u64,
) -> Result<(), String> {
	let cancelled = app_state.subscription_manager.cancel(subscription_id).await;
	if cancelled {
		tracing::info!(
			subscription_id = subscription_id,
			"Unsubscribed successfully"
		);
		Ok(())
	} else {
		Err(format!("Subscription {} not found", subscription_id))
	}
}

/// Cancels the calling window's subscriptions (window reload or close).
#[tauri::command]
async fn cleanup_all_connections<R: Runtime>(
	window: tauri::WebviewWindow<R>,
	app_state: tauri::State<'_, AppState>,
) -> Result<(), String> {
	let count = app_state
		.subscription_manager
		.cancel_window(window.label())
		.await;
	tracing::info!(window = window.label(), "Cancelled {} subscriptions", count);
	Ok(())
}

/// Get active subscription count (for debugging)
#[tauri::command]
async fn get_active_subscriptions(app_state: tauri::State<'_, AppState>) -> Result<usize, String> {
	Ok(app_state.subscription_manager.get_active_count().await)
}

/// Update menu item states
#[tauri::command]
async fn update_menu_items<R: Runtime>(
	app: AppHandle<R>,
	items: Vec<MenuItemState>,
) -> Result<(), String> {
	if let Some(menu_state) = app.try_state::<MenuState<R>>() {
		let menu_items = menu_state.items.read().await;

		for item_state in items {
			if let Some(menu_item) = menu_items.get(&item_state.id) {
				menu_item.set_enabled(item_state.enabled).map_err(|e| {
					format!(
						"Failed to set menu item '{}' enabled state: {}",
						item_state.id, e
					)
				})?;
			}
		}

		Ok(())
	} else {
		Err("Menu state not initialized".to_string())
	}
}

/// Get daemon status
#[tauri::command]
async fn get_daemon_status<R: Runtime>(
	app: AppHandle<R>,
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<DaemonStatusResponse, String> {
	let mut is_running = is_own_daemon_running(&*state.read().await).await;
	if !is_running {
		// It can have come back on another port, when somebody took the old one meanwhile.
		let moved = {
			let state = state.read().await;
			own_daemon_address(&state.socket_addr, &state.data_dir).await
		};
		if let Some(address) = moved {
			use_daemon_address(&app, &state, &address).await;
			is_running = true;
		}
	}
	let daemon_state = state.read().await;
	let exit = if is_running {
		None
	} else {
		match &daemon_state.daemon_process {
			Some(process) => exit_of(process.lock().await.as_mut()),
			None => None,
		}
		.or(daemon_state.startup_exit)
	};

	Ok(DaemonStatusResponse {
		is_running,
		socket_addr: daemon_state.socket_addr.clone(),
		server_url: daemon_state.server_url.clone(),
		server_token: daemon_state.server_token.clone(),
		started_by_us: daemon_state.started_by_us,
		exit_code: exit.and_then(|exit| exit.code),
		exit_signal: exit.and_then(|exit| exit.signal),
		logs_folder: background::logs_folder_in(&daemon_state.data_dir),
	})
}

/// How a daemon child that has stopped ended, without waiting for one still running.
fn exit_of(child: Option<&mut std::process::Child>) -> Option<DaemonExit> {
	child?.try_wait().ok().flatten().map(DaemonExit::from)
}

/// Opens the daemon's log folder in the system file manager.
#[tauri::command]
async fn open_daemon_logs_folder(
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<(), String> {
	let folder = background::logs_folder_in(&state.read().await.data_dir);
	tauri::async_runtime::spawn_blocking(move || {
		// The daemon creates it on its first start; an empty folder still opens.
		std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
		match crate::file_opening::open_default(&folder) {
			Ok(::file_opening::OpenResult::Success) => Ok(()),
			result => Err(format!("Could not open {}: {result:?}", folder.display())),
		}
	})
	.await
	.map_err(|error| error.to_string())?
}

/// Start daemon as a background process
#[tauri::command]
async fn start_daemon_process<R: Runtime>(
	app: tauri::AppHandle<R>,
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<(), String> {
	let (primary, data_dir, instance) = {
		let state = state.read().await;
		(
			state.socket_addr.clone(),
			state.data_dir.clone(),
			state.instance.clone(),
		)
	};
	let fallbacks = fallback_addresses(instance.as_deref());

	// Check if already running
	let located = locate_daemon(&primary, fallbacks, instance.as_deref(), &data_dir).await;
	let socket_addr = match located {
		DaemonAddress::Running(address) => {
			use_daemon_address(&app, &state, &address).await;
			return Err("Daemon is already running".to_string());
		}
		// One that this app started and that hangs is replaced below.
		DaemonAddress::Starting(address) if state.read().await.daemon_process.is_none() => {
			use_daemon_address(&app, &state, &address).await;
			return Err("Daemon is still starting".to_string());
		}
		DaemonAddress::Starting(address) | DaemonAddress::Free(address) => address,
		DaemonAddress::Blocked => return Err(blocked_message(&primary)),
	};

	// A daemon we started that crashed stays a zombie until it is waited on,
	// and its PID still owns the library lock, so the new daemon would open
	// with no libraries. Reap it before starting a replacement.
	let previous = state.write().await.daemon_process.take();
	if let Some(process_arc) = previous {
		if let Some(mut child) = process_arc.lock().await.take() {
			terminate_daemon(&mut child, &primary);
		}
	}

	// Emit starting event
	let _ = app.emit("daemon-starting", ());

	// Start the daemon
	let base_data_dir = state.read().await.base_data_dir.clone();
	let started = start_daemon(&base_data_dir, instance.as_deref(), &socket_addr).await;
	let (child, socket_addr) = match started {
		Ok(started) => started,
		Err(error) => {
			state.write().await.startup_exit = error.exit;
			return Err(error.into());
		}
	};
	use_daemon_address(&app, &state, &socket_addr).await;

	// Store the process handle
	let mut daemon_state = state.write().await;
	daemon_state.startup_exit = None;
	daemon_state.started_by_us = true;
	daemon_state.daemon_process = Some(std::sync::Arc::new(tokio::sync::Mutex::new(Some(child))));
	let _ = app.emit("daemon-connected", ());

	Ok(())
}

/// Stop daemon process (only if we started it)
#[tauri::command]
async fn stop_daemon_process(
	state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
) -> Result<(), String> {
	let mut daemon_state = state.write().await;

	if !daemon_state.started_by_us {
		return Err("Cannot stop daemon we didn't start".to_string());
	}

	if let Some(process_arc) = daemon_state.daemon_process.take() {
		let mut process_lock = process_arc.lock().await;
		if let Some(mut child) = process_lock.take() {
			terminate_daemon(&mut child, &daemon_state.socket_addr);
		}
	}

	daemon_state.started_by_us = false;
	Ok(())
}

/// Check if daemon is installed as a service (LaunchAgent on macOS, systemd on Linux)
#[tauri::command]
async fn check_daemon_installed() -> Result<bool, String> {
	#[cfg(target_os = "macos")]
	{
		let home =
			std::env::var("HOME").map_err(|_| "Could not determine home directory".to_string())?;
		let launch_agents = std::path::PathBuf::from(home).join("Library/LaunchAgents");
		Ok(
			["com.wingdrive.daemon.plist", "com.spacedrive.daemon.plist"]
				.iter()
				.any(|name| launch_agents.join(name).exists()),
		)
	}

	#[cfg(target_os = "linux")]
	{
		Ok(systemd_service_installed(&systemd_user_dir()?))
	}

	#[cfg(target_os = "windows")]
	{
		for task in [scheduled_task::TASK_NAME, "SpacedriveDaemon"] {
			let output = hide_console_window(&mut std::process::Command::new("schtasks"))
				.args(["/Query", "/TN", task, "/FO", "LIST"])
				.output()
				.map_err(|e| format!("Failed to query scheduled task: {}", e))?;
			if output.status.success() {
				return Ok(true);
			}
		}
		Ok(false)
	}

	#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
	{
		Ok(false)
	}
}

/// The login service always listens on the instance's own address, so it cannot run while the
/// daemon of another installation holds that address.
fn refuse_service_beside_another_daemon(state: &DaemonState) -> Result<(), String> {
	if FALLBACK_DAEMON_ADDRESSES.contains(&state.socket_addr.as_str()) {
		return Err(format!(
			"Another WingDrive installation uses {DEFAULT_DAEMON_ADDRESS}. Stop it or give it \
			 another port (WING_DAEMON_PORT) before installing the daemon as a service"
		));
	}
	Ok(())
}

/// Stops the daemon this app spawned so the service can start its own.
///
/// Both would otherwise compete for the same socket and library lock. Returns
/// the data directory and socket address the service's daemon will use.
async fn prepare_service_install<R: Runtime>(
	app: &AppHandle<R>,
	daemon_state: &Arc<RwLock<DaemonState>>,
) -> (PathBuf, String) {
	let (data_dir, socket_addr) = {
		let state = daemon_state.read().await;
		(state.data_dir.clone(), state.socket_addr.clone())
	};

	tracing::info!("Installing daemon as service");

	// Stop any existing daemon child process first
	{
		let mut state = daemon_state.write().await;
		if let Some(process_arc) = state.daemon_process.take() {
			tracing::info!("Stopping existing daemon child process");
			let mut process_lock = process_arc.lock().await;
			if let Some(mut child) = process_lock.take() {
				terminate_daemon(&mut child, &socket_addr);
			}
		}
	}

	// Emit starting event since installation starts the daemon
	let _ = app.emit("daemon-starting", ());
	tracing::info!("Emitted daemon-starting event");
	(data_dir, socket_addr)
}

/// Install daemon as a service (LaunchAgent on macOS, systemd on Linux)
#[tauri::command]
async fn install_daemon_service<R: Runtime>(
	app: AppHandle<R>,
	daemon_state: tauri::State<'_, Arc<RwLock<DaemonState>>>,
	app_state: tauri::State<'_, AppState>,
) -> Result<(), String> {
	refuse_service_beside_another_daemon(&*daemon_state.read().await)?;
	let (data_dir, socket_addr) = prepare_service_install(&app, &daemon_state).await;

	#[cfg(target_os = "macos")]
	{
		use std::io::Write;

		let home =
			std::env::var("HOME").map_err(|_| "Could not determine home directory".to_string())?;
		let launch_agents_dir = std::path::PathBuf::from(&home).join("Library/LaunchAgents");

		std::fs::create_dir_all(&launch_agents_dir)
			.map_err(|e| format!("Failed to create LaunchAgents directory: {}", e))?;

		let plist_path = launch_agents_dir.join("com.wingdrive.daemon.plist");
		tracing::info!("Creating plist at: {}", plist_path.display());

		let daemon_path = find_daemon_binary()?;

		let log_dir = data_dir.join("logs");
		std::fs::create_dir_all(&log_dir)
			.map_err(|e| format!("Failed to create logs directory: {}", e))?;

		let plist_content = format!(
			r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>com.wingdrive.daemon</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>--data-dir</string>
		<string>{}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>SoftResourceLimits</key>
	<dict>
		<key>NumberOfFiles</key>
		<integer>65536</integer>
	</dict>
	<key>StandardOutPath</key>
	<string>{}</string>
	<key>StandardErrorPath</key>
	<string>{}</string>
</dict>
</plist>"#,
			daemon_path.display(),
			data_dir.display(),
			log_dir.join("daemon.out.log").display(),
			log_dir.join("daemon.err.log").display()
		);

		let mut file = std::fs::File::create(&plist_path)
			.map_err(|e| format!("Failed to create plist file: {}", e))?;
		file.write_all(plist_content.as_bytes())
			.map_err(|e| format!("Failed to write plist file: {}", e))?;

		// Unload any existing service first
		tracing::info!("Unloading any existing service");
		let _ = std::process::Command::new("launchctl")
			.args(["unload", plist_path.to_str().unwrap()])
			.output();

		// Load the service (this starts the daemon)
		tracing::info!("Loading service with launchctl");
		let output = std::process::Command::new("launchctl")
			.args(["load", plist_path.to_str().unwrap()])
			.output()
			.map_err(|e| format!("Failed to load service: {}", e))?;

		tracing::info!(
			"launchctl load output: {:?}",
			String::from_utf8_lossy(&output.stdout)
		);
		if !output.status.success() {
			let stderr = String::from_utf8_lossy(&output.stderr);
			tracing::error!("launchctl load failed: {:?}", stderr);
			return Err(format!("Failed to load daemon service: {}", stderr));
		}

		reconnect_to_service_daemon(
			&app,
			&daemon_state,
			&app_state,
			&socket_addr,
			SERVICE_START_POLLS,
		)
		.await
	}

	#[cfg(target_os = "linux")]
	{
		let systemd_dir = systemd_user_dir()?;
		let daemon_path = find_daemon_binary()?;
		install_systemd_service(&systemd_dir, &daemon_path, &data_dir, run_systemctl)?;

		reconnect_to_service_daemon(
			&app,
			&daemon_state,
			&app_state,
			&socket_addr,
			SERVICE_START_POLLS,
		)
		.await
	}

	#[cfg(target_os = "windows")]
	{
		tracing::info!("Installing daemon as Windows scheduled task");

		// Stop any existing daemon child process first
		{
			let mut state = daemon_state.write().await;
			if let Some(process_arc) = state.daemon_process.take() {
				tracing::info!("Stopping existing daemon child process");
				let mut process_lock = process_arc.lock().await;
				if let Some(mut child) = process_lock.take() {
					terminate_daemon(&mut child, &socket_addr);
				}
			}
		}

		// Emit starting event since installation starts the daemon
		let _ = app.emit("daemon-starting", ());
		tracing::info!("Emitted daemon-starting event");

		let daemon_path = find_daemon_binary()?;

		// Delete existing task if it exists
		let _ = hide_console_window(&mut std::process::Command::new("schtasks"))
			.args(["/Delete", "/TN", scheduled_task::TASK_NAME, "/F"])
			.output();

		// The definition declares UTF-16, so it is written in UTF-16 (scheduled_task.rs).
		let user = scheduled_task::current_user()
			.ok_or("Could not tell which user to start the daemon for (USERNAME is not set)")?;
		let task_xml = scheduled_task::task_xml(&daemon_path, &data_dir, &user);
		let xml_path =
			std::env::temp_dir().join(format!("wingdrive-task-{}.xml", std::process::id()));
		std::fs::write(&xml_path, scheduled_task::task_file_bytes(&task_xml))
			.map_err(|e| format!("Failed to write task XML: {}", e))?;

		// Create the scheduled task
		let output = hide_console_window(&mut std::process::Command::new("schtasks"))
			.args(["/Create", "/TN", scheduled_task::TASK_NAME, "/XML"])
			.arg(&xml_path)
			.output()
			.map_err(|e| format!("Failed to create scheduled task: {}", e))?;

		// Clean up temp file
		let _ = std::fs::remove_file(&xml_path);

		if !output.status.success() {
			let stderr = String::from_utf8_lossy(&output.stderr);
			tracing::error!("schtasks create failed: {:?}", stderr);
			return Err(format!("Failed to create scheduled task: {}", stderr));
		}

		// Start the task
		let output = hide_console_window(&mut std::process::Command::new("schtasks"))
			.args(["/Run", "/TN", scheduled_task::TASK_NAME])
			.output()
			.map_err(|e| format!("Failed to start scheduled task: {}", e))?;

		if !output.status.success() {
			let stderr = String::from_utf8_lossy(&output.stderr);
			tracing::error!("schtasks run failed: {:?}", stderr);
			return Err(format!("Failed to start daemon task: {}", stderr));
		}

		reconnect_to_service_daemon(
			&app,
			&daemon_state,
			&app_state,
			&socket_addr,
			SERVICE_START_POLLS,
		)
		.await
	}

	#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
	{
		Err("Service installation not supported on this platform".to_string())
	}
}

/// Uninstall daemon service
#[tauri::command]
async fn uninstall_daemon_service() -> Result<(), String> {
	#[cfg(target_os = "macos")]
	{
		let home =
			std::env::var("HOME").map_err(|_| "Could not determine home directory".to_string())?;
		let launch_agents = std::path::PathBuf::from(home).join("Library/LaunchAgents");
		for name in ["com.wingdrive.daemon.plist", "com.spacedrive.daemon.plist"] {
			let plist_path = launch_agents.join(name);
			if plist_path.exists() {
				let _ = std::process::Command::new("launchctl")
					.args(["unload", plist_path.to_str().unwrap()])
					.output();
				std::fs::remove_file(&plist_path)
					.map_err(|e| format!("Failed to remove plist file: {}", e))?;
			}
		}

		Ok(())
	}

	#[cfg(target_os = "linux")]
	{
		uninstall_systemd_services(&systemd_user_dir()?, run_systemctl)
	}

	#[cfg(target_os = "windows")]
	{
		for task in [scheduled_task::TASK_NAME, "SpacedriveDaemon"] {
			let _ = hide_console_window(&mut std::process::Command::new("schtasks"))
				.args(["/End", "/TN", task])
				.output();
			let output = hide_console_window(&mut std::process::Command::new("schtasks"))
				.args(["/Delete", "/TN", task, "/F"])
				.output()
				.map_err(|e| format!("Failed to delete scheduled task: {}", e))?;
			if !output.status.success() {
				let stderr = String::from_utf8_lossy(&output.stderr);
				if !stderr.contains("cannot find") && !stderr.is_empty() {
					tracing::warn!("schtasks delete warning: {:?}", stderr);
				}
			}
		}

		Ok(())
	}

	#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
	{
		Err("Service installation not supported on this platform".to_string())
	}
}

/// Open macOS system settings for background items
#[tauri::command]
async fn open_macos_settings() -> Result<(), String> {
	#[cfg(target_os = "macos")]
	{
		std::process::Command::new("open")
			.arg("x-apple.systempreferences:com.apple.LoginItems-Settings.extension")
			.spawn()
			.map_err(|e| format!("Failed to open settings: {}", e))?;

		return Ok(());
	}

	#[cfg(not(target_os = "macos"))]
	{
		Err("Not supported on this platform".to_string())
	}
}

/// Check if daemon is running by trying to connect and send a ping
async fn is_daemon_running(socket_addr: &str) -> bool {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpStream;

	// Try to connect and send a ping request
	let mut stream = match TcpStream::connect(socket_addr).await {
		Ok(s) => s,
		Err(_) => return false,
	};

	// Send a ping request
	let ping_request = serde_json::json!({
		"Ping": null
	});

	let request_line = match serde_json::to_string(&ping_request) {
		Ok(s) => s,
		Err(_) => return false,
	};

	if stream
		.write_all(format!("{}\n", request_line).as_bytes())
		.await
		.is_err()
	{
		return false;
	}

	// Try to read response with a short timeout
	let (reader, _writer) = stream.into_split();
	let mut buf_reader = BufReader::new(reader);
	let mut response_line = String::new();

	// Add a timeout for reading
	match tokio::time::timeout(
		tokio::time::Duration::from_millis(500),
		buf_reader.read_line(&mut response_line),
	)
	.await
	{
		Ok(Ok(_)) if !response_line.is_empty() => {
			tracing::debug!("Daemon responded to ping: {}", response_line.trim());
			true
		}
		_ => {
			tracing::debug!("Daemon did not respond to ping");
			false
		}
	}
}

/// What answers at a daemon address.
#[derive(Debug, PartialEq, Eq)]
enum DaemonOwner {
	Nobody,
	/// A daemon of this data directory, or one that does not say which it serves.
	Ours,
	/// A daemon of another data directory, for example a server container on the host network.
	Other,
}

/// Tells a daemon of `data_dir` from one of another installation on the same address.
///
/// Every data directory has a random device ID in `device.json`, written before its daemon
/// listens, and `core.status` reports the ID of the running one. Paths would not do: a container
/// and its host can use the same path for different folders.
async fn daemon_owner(socket_addr: &str, data_dir: &Path) -> DaemonOwner {
	if !is_daemon_running(socket_addr).await {
		return DaemonOwner::Nobody;
	}
	let Some(running) = daemon_device_id(socket_addr).await else {
		return DaemonOwner::Ours;
	};
	match std::fs::read(data_dir.join("device.json")) {
		Ok(config) => match serde_json::from_slice::<serde_json::Value>(&config) {
			Ok(config) if config["id"].as_str() != Some(&running) => DaemonOwner::Other,
			_ => DaemonOwner::Ours,
		},
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => DaemonOwner::Other,
		Err(_) => DaemonOwner::Ours,
	}
}

/// The device ID of the daemon at `socket_addr`, when it reports one.
async fn daemon_device_id(socket_addr: &str) -> Option<String> {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

	let request = serde_json::json!({
		"Query": {"method": "query:core.status", "library_id": null, "payload": null}
	});
	let answer = async {
		let mut stream = tokio::net::TcpStream::connect(socket_addr).await.ok()?;
		stream
			.write_all(format!("{request}\n").as_bytes())
			.await
			.ok()?;
		let mut line = String::new();
		BufReader::new(stream).read_line(&mut line).await.ok()?;
		let status: serde_json::Value = serde_json::from_str(&line).ok()?;
		Some(status["JsonOk"]["device_info"]["id"].as_str()?.to_string())
	};
	tokio::time::timeout(std::time::Duration::from_secs(5), answer)
		.await
		.ok()
		.flatten()
}

/// Whether the daemon of this app's data directory answers at the address in `state`.
async fn is_own_daemon_running(state: &DaemonState) -> bool {
	use std::sync::atomic::Ordering;

	if state.identified.load(Ordering::Relaxed) {
		let running = is_daemon_running(&state.socket_addr).await;
		// Another daemon can take the address once this one stops.
		state.identified.store(running, Ordering::Relaxed);
		return running;
	}
	let ours = daemon_owner(&state.socket_addr, &state.data_dir).await == DaemonOwner::Ours;
	state.identified.store(ours, Ordering::Relaxed);
	ours
}

/// Where the daemon of `data_dir` answers now.
///
/// Its record names the port. A daemon of version 3.20 or earlier has none and listens at
/// `expected`, where a daemon of another folder can be too.
async fn own_daemon_address(expected: &str, data_dir: &Path) -> Option<String> {
	if let Some(address) = wing_daemon_address::recorded_address(data_dir) {
		return is_daemon_running(&address).await.then_some(address);
	}
	(daemon_owner(expected, data_dir).await == DaemonOwner::Ours).then(|| expected.to_string())
}

/// Where this app's daemon is, or where it can start.
#[derive(Debug, PartialEq, Eq)]
enum DaemonAddress {
	Running(String),
	/// It runs and still opens its libraries.
	Starting(String),
	Free(String),
	/// Daemons of other installations hold every address.
	Blocked,
}

/// Looks for the daemon of `data_dir` where its record says, then at `primary`. Only when a
/// daemon of another installation answers there does it look at `fallbacks`.
async fn locate_daemon(
	primary: &str,
	fallbacks: &[&str],
	instance: Option<&str>,
	data_dir: &Path,
) -> DaemonAddress {
	if let Some(address) = wing_daemon_address::recorded_address(data_dir) {
		return if is_daemon_running(&address).await {
			DaemonAddress::Running(address)
		} else {
			DaemonAddress::Starting(address)
		};
	}
	match daemon_owner(primary, data_dir).await {
		DaemonOwner::Ours => return DaemonAddress::Running(primary.to_string()),
		DaemonOwner::Nobody => return DaemonAddress::Free(primary.to_string()),
		// The daemon of a named instance looks for a free port itself.
		DaemonOwner::Other if instance.is_some() => {
			return DaemonAddress::Free(primary.to_string())
		}
		DaemonOwner::Other => tracing::warn!(
			socket_addr = primary,
			?data_dir,
			"The daemon at this address belongs to another installation, using another address"
		),
	}
	let mut free = None;
	for address in fallbacks {
		match daemon_owner(address, data_dir).await {
			DaemonOwner::Ours => return DaemonAddress::Running(address.to_string()),
			DaemonOwner::Nobody if free.is_none() => {
				// Another program may hold the port.
				if tokio::net::TcpListener::bind(address).await.is_ok() {
					free = Some(address.to_string());
				}
			}
			DaemonOwner::Nobody | DaemonOwner::Other => {}
		}
	}
	free.map_or(DaemonAddress::Blocked, DaemonAddress::Free)
}

/// The addresses this app may give its daemon besides its own. The daemon of a named instance
/// finds another port without help.
fn fallback_addresses(instance: Option<&str>) -> &'static [&'static str] {
	match instance {
		None => FALLBACK_DAEMON_ADDRESSES,
		Some(_) => &[],
	}
}

fn blocked_message(socket_addr: &str) -> String {
	format!("Another WingDrive installation uses {socket_addr} and no other port is free")
}

/// Points the app's state and its event connection at the daemon at `socket_addr`.
async fn use_daemon_address<R: Runtime>(
	app: &AppHandle<R>,
	state: &RwLock<DaemonState>,
	socket_addr: &str,
) {
	state.write().await.use_address(socket_addr);
	if let Some(app_state) = app.try_state::<AppState>() {
		app_state.connection_pool.set_address(socket_addr);
	}
}

/// Find the daemon binary, checking for Tauri's target-triple-suffixed name first
fn find_daemon_binary() -> Result<std::path::PathBuf, String> {
	let exe_path =
		std::env::current_exe().map_err(|e| format!("Failed to get current exe: {}", e))?;
	let bin_dir = exe_path.parent().ok_or("No parent directory for exe")?;
	find_daemon_binary_in(bin_dir)
}

/// Looks for the daemon next to the app executable in `bin_dir`.
fn find_daemon_binary_in(bin_dir: &Path) -> Result<std::path::PathBuf, String> {
	// Tauri's externalBin bundles with a target triple suffix (e.g. wing-daemon-x86_64-pc-windows-msvc.exe)
	// Try that first, then fall back to the plain name for dev builds
	let daemon_with_triple = format!(
		"wing-daemon-{}{}",
		env!("WING_TARGET_TRIPLE"),
		std::env::consts::EXE_SUFFIX
	);
	let daemon_plain = format!("wing-daemon{}", std::env::consts::EXE_SUFFIX);

	// A debug build runs from target/debug, where cargo keeps the plain binary
	// current while the suffixed one is whatever tauri-build last copied there
	// from a release build; picking that stale copy ran an old daemon in dev.
	let order = if cfg!(debug_assertions) {
		[&daemon_plain, &daemon_with_triple]
	} else {
		[&daemon_with_triple, &daemon_plain]
	};
	order
		.iter()
		.map(|name| bin_dir.join(name))
		.find(|p| p.exists())
		.ok_or_else(|| {
			format!(
				"Daemon binary not found. Checked {} and {} in {:?}",
				daemon_with_triple, daemon_plain, bin_dir
			)
		})
}

/// Builds the daemon launch command, identical whether invoked from the app
/// or from tests, so a test never has to duplicate the argument order that
/// production spawning depends on.
fn build_daemon_command(
	daemon_path: &Path,
	base_data_dir: &PathBuf,
	instance: Option<&str>,
	socket_addr: &str,
) -> std::process::Command {
	let mut command = std::process::Command::new(daemon_path);
	// The daemon finds its bundled libraries through its RUNPATH; the bundle's
	// LD_LIBRARY_PATH would only leak into the host tools it runs, like ffmpeg.
	#[cfg(target_os = "linux")]
	file_opening_linux::use_host_environment(&mut command);
	command.arg("--data-dir").arg(base_data_dir);
	if let Some(instance) = instance {
		// The daemon chooses the port and records it.
		command.arg("--instance").arg(instance);
	} else if let Some((_, port)) = socket_addr.rsplit_once(':') {
		command.env("WING_DAEMON_PORT", port);
	}
	hide_console_window(&mut command);
	command
}

/// Keeps a console program the app starts (the daemon, `schtasks`) from opening a
/// console window on Windows (TAURI-019). Elsewhere it changes nothing.
fn hide_console_window(command: &mut std::process::Command) -> &mut std::process::Command {
	#[cfg(windows)]
	{
		use std::os::windows::process::CommandExt;
		/// `CREATE_NO_WINDOW` from the Windows process creation flags.
		const CREATE_NO_WINDOW: u32 = 0x0800_0000;
		command.creation_flags(CREATE_NO_WINDOW);
	}
	command
}

/// Stops a daemon this app spawned and reaps it.
///
/// SIGTERM lets the daemon close its libraries cleanly; a hard kill follows
/// only if it is still running after the grace period. Windows has no SIGTERM,
/// so it sends the RPC shutdown request `wing stop` uses. Reaping matters because
/// a zombie's PID keeps owning the library lock, so the next daemon would open
/// with no libraries.
fn terminate_daemon(child: &mut std::process::Child, socket_addr: &str) {
	if matches!(child.try_wait(), Ok(Some(_))) {
		return;
	}
	if request_daemon_stop(child, socket_addr) {
		for _ in 0..DAEMON_STOP_GRACE_POLLS {
			if matches!(child.try_wait(), Ok(Some(_))) {
				tracing::info!("Daemon process stopped");
				return;
			}
			std::thread::sleep(std::time::Duration::from_millis(100));
		}
		tracing::warn!("Daemon ignored the stop request, killing it");
	}
	let _ = child.kill();
	let _ = child.wait();
	tracing::info!("Daemon process killed");
}

/// Asks the daemon to shut itself down, returning whether the request was sent.
#[cfg(unix)]
fn request_daemon_stop(child: &std::process::Child, _socket_addr: &str) -> bool {
	unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) == 0 }
}

/// Asks the daemon to shut itself down, returning whether the request was sent.
#[cfg(not(unix))]
fn request_daemon_stop(_child: &std::process::Child, socket_addr: &str) -> bool {
	use std::io::Write;

	let Ok(mut stream) = std::net::TcpStream::connect(socket_addr) else {
		return false;
	};
	stream
		.write_all(format!("{}\n", serde_json::json!({ "Shutdown": null })).as_bytes())
		.is_ok()
}

/// Poll count for `terminate_daemon`, 100 ms each.
const DAEMON_STOP_GRACE_POLLS: u32 = 100;

/// Builds a command for a host tool without the bundle's library paths.
#[cfg(target_os = "linux")]
fn host_command(program: &str) -> std::process::Command {
	let mut command = std::process::Command::new(program);
	file_opening_linux::use_host_environment(&mut command);
	command
}

/// Runs `systemctl` with `args` on the host.
#[cfg(target_os = "linux")]
fn run_systemctl(args: &[&str]) -> std::io::Result<std::process::Output> {
	host_command("systemctl").args(args).output()
}

/// The folder that holds the user's systemd units.
#[cfg(target_os = "linux")]
fn systemd_user_dir() -> Result<PathBuf, String> {
	let home =
		std::env::var("HOME").map_err(|_| "Could not determine home directory".to_string())?;
	Ok(PathBuf::from(home).join(".config/systemd/user"))
}

/// Unit files of the login service, current name first, then the pre-rename one.
#[cfg(target_os = "linux")]
const SYSTEMD_UNITS: [&str; 2] = ["wingdrive-daemon.service", "spacedrive-daemon.service"];

/// Whether `systemd_dir` holds a unit for the daemon, under either name.
#[cfg(target_os = "linux")]
fn systemd_service_installed(systemd_dir: &Path) -> bool {
	SYSTEMD_UNITS
		.iter()
		.any(|name| systemd_dir.join(name).exists())
}

/// The user unit that runs `daemon_path` on `data_dir` at login.
#[cfg(target_os = "linux")]
fn systemd_unit(daemon_path: &Path, data_dir: &Path) -> String {
	format!(
		r#"[Unit]
Description=WingDrive Daemon
After=network.target

[Service]
Type=simple
ExecStart={} --data-dir {}
Restart=on-failure
RestartSec=5s

[Install]
WantedBy=default.target
"#,
		systemd_exec_argument(daemon_path),
		systemd_exec_argument(data_dir)
	)
}

/// Writes the daemon's user unit into `systemd_dir`, then enables and starts it.
///
/// `systemctl` runs the given arguments; tests pass a recorder so they never
/// reach the user's service manager.
#[cfg(target_os = "linux")]
fn install_systemd_service(
	systemd_dir: &Path,
	daemon_path: &Path,
	data_dir: &Path,
	systemctl: impl Fn(&[&str]) -> std::io::Result<std::process::Output>,
) -> Result<(), String> {
	std::fs::create_dir_all(systemd_dir)
		.map_err(|e| format!("Failed to create systemd directory: {}", e))?;
	std::fs::write(
		systemd_dir.join(SYSTEMD_UNITS[0]),
		systemd_unit(daemon_path, data_dir),
	)
	.map_err(|e| format!("Failed to write service file: {}", e))?;

	let steps: [(&[&str], &str, &str); 3] = [
		(
			&["--user", "daemon-reload"],
			"Failed to reload systemd",
			"Failed to reload systemd",
		),
		(
			&["--user", "enable", SYSTEMD_UNITS[0]],
			"Failed to enable service",
			"Failed to enable service",
		),
		(
			&["--user", "start", SYSTEMD_UNITS[0]],
			"Failed to start service",
			"Failed to start daemon service",
		),
	];
	for (args, spawn_error, status_error) in steps {
		let output = systemctl(args).map_err(|e| format!("{spawn_error}: {e}"))?;
		if !output.status.success() {
			let stderr = String::from_utf8_lossy(&output.stderr);
			return Err(format!("{status_error}: {stderr}"));
		}
	}
	Ok(())
}

/// Stops, disables and deletes the daemon's user units under either name.
///
/// Stopping and disabling are best effort: a unit systemd no longer knows
/// still has its file removed.
#[cfg(target_os = "linux")]
fn uninstall_systemd_services(
	systemd_dir: &Path,
	systemctl: impl Fn(&[&str]) -> std::io::Result<std::process::Output>,
) -> Result<(), String> {
	for name in SYSTEMD_UNITS {
		let service_path = systemd_dir.join(name);
		if service_path.exists() {
			let _ = systemctl(&["--user", "stop", name]);
			let _ = systemctl(&["--user", "disable", name]);
			std::fs::remove_file(&service_path)
				.map_err(|e| format!("Failed to remove service file: {}", e))?;
		}
	}
	let _ = systemctl(&["--user", "daemon-reload"]);
	Ok(())
}

/// Polls of 100 ms while a freshly installed service starts its daemon.
const SERVICE_START_POLLS: u32 = 30;

/// Hands the daemon over to the login service and reconnects to it.
///
/// The app no longer owns the process, so exiting must leave it running. The
/// pool drops its old connection and opens a new one once the service's
/// daemon answers.
async fn reconnect_to_service_daemon<R: Runtime>(
	app: &AppHandle<R>,
	daemon_state: &Arc<RwLock<DaemonState>>,
	app_state: &AppState,
	socket_addr: &str,
	polls: u32,
) -> Result<(), String> {
	// Update daemon state - we no longer own the process
	let mut state = daemon_state.write().await;
	state.started_by_us = false;
	state.daemon_process = None;
	let data_dir = state.data_dir.clone();
	tracing::info!("Updated daemon state: started_by_us = false");
	drop(state);

	// Reset connection pool so it can reconnect to the service-managed daemon
	tracing::info!("Resetting connection pool to reconnect to service daemon");
	app_state.connection_pool.reset().await;

	// Wait for daemon to start and become available
	tracing::info!("Waiting for daemon to become available...");
	for i in 0..polls {
		tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
		if let Some(address) = own_daemon_address(socket_addr, &data_dir).await {
			tracing::info!("Daemon is running after {} attempts", i + 1);
			daemon_state.write().await.use_address(&address);
			app_state.connection_pool.set_address(&address);
			break;
		}
		if i + 1 == polls {
			return Err("Daemon failed to start after installing service".to_string());
		}
	}

	// Trigger reconnection
	tracing::info!("Triggering reconnection");
	app_state.connection_pool.ensure_connected(app).await
}

/// Start the daemon as a background process. Returns it with the address it took.
async fn start_daemon(
	base_data_dir: &PathBuf,
	instance: Option<&str>,
	socket_addr: &str,
) -> Result<(std::process::Child, String), DaemonStartError> {
	let daemon_path = find_daemon_binary().map_err(DaemonStartError::new)?;
	spawn_daemon(
		&daemon_path,
		base_data_dir,
		instance,
		socket_addr,
		DAEMON_STARTUP_TIMEOUT,
	)
	.await
}

/// Spawns `daemon_path` and waits up to `timeout` for it to answer a ping. Returns it with the
/// address it took, which is `socket_addr` unless a named instance had to look for another one.
async fn spawn_daemon(
	daemon_path: &Path,
	base_data_dir: &PathBuf,
	instance: Option<&str>,
	socket_addr: &str,
	timeout: std::time::Duration,
) -> Result<(std::process::Child, String), DaemonStartError> {
	tracing::info!(?daemon_path, ?base_data_dir, ?instance, "Starting daemon");
	let data_dir = wing_daemon_address::instance_data_dir(base_data_dir, instance);

	let mut child = build_daemon_command(daemon_path, base_data_dir, instance, socket_addr)
		.stdout(std::process::Stdio::inherit())
		.stderr(std::process::Stdio::inherit())
		.spawn()
		.map_err(|e| DaemonStartError::new(format!("Failed to start daemon: {}", e)))?;

	// A short poll interval matters: every launch that starts the daemon
	// waits on this loop before the first listing can load.
	let started = std::time::Instant::now();
	let mut warned = false;
	while started.elapsed() < timeout {
		if let Some(status) = child
			.try_wait()
			.map_err(|e| DaemonStartError::new(e.to_string()))?
		{
			return Err(DaemonStartError {
				message: format!("Packaged daemon exited during startup: {status}"),
				exit: Some(status.into()),
			});
		}
		tokio::time::sleep(tokio::time::Duration::from_millis(25)).await;
		if let Some(address) = own_daemon_address(socket_addr, &data_dir).await {
			tracing::info!(
				elapsed_ms = started.elapsed().as_millis() as u64,
				"Daemon ready at {address}"
			);
			return Ok((child, address));
		}
		if !warned && started.elapsed() > std::time::Duration::from_secs(1) {
			warned = true;
			tracing::warn!("Daemon taking longer than expected to start...");
		}
	}

	let _ = child.kill();
	let _ = child.wait();
	Err(DaemonStartError::new(format!(
		"Daemon failed to start (connection not available after {} seconds)",
		timeout.as_secs()
	)))
}

/// How long a starting daemon may take before it is given up on.
///
/// The daemon binds its socket only after it has opened every library and
/// started its services, which takes minutes on a cold boot with large
/// locations. A shorter limit kills a healthy daemon midway.
const DAEMON_STARTUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// Waits up to `timeout` for a daemon of `data_dir` that this app did not spawn to accept
/// connections. Returns its address.
async fn wait_for_daemon_within(
	socket_addr: &str,
	data_dir: &Path,
	timeout: std::time::Duration,
) -> Option<String> {
	let started = std::time::Instant::now();
	while started.elapsed() < timeout {
		if let Some(address) = own_daemon_address(socket_addr, data_dir).await {
			tracing::info!(
				elapsed_ms = started.elapsed().as_millis() as u64,
				"Daemon ready at {address}"
			);
			return Some(address);
		}
		tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
	}
	None
}

/// Whether the login service is running a daemon for the default instance.
///
/// The service and this app both start at login; spawning a second daemon
/// while the service's one is still starting only fails on the library lock.
#[cfg(target_os = "linux")]
fn daemon_service_active(instance: Option<&str>) -> bool {
	instance.is_none()
		&& host_command("systemctl")
			.args(["--user", "is-active", "--quiet", "wingdrive-daemon.service"])
			.status()
			.is_ok_and(|status| status.success())
}

#[cfg(test)]
mod daemon_exit_tests {
	use super::*;

	#[test]
	fn a_stopped_daemon_reports_its_exit_code() {
		#[cfg(windows)]
		let mut child = std::process::Command::new("cmd")
			.args(["/C", "exit 3"])
			.spawn()
			.unwrap();
		#[cfg(not(windows))]
		let mut child = std::process::Command::new("sh")
			.args(["-c", "exit 3"])
			.spawn()
			.unwrap();
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
		let mut code = None;
		while code.is_none() && std::time::Instant::now() < deadline {
			code = exit_of(Some(&mut child));
			std::thread::sleep(std::time::Duration::from_millis(20));
		}
		assert_eq!(
			code,
			Some(DaemonExit {
				code: Some(3),
				signal: None
			})
		);
		assert_eq!(exit_of(None), None);
		child.wait().unwrap();
	}
}

#[cfg(test)]
mod start_daemon_integration_tests {
	//! Spawns the real `wing-daemon` binary built by this workspace and proves
	//! the arguments `daemon_runtime_config_for` derives actually produce an
	//! isolated, reachable instance, rather than only asserting on the struct.
	use super::*;
	use std::net::TcpStream;
	use std::time::{Duration, Instant};

	/// Locates the `wing-daemon` binary built alongside this crate. Test
	/// binaries run from `target/<profile>/deps/`, not from the directory
	/// `find_daemon_binary` searches at runtime, so this mirrors Cargo's own
	/// output layout instead of reusing that lookup.
	fn workspace_daemon_binary() -> PathBuf {
		let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
		let workspace_root = manifest_dir
			.parent() // apps/tauri
			.and_then(Path::parent) // apps
			.and_then(Path::parent) // workspace root
			.expect("src-tauri is nested three levels under the workspace root");
		let profile = if cfg!(debug_assertions) {
			"debug"
		} else {
			"release"
		};
		// Builds may go to another folder through CARGO_TARGET_DIR.
		let target_dir = std::env::var_os("CARGO_TARGET_DIR")
			.map(PathBuf::from)
			.map(|dir| {
				if dir.is_absolute() {
					dir
				} else {
					workspace_root.join(dir)
				}
			})
			.unwrap_or_else(|| workspace_root.join("target"));
		let path = target_dir
			.join(profile)
			.join(format!("wing-daemon{}", std::env::consts::EXE_SUFFIX));
		assert!(
			path.exists(),
			"expected wing-daemon at {path:?}; run `cargo build --bin wing-daemon` first"
		);
		path
	}

	fn wait_for_port(socket_addr: &str, timeout: Duration) -> bool {
		let deadline = Instant::now() + timeout;
		while Instant::now() < deadline {
			if TcpStream::connect(socket_addr).is_ok() {
				return true;
			}
			std::thread::sleep(Duration::from_millis(100));
		}
		false
	}

	/// Stops its daemon when a test fails, too.
	struct Spawned(std::process::Child);

	impl Drop for Spawned {
		fn drop(&mut self) {
			let _ = self.0.kill();
			let _ = self.0.wait();
		}
	}

	/// `dev` and `ved` stand for one port, so the second daemon takes another one.
	#[tokio::test]
	async fn instances_with_the_same_letters_reach_their_own_daemons() {
		let daemon_path = workspace_daemon_binary();
		let base_data_dir = tempfile::tempdir().expect("tempdir");
		let base = base_data_dir.path().to_path_buf();
		let number = std::process::id();
		let mut running = Vec::new();
		for instance in [format!("dev{number}"), format!("ved{number}")] {
			let config = daemon_runtime_config_for(base.clone(), Some(instance.clone()))
				.expect("valid runtime configuration");
			let (child, address) = spawn_daemon(
				&daemon_path,
				&base,
				Some(&instance),
				&config.socket_addr,
				Duration::from_secs(60),
			)
			.await
			.unwrap_or_else(|error| panic!("{instance}: {error}"));
			running.push((Spawned(child), address, config.data_dir));
		}
		for (_, address, data_dir) in &running {
			let owner = daemon_owner(address, data_dir).await;
			assert_eq!(owner, DaemonOwner::Ours, "{data_dir:?} at {address}");
		}
		assert_ne!(running[0].1, running[1].1);
		for (child, address, _) in &mut running {
			terminate_daemon(&mut child.0, address);
		}
	}

	#[test]
	fn named_instance_spawns_isolated_reachable_daemon() {
		let daemon_path = workspace_daemon_binary();
		let base_data_dir = tempfile::tempdir().expect("tempdir");
		// A unique name per run avoids a port collision with a leftover daemon
		// from a previous invocation, because the port derives from the name.
		let instance = format!("integration-test-{}", std::process::id());
		let config =
			daemon_runtime_config_for(base_data_dir.path().to_path_buf(), Some(instance.clone()))
				.expect("valid runtime configuration");

		let mut child = build_daemon_command(
			&daemon_path,
			&config.base_data_dir,
			Some(&instance),
			&config.socket_addr,
		)
		.stdout(std::process::Stdio::null())
		.stderr(std::process::Stdio::null())
		.spawn()
		.expect("failed to spawn wing-daemon");

		let reachable = wait_for_port(&config.socket_addr, Duration::from_secs(20));
		let stopping = Instant::now();
		terminate_daemon(&mut child, &config.socket_addr);
		let stop_time = stopping.elapsed();
		let status = child.try_wait().expect("reaped status");

		assert!(
			reachable,
			"daemon did not become reachable on {} within 20s",
			config.socket_addr
		);
		// Exit code 0 means the daemon handled the stop request itself instead of being
		// killed after the grace period.
		assert_eq!(
			status.and_then(|status| status.code()),
			Some(0),
			"daemon did not shut down gracefully ({stop_time:?})"
		);
		assert!(
			config.data_dir.exists(),
			"daemon did not create its instance directory at {:?}",
			config.data_dir
		);
		// Structural isolation: everything the daemon writes must live inside
		// instances/<name>/, never at the base data directory itself.
		let stray: Vec<_> = std::fs::read_dir(base_data_dir.path())
			.expect("read base data dir")
			.filter_map(|entry| entry.ok())
			.map(|entry| entry.file_name())
			.filter(|name| name != "instances")
			.collect();
		assert!(
			stray.is_empty(),
			"named instance wrote directly under the base data directory: {stray:?}"
		);
	}
}

fn setup_menu<R: Runtime>(app: &AppHandle<R>) -> Result<(), Box<dyn std::error::Error>> {
	use tauri::menu::{MenuBuilder, MenuItemBuilder};
	#[cfg(target_os = "macos")]
	use tauri::menu::{PredefinedMenuItem, SubmenuBuilder};

	// Store menu items for dynamic updates
	let mut menu_items_map = HashMap::new();

	// On Linux and Windows the menu bar is hidden and shortcuts go through the web
	// keybind listener. Building native menu items with accelerators but never
	// attaching them to a window makes GTK log "no accelerator installed in accel
	// group" for each one on startup, so we only build the full native menu on macOS.
	#[cfg(target_os = "macos")]
	{
		// Application menu (macOS standard)
		let app_menu = SubmenuBuilder::new(app, "WingDrive")
			.item(&PredefinedMenuItem::about(app, None, None)?)
			.separator()
			.item(&PredefinedMenuItem::hide(app, None)?)
			.item(&PredefinedMenuItem::hide_others(app, None)?)
			.item(&PredefinedMenuItem::show_all(app, None)?)
			.separator()
			.item(&PredefinedMenuItem::quit(app, None)?)
			.build()?;

		// File menu with explorer actions
		let open_library_item = MenuItemBuilder::with_id("open-library", "Open Library...")
			// CmdOrCtrl maps to Command on macOS and Control elsewhere. "Cmd" alone
			// parses to META, which GTK cannot bind to a real key on Linux: the
			// accelerator degrades to the bare key and swallows plain "o" typing.
			.accelerator("CmdOrCtrl+O")
			.build(app)?;

		let duplicate_item = MenuItemBuilder::with_id("duplicate", "Duplicate")
			.accelerator("CmdOrCtrl+D")
			.enabled(false)
			.build(app)?;
		menu_items_map.insert("duplicate".to_string(), duplicate_item.clone());

		let rename_item = MenuItemBuilder::with_id("rename", "Rename")
			// No accelerator: Enter must reach text inputs and the inline rename
			// editor. The web layer binds Enter for explorer rename when a file row
			// is focused; a native bare-Enter accelerator would steal it everywhere.
			.enabled(false)
			.build(app)?;
		menu_items_map.insert("rename".to_string(), rename_item.clone());

		let delete_item = MenuItemBuilder::with_id("delete", "Move to Trash")
			.accelerator("CmdOrCtrl+Backspace")
			.enabled(false)
			.build(app)?;
		menu_items_map.insert("delete".to_string(), delete_item.clone());

		let file_menu = SubmenuBuilder::new(app, "File")
			.item(&open_library_item)
			.separator()
			.item(&duplicate_item)
			.separator()
			.item(&rename_item)
			.separator()
			.item(&delete_item)
			.build()?;

		// Edit menu with custom file operations and native text operations
		// Accelerators are handled smartly: native clipboard for text inputs, file ops for explorer
		// IMPORTANT: Keep these always enabled so accelerators work in text inputs
		let cut_item = MenuItemBuilder::with_id("cut", "Cut")
			.accelerator("CmdOrCtrl+X")
			.enabled(true)
			.build(app)?;
		menu_items_map.insert("cut".to_string(), cut_item.clone());

		let copy_item = MenuItemBuilder::with_id("copy", "Copy")
			.accelerator("CmdOrCtrl+C")
			.enabled(true)
			.build(app)?;
		menu_items_map.insert("copy".to_string(), copy_item.clone());

		let paste_item = PredefinedMenuItem::paste(app, None)?;

		let edit_menu = SubmenuBuilder::new(app, "Edit")
			.item(&PredefinedMenuItem::undo(app, None)?)
			.item(&PredefinedMenuItem::redo(app, None)?)
			.separator()
			.item(&cut_item)
			.item(&copy_item)
			.item(&paste_item)
			.item(&PredefinedMenuItem::select_all(app, None)?)
			.build()?;

		// Wingdrop supports paired and one-time transfers. The drag demo is a prototype
		// that only debug builds show.
		let view_menu = SubmenuBuilder::new(app, "View");
		#[cfg(debug_assertions)]
		let view_menu = view_menu.item(
			&MenuItemBuilder::with_id("drag-demo", "Drag Demo")
				.accelerator("CmdOrCtrl+Shift+D")
				.build(app)?,
		);
		let view_menu = view_menu
			.item(
				&MenuItemBuilder::with_id("wingdrop", "Wingdrop")
					.accelerator("CmdOrCtrl+Shift+S")
					.build(app)?,
			)
			.build()?;

		let menu = MenuBuilder::new(app)
			.item(&app_menu)
			.item(&file_menu)
			.item(&edit_menu)
			.item(&view_menu)
			.build()?;
		app.set_menu(menu)?;
	}

	#[cfg(any(target_os = "windows", target_os = "linux"))]
	{
		// Keep menu item handles for selection updates, but never attach them to a
		// window. Their accelerators would warn on GTK and are not needed here.
		for (id, label, enabled) in [
			("duplicate", "Duplicate", false),
			("rename", "Rename", false),
			("delete", "Move to Trash", false),
			("cut", "Cut", true),
			("copy", "Copy", true),
		] {
			let item = MenuItemBuilder::with_id(id, label)
				.enabled(enabled)
				.build(app)?;
			menu_items_map.insert(id.to_string(), item);
		}
		app.set_menu(MenuBuilder::new(app).build()?)?;
	}

	// Store menu items in app state
	let menu_state = MenuState {
		items: Arc::new(RwLock::new(menu_items_map)),
	};
	app.manage(menu_state);

	// Handle menu events
	let app_handle = app.clone();
	app.on_menu_event(move |_app, event| handle_menu_event(&app_handle, event.id().as_ref()));

	Ok(())
}

/// Only the foreground window owns the selection for native menu actions.
fn emit_focused<R: Runtime, T: serde::Serialize + Clone>(
	app: &AppHandle<R>,
	event: &str,
	payload: T,
) -> tauri::Result<()> {
	let windows = app.webview_windows();
	if let Some(window) = windows.values().find(|w| w.is_focused().unwrap_or(false)) {
		return app.emit_to(window.label(), event, payload);
	}
	#[cfg(test)]
	if windows.is_empty() {
		return app.emit(event, payload);
	}
	Ok(())
}

fn handle_menu_event<R: Runtime>(app_handle: &AppHandle<R>, event_id: &str) {
	match event_id {
		"open-library" => {
			let app_clone = app_handle.clone();
			tauri::async_runtime::spawn(async move {
				use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

				let Some(path) = app_clone
					.dialog()
					.file()
					.set_title("Select Library Folder")
					.blocking_pick_folder()
				else {
					return;
				};
				let Ok(path) = path.into_path() else {
					tracing::error!("The selected library folder is not a local path");
					return;
				};
				tracing::info!("Selected library path: {:?}", path);

				if let Err(message) = open_library(&app_clone, &path).await {
					app_clone
						.dialog()
						.message(message)
						.kind(MessageDialogKind::Error)
						.title("Error")
						.blocking_show();
				}
			});
		}
		"drag-demo" => {
			let app_clone = app_handle.clone();
			tauri::async_runtime::spawn(async move {
				if let Err(e) =
					windows::show_window(app_clone, windows::WingDriveWindow::DragDemo).await
				{
					tracing::error!("Failed to show drag demo: {}", e);
				}
			});
		}
		"wingdrop" => {
			let app_clone = app_handle.clone();
			tauri::async_runtime::spawn(async move {
				if let Err(e) =
					windows::show_window(app_clone, windows::WingDriveWindow::Wingdrop).await
				{
					tracing::error!("Failed to show wingdrop: {}", e);
				}
			});
		}
		// File menu actions - emit events to frontend
		"duplicate" | "rename" | "delete" => {
			if let Err(e) = emit_focused(app_handle, "menu-action", event_id) {
				tracing::error!("Failed to emit menu action: {}", e);
			}
		}
		// Edit menu clipboard actions - emit event for smart handling in frontend.
		// Paste uses the native predefined menu item to avoid duplicate text pastes.
		"cut" | "copy" => {
			// Emit generic clipboard event - frontend will decide if it's a text or file operation
			if let Err(e) = emit_focused(app_handle, "clipboard-action", event_id) {
				tracing::error!("Failed to emit clipboard action: {}", e);
			}
		}
		_ => {}
	}
}

/// Opens the library at `path` and tells every window about it.
///
/// Returns the daemon's refusal as the message to show the user.
async fn open_library<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<(), String> {
	let socket_addr = {
		let daemon_state: tauri::State<Arc<RwLock<DaemonState>>> = app.state();
		let state = daemon_state.read().await;
		state.socket_addr.clone()
	};
	match open_library_request(&socket_addr, path).await {
		Ok(library) => {
			tracing::info!("Library opened successfully: {:?}", library);
			if let Err(e) = app.emit("library-opened", library) {
				tracing::error!("Failed to emit library-opened event: {}", e);
			}
			Ok(())
		}
		Err(message) => {
			tracing::error!("{message}");
			Err(message)
		}
	}
}

/// Asks the daemon to open the library at `path` and returns its answer.
///
/// The daemon answers `{"JsonOk": ...}` on success and `{"Error": ...}` when
/// it refuses, for example when the folder holds no library.
async fn open_library_request(socket_addr: &str, path: &Path) -> Result<serde_json::Value, String> {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
	use tokio::net::TcpStream;

	let request = json!({
		"Action": {
			"method": "action:libraries.open.input",
			"library_id": null,
			"payload": { "path": path.to_string_lossy() }
		}
	});
	let mut stream = TcpStream::connect(socket_addr)
		.await
		.map_err(|e| format!("Failed to connect to daemon: {e}"))?;
	stream
		.write_all(format!("{request}\n").as_bytes())
		.await
		.map_err(|e| format!("Failed to send request to daemon: {e}"))?;
	let mut response_line = String::new();
	BufReader::new(stream)
		.read_line(&mut response_line)
		.await
		.map_err(|e| format!("Failed to read response from daemon: {e}"))?;
	if response_line.trim().is_empty() {
		return Err("The daemon closed the connection without answering".to_string());
	}
	let response: serde_json::Value = serde_json::from_str(&response_line)
		.map_err(|e| format!("Failed to open library: invalid response: {e}"))?;
	if let Some(library) = response.get("JsonOk") {
		return Ok(library.clone());
	}
	let error = response
		.get("Error")
		.map(|error| match error {
			serde_json::Value::Object(map) => map
				.values()
				.next()
				.and_then(|message| message.as_str())
				.map(str::to_string)
				.unwrap_or_else(|| error.to_string()),
			other => other.to_string(),
		})
		.unwrap_or_else(|| response.to_string());
	Err(format!("Failed to open library: {error}"))
}

/// Registers every command the webview calls. Tests build the mock app
/// through it too, so a command the frontend uses cannot go missing here.
fn with_commands<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
	builder.invoke_handler(tauri::generate_handler![
		nearby::nearby_networks,
		nearby::nearby_start,
		nearby::nearby_answer,
		app_ready,
		launch::take_open_requests,
		launch::take_initial_open_request,
		background::get_desktop_settings,
		updates::updater_info,
		updates::check_for_update,
		updates::install_update,
		background::set_desktop_settings,
		background::set_tray_labels,
		background::set_tray_updates,
		get_daemon_socket,
		get_server_url,
		get_file_stream_url,
		set_library_id,
		get_current_library_id,
		set_current_library_id,
		get_selected_file_ids,
		set_selected_file_ids,
		daemon_request,
		subscribe_to_events,
		unsubscribe_from_events,
		cleanup_all_connections,
		get_active_subscriptions,
		update_menu_items,
		get_daemon_status,
		open_daemon_logs_folder,
		start_daemon_process,
		stop_daemon_process,
		check_daemon_installed,
		install_daemon_service,
		uninstall_daemon_service,
		open_macos_settings,
		windows::show_window,
		windows::close_window,
		windows::toggle_voice_overlay,
		windows::list_windows,
		windows::apply_macos_styling,
		windows::resize_overlay_window,
		windows::position_context_menu,
		drag::begin_drag,
		drag::end_drag,
		drag::get_drag_session,
		drag::force_clear_drag_state,
		files::reveal_file,
		files::share_files,
		files::get_sidecar_path,
		files::resolve_symlink,
		clipboard::write_file_clipboard,
		clipboard::read_file_clipboard,
		file_drag::start_file_drag,
		file_drag::drop_target_writable,
		windows::close_explorers,
		windows::close_focused_explorer,
		appearance::sync_appearance,
		appearance::appearance_sync,
		appearance::save_text_file,
		file_opening::get_apps_for_paths,
		file_opening::open_path_default,
		file_opening::open_path_with_app,
		file_opening::open_paths_with_app,
		file_opening::set_default_app_for_path,
		file_opening::get_context_actions,
		file_opening::run_context_action,
		admin::run_as_admin,
		files::open_terminal,
		terminal::terminal_open,
		terminal::terminal_write,
		terminal::terminal_resize,
		terminal::terminal_follow,
		terminal::terminal_close,
		#[cfg(target_os = "linux")]
		file_chooser::file_chooser_request,
		#[cfg(target_os = "linux")]
		file_chooser::file_chooser_respond,
		#[cfg(target_os = "linux")]
		file_chooser::file_chooser_cancel,
		#[cfg(target_os = "linux")]
		file_chooser::file_chooser_portal_status,
		#[cfg(target_os = "linux")]
		file_chooser::file_chooser_portal_set,
		#[cfg(target_os = "linux")]
		gvfs::list_network_mounts,
		#[cfg(target_os = "linux")]
		gvfs::list_mountable_volumes,
		#[cfg(target_os = "linux")]
		gvfs::mount_network_location,
		#[cfg(target_os = "linux")]
		gvfs::unmount_network_location,
		#[cfg(target_os = "linux")]
		network_discovery::discover_network_servers,
		keybinds::register_keybind,
		keybinds::unregister_keybind,
		keybinds::get_registered_keybinds,
		notifications::show_desktop_notification
	])
}

fn main() {
	#[cfg(all(target_os = "linux", target_env = "gnu"))]
	if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
		// ponytail: one glibc arena bounds fragmentation; raise if allocation contention limits throughput.
		std::env::set_var("MALLOC_ARENA_MAX", "1");
		// Apply to this process too, since the loader can initialize malloc before main.
		unsafe { libc::mallopt(libc::M_ARENA_MAX, 1) };
	}
	#[cfg(target_os = "linux")]
	if let Some(scanner) = bundled_gst_plugin_scanner(std::env::var_os("APPDIR")) {
		std::env::set_var("GST_PLUGIN_SCANNER_1_0", scanner);
	}
	#[cfg(target_os = "linux")]
	if let Some(backend) = forced_gdk_backend(
		std::env::var_os("GDK_BACKEND").as_deref(),
		std::env::var_os("DISPLAY").as_deref(),
	) {
		std::env::set_var("GDK_BACKEND", backend);
	}
	// Before GTK starts: the desktop matches this to the .desktop file.
	notifications::apply_process_identity();
	// Initialize logging
	tracing_subscriber::registry()
		.with(
			tracing_subscriber::EnvFilter::try_from_default_env()
				.unwrap_or_else(|_| "info,wing_core=debug".into()),
		)
		.with(tracing_subscriber::fmt::layer())
		.init();

	let launch_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
	let launch_options = launch::parse_args(std::env::args().skip(1), &launch_cwd);
	let single_instance_id =
		launch::single_instance_id(std::env::var(INSTANCE_ENV).ok().as_deref());
	#[cfg(target_os = "linux")]
	if launch::forward_to_running_instance(&single_instance_id, &launch_cwd) {
		tracing::info!("Handed launch to the running WingDrive");
		return;
	}

	// Before GTK starts: see the `file_chooser` module docs for the deadlock this avoids.
	#[cfg(target_os = "linux")]
	let file_chooser_broker = if std::env::var_os(INSTANCE_ENV).is_none() {
		file_chooser::start()
	} else {
		None
	};

	#[allow(unused_mut)]
	let mut context = tauri::generate_context!();
	// The single-instance plugin ignores `dbus_id` on Windows and names its mutex after the
	// bundle identifier, so a named instance would hand its launch to the everyday WingDrive.
	// The identifier also names the WebView2 profile folder, which keeps their storage apart.
	#[cfg(windows)]
	if std::env::var_os(INSTANCE_ENV).is_some() {
		context.config_mut().identifier = single_instance_id.clone();
	}

	let builder = tauri::Builder::default().plugin(
		tauri_plugin_single_instance::Builder::new()
			.callback(|app, argv, cwd| {
				let options = launch::parse_args(argv.into_iter().skip(1), Path::new(&cwd));
				launch::deliver_forwarded(app, options);
			})
			.dbus_id(single_instance_id)
			.build(),
	);
	with_commands(builder)
		.manage(launch::PendingOpenRequests::new(launch_options.requests))
		.manage(launch::StartHidden(launch_options.hidden.into()))
		.manage(terminal::TerminalSessions::default())
		.manage(nearby::Nearby::default())
		.manage(notifications::Notifier::default())
		.plugin(tauri_plugin_clipboard_manager::init())
		.plugin(tauri_plugin_dialog::init())
		.plugin(tauri_plugin_fs::init())
		.plugin(tauri_plugin_os::init())
		.plugin(tauri_plugin_shell::init())
		.plugin(tauri_plugin_updater::Builder::new().build())
		.plugin(
			tauri_plugin_global_shortcut::Builder::new()
				.with_handler(|app, _shortcut, event| {
					if event.state() == ShortcutState::Pressed {
						if let Err(error) = windows::toggle_voice_overlay_internal(app.clone()) {
							tracing::warn!(
								?error,
								"Failed to toggle voice overlay from global shortcut"
							);
						}
					}
				})
				.build(),
		)
		.setup(move |app| {
			setup_menus(app.handle());

			// Register the voice overlay hotkey here instead of via
			// with_shortcut: a duplicate registration (stale instance, or the
			// OS already bound it) panics during plugin init and took the whole
			// app down. Best effort; the overlay remains reachable from the UI.
			{
				use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
				match "Alt+Space".parse::<Shortcut>() {
					Ok(shortcut) => {
						if let Err(error) = app.global_shortcut().register(shortcut) {
							tracing::warn!(?error, "Alt+Space global shortcut unavailable");
						}
					}
					Err(error) => {
						tracing::warn!(?error, "Failed to parse Alt+Space shortcut");
					}
				}
			}

			tracing::info!("WingDrive Tauri app starting...");

			// Apply Windows-specific window customizations (dark titlebar)
			#[cfg(target_os = "windows")]
			{
				if let Some(window) = app.get_webview_window("main") {
					crate::windows::apply_dark_titlebar_pub(&window);
				}
			}

			// Apply macOS-specific window customizations
			#[cfg(target_os = "macos")]
			{
				if let Some(window) = app.get_webview_window("main") {
					tracing::info!("Applying macOS window customizations...");
					match window.ns_window() {
						Ok(ns_window) => unsafe {
							tracing::debug!("Setting titlebar style...");
							wing_desktop_macos::set_titlebar_style(&ns_window, false);
							tracing::debug!("Locking app theme...");
							wing_desktop_macos::lock_app_theme(1); // 1 = Dark theme
							tracing::info!("macOS customizations applied successfully");
						},
						Err(e) => {
							tracing::warn!("Could not get NSWindow handle: {}", e);
						}
					}
				}

				// Setup drag ended callback
				let app_handle = app.handle().clone();
				wing_desktop_macos::set_drag_ended_callback(
					move |session_id: &str, was_dropped: bool| {
						tracing::info!(
							"[DRAG] Swift callback: session_id={}, was_dropped={}",
							session_id,
							was_dropped
						);
						let coordinator = app_handle.state::<drag::DragCoordinator>();
						let result = if was_dropped {
							drag::DragResult::Dropped {
								operation: drag::DragOperation::Copy,
								target: None,
							}
						} else {
							drag::DragResult::Cancelled
						};
						coordinator.end_drag(&app_handle, result);

						// Hide and then close the overlay window after a delay to avoid focus issues
						let overlay_label = format!("drag-overlay-{}", session_id);
						if let Some(overlay) = app_handle.get_webview_window(&overlay_label) {
							tracing::debug!(
								"[DRAG] Hiding overlay window from callback: {}",
								overlay_label
							);
							// First hide it immediately
							overlay.hide().ok();

							// Then close it after a short delay to avoid window focus flashing
							let overlay_clone = overlay.clone();
							std::thread::spawn(move || {
								std::thread::sleep(std::time::Duration::from_millis(100));
								overlay_clone.close().ok();
							});
						} else {
							tracing::warn!(
								"[DRAG] Overlay window not found in callback: {}",
								overlay_label
							);
						}
					},
				);
				tracing::info!("Drag ended callback registered");
			}

			let runtime = daemon_runtime_config().expect("Failed to configure daemon runtime");
			tracing::info!(
				base_data_dir = %runtime.base_data_dir.display(),
				data_dir = %runtime.data_dir.display(),
				instance = ?runtime.instance,
				socket_addr = %runtime.socket_addr,
				"Configured daemon runtime"
			);

			#[cfg(target_os = "linux")]
			if std::env::var_os(INSTANCE_ENV).is_none() {
				tauri::async_runtime::spawn(filemanager1::serve(app.handle().clone()));
			}
			#[cfg(target_os = "linux")]
			file_chooser::attach(app.handle(), file_chooser_broker);
			let launch = DaemonLaunch::for_this_app(runtime.instance.as_deref());
			let daemon_state = manage_app_state(app.handle(), runtime);
			// Some desktops have no tray host; the app still works, only hiding is lost.
			if let Err(error) = background::create_tray(app.handle()) {
				tracing::warn!(%error, "Tray icon unavailable");
			}

			// Initialize daemon connection in background
			tauri::async_runtime::spawn(connect_daemon(app.handle().clone(), daemon_state, launch));

			if let Some(window) = app.get_webview_window("main") {
				windows::fit_to_work_area(&window);
			}

			// In dev mode, show window immediately
			#[cfg(debug_assertions)]
			if !app.state::<launch::StartHidden>().is_set() {
				if let Some(window) = app.get_webview_window("main") {
					window.show().ok();
					window.set_focus().ok();
				}
			}

			Ok(())
		})
		.on_window_event(handle_window_event)
		.build(context)
		.expect("error while building tauri application")
		.run(handle_run_event);
}

/// The AppImage's own GStreamer plugin scanner, when `app_dir` holds one.
///
/// linuxdeploy's scanner hook assumes a Debian path that differs on Arch.
#[cfg(target_os = "linux")]
fn bundled_gst_plugin_scanner(app_dir: Option<std::ffi::OsString>) -> Option<PathBuf> {
	let scanner = PathBuf::from(app_dir?).join("usr/lib/gstreamer-1.0/gst-plugin-scanner");
	scanner.is_file().then_some(scanner)
}

/// The GDK backend to force, given `GDK_BACKEND` and `DISPLAY`.
///
/// GTK/WebKit's Wayland startup failed in runtime validation; prefer available
/// XWayland unless the user picked a backend.
#[cfg(target_os = "linux")]
fn forced_gdk_backend(
	gdk_backend: Option<&std::ffi::OsStr>,
	display: Option<&std::ffi::OsStr>,
) -> Option<&'static str> {
	(gdk_backend.is_none() && display.is_some())
		.then_some(file_opening_linux::PREFERRED_GDK_BACKEND)
}

/// Installs the platform menu and initializes its selection state.
fn setup_menus<R: Runtime>(app: &AppHandle<R>) {
	if let Err(error) = setup_menu(app) {
		tracing::warn!(%error, "Failed to set up the native menu");
	}
}

/// Builds the state the commands read and hands it to the app.
///
/// Returns the daemon state, which `connect_daemon` completes once a daemon
/// answers.
fn manage_app_state<R: Runtime>(
	app: &AppHandle<R>,
	runtime: DaemonRuntimeConfig,
) -> Arc<RwLock<DaemonState>> {
	let data_dir = runtime.data_dir;
	// Files opened from archives are extracted under the daemon's data
	// dir, which the static scope cannot name (it moves with the
	// instance and sits in a hidden folder), so allow it here.
	if let Err(error) = app
		.asset_protocol_scope()
		.allow_directory(data_dir.join("cache").join("archives"), true)
	{
		tracing::warn!(%error, "Could not allow the archive cache in the asset scope");
	}

	let daemon_state = Arc::new(RwLock::new(DaemonState {
		started_by_us: false,
		socket_addr: runtime.socket_addr.clone(),
		data_dir: data_dir.clone(),
		base_data_dir: runtime.base_data_dir,
		instance: runtime.instance,
		server_url: None,
		server_token: None,
		server_shutdown: None,
		daemon_process: None,
		startup_exit: None,
		identified: Default::default(),
	}));
	let app_state = AppState {
		current_library_id: Arc::new(RwLock::new(load_persisted_library_id(&data_dir))),
		selected_file_ids: Arc::new(RwLock::new(Vec::new())),
		connection_pool: Arc::new(DaemonConnectionPool::new(runtime.socket_addr)),
		subscription_manager: SubscriptionManager::new(),
	};

	let desktop_settings = background::DesktopSettingsState::load(&data_dir);
	background::restore_autostart(&desktop_settings.get());
	updates::spawn_startup_check(app.clone(), desktop_settings.get().check_for_updates);
	app.manage(desktop_settings);
	app.manage(appearance::SyncState::new(std::sync::Mutex::new(
		appearance::AutoSync::new(&data_dir),
	)));
	#[cfg(target_os = "linux")]
	app.manage(file_chooser::PortalStateFile(
		data_dir.join("file-chooser-portal.json"),
	));
	app.manage(daemon_state.clone());
	app.manage(app_state);
	app.manage(drag::DragCoordinator::new());
	app.manage(keybinds::KeybindState::new());
	app.manage(file_opening::FileOpeningService::new());
	daemon_state
}

/// Reads the library selected in the previous session, if one was saved.
fn load_persisted_library_id(data_dir: &Path) -> Option<String> {
	let library_id_file = data_dir.join("current_library_id.txt");
	if !library_id_file.exists() {
		return None;
	}
	match std::fs::read_to_string(&library_id_file) {
		Ok(id) => {
			tracing::info!("Loaded persisted library ID: {}", id);
			Some(id.trim().to_string())
		}
		Err(e) => {
			tracing::warn!("Failed to read persisted library ID: {}", e);
			None
		}
	}
}

/// How startup finds or starts the daemon; tests shorten its time limits.
struct DaemonLaunch {
	/// Whether the login service is starting a daemon for the given instance.
	service_active: fn(Option<&str>) -> bool,
	/// Where the daemon may listen when another installation holds its address.
	fallback_addresses: &'static [&'static str],
	daemon_path: Result<PathBuf, String>,
	/// How long a spawned or service-started daemon may take to answer.
	startup_timeout: std::time::Duration,
	/// Pause before checking that the remembered library still exists.
	validation_delay: std::time::Duration,
}

impl DaemonLaunch {
	fn for_this_app(instance: Option<&str>) -> Self {
		Self {
			#[cfg(target_os = "linux")]
			service_active: daemon_service_active,
			#[cfg(not(target_os = "linux"))]
			service_active: |_| false,
			fallback_addresses: fallback_addresses(instance),
			daemon_path: find_daemon_binary(),
			startup_timeout: DAEMON_STARTUP_TIMEOUT,
			// Lets a daemon that just answered finish opening its libraries.
			validation_delay: std::time::Duration::from_secs(1),
		}
	}
}

/// Finds a running daemon or starts one.
///
/// Returns whether this app started it, with its process. When no daemon became available it
/// returns how the daemon it started ended, if that one stopped during startup.
///
/// That goes into `state` as soon as the daemon stops, before the wait for a daemon started
/// elsewhere: the wait lasts up to `launch.startup_timeout`, and the "Daemon Did Not Start"
/// screen shows long before it ends. The address goes there too when it is not `socket_addr`,
/// because another installation's daemon answers there.
async fn acquire_daemon(
	socket_addr: &str,
	base_data_dir: &PathBuf,
	instance: Option<&str>,
	launch: &DaemonLaunch,
	state: &RwLock<DaemonState>,
) -> Result<(bool, Option<std::process::Child>), Option<DaemonExit>> {
	let data_dir = state.read().await.data_dir.clone();
	let primary = socket_addr;
	let located = locate_daemon(primary, launch.fallback_addresses, instance, &data_dir).await;
	let socket_addr = match &located {
		DaemonAddress::Blocked => {
			tracing::error!("{}", blocked_message(primary));
			return Err(None);
		}
		DaemonAddress::Running(address) => {
			tracing::info!(
				socket_addr = address,
				"Daemon already running, connecting to existing instance"
			);
			remember_address(state, address).await;
			return Ok((false, None));
		}
		DaemonAddress::Starting(address) => {
			remember_address(state, address).await;
			address
		}
		DaemonAddress::Free(address) => {
			// The daemon of a named instance can still take another one.
			if instance.is_none() {
				remember_address(state, address).await;
			}
			address
		}
	};
	let is_starting = matches!(located, DaemonAddress::Starting(_));
	// The service only listens on the primary address, which is taken when they differ.
	if is_starting || (socket_addr == primary && (launch.service_active)(instance)) {
		tracing::info!("The daemon is starting, waiting for it");
		let ready = wait_for_daemon_within(socket_addr, &data_dir, launch.startup_timeout).await;
		let Some(address) = ready else {
			tracing::error!("The daemon that was starting did not become available");
			return Err(None);
		};
		remember_address(state, &address).await;
		return Ok((false, None));
	}

	tracing::info!("No daemon running, starting new instance");
	let started = match &launch.daemon_path {
		Ok(daemon_path) => {
			spawn_daemon(
				daemon_path,
				base_data_dir,
				instance,
				socket_addr,
				launch.startup_timeout,
			)
			.await
		}
		Err(error) => Err(DaemonStartError::new(error.clone())),
	};
	match started {
		Ok((child, address)) => {
			remember_address(state, &address).await;
			Ok((true, Some(child)))
		}
		// A daemon started elsewhere (the CLI, another launch) may
		// still be opening the library, which makes ours exit on
		// the data folder's lock. Connect to that one once it is ready.
		Err(e) => {
			tracing::warn!("Failed to start daemon: {}; waiting for a running one", e);
			state.write().await.startup_exit = e.exit;
			let ready =
				wait_for_daemon_within(socket_addr, &data_dir, launch.startup_timeout).await;
			let Some(address) = ready else {
				tracing::error!("No daemon became available");
				return Err(e.exit);
			};
			remember_address(state, &address).await;
			Ok((false, None))
		}
	}
}

/// Points the app's state at the daemon at `address`.
async fn remember_address(state: &RwLock<DaemonState>, address: &str) {
	let mut state = state.write().await;
	if state.socket_addr != address {
		state.use_address(address);
	}
}

/// Starts the file server, connects to a daemon and tells the windows.
///
/// Runs in the background so the window shows its startup screen meanwhile.
/// Afterwards it checks that the remembered library still exists.
async fn connect_daemon<R: Runtime>(
	app: AppHandle<R>,
	daemon_state: Arc<RwLock<DaemonState>>,
	launch: DaemonLaunch,
) {
	let (data_dir, base_data_dir, instance, socket_addr) = {
		let state = daemon_state.read().await;
		(
			state.data_dir.clone(),
			state.base_data_dir.clone(),
			state.instance.clone(),
			state.socket_addr.clone(),
		)
	};
	tracing::info!("Data directory: {:?}", data_dir);
	tracing::info!("Socket address: {:?}", socket_addr);

	// Start HTTP server for serving files/sidecars
	let daemon_lookup: server::DaemonLookup = {
		let state = daemon_state.clone();
		Arc::new(move || {
			let state = state.clone();
			Box::pin(async move { state.read().await.socket_addr.clone() })
		})
	};
	match server::start_server(data_dir.clone(), daemon_lookup).await {
		Ok((server_url, server_token, shutdown_tx)) => {
			tracing::info!("HTTP server started at {}", server_url);
			let mut state = daemon_state.write().await;
			state.server_url = Some(server_url);
			state.server_token = Some(server_token);
			state.server_shutdown = Some(shutdown_tx);
		}
		Err(e) => {
			tracing::error!("Failed to start HTTP server: {}", e);
		}
	}

	let (started_by_us, child_process) = match acquire_daemon(
		&socket_addr,
		&base_data_dir,
		instance.as_deref(),
		&launch,
		&daemon_state,
	)
	.await
	{
		Ok(acquired) => acquired,
		Err(exit) => {
			daemon_state.write().await.startup_exit = exit;
			return;
		}
	};
	{
		let mut state = daemon_state.write().await;
		app.state::<AppState>()
			.connection_pool
			.set_address(&state.socket_addr);
		state.startup_exit = None;
		state.started_by_us = started_by_us;
		state.daemon_process =
			child_process.map(|child| Arc::new(tokio::sync::Mutex::new(Some(child))));
	}

	tracing::info!("Daemon connection established");
	// The frontend waits on this event (or its slower poll) before it
	// leaves the startup screen.
	let _ = app.emit("daemon-connected", ());

	// If the remembered library no longer exists, reset the selection.
	let current_library_id = app.state::<AppState>().current_library_id.clone();
	tokio::spawn(async move {
		tokio::time::sleep(launch.validation_delay).await;
		if let Err(e) =
			validate_and_reset_library_if_needed(app, &current_library_id, &daemon_state, &data_dir)
				.await
		{
			tracing::warn!("Failed to validate library: {}", e);
		}
	});
}

/// Hides the main window instead of closing it while the app keeps running in
/// the background, and frees what a destroyed window held.
fn handle_window_event<R: Runtime>(window: &tauri::Window<R>, event: &tauri::WindowEvent) {
	// Update titlebar on fullscreen change (macOS)
	#[cfg(target_os = "macos")]
	if let tauri::WindowEvent::Resized(_) = event {
		if let Ok(is_fullscreen) = window.is_fullscreen() {
			if let Ok(ns_window) = window.ns_window() {
				unsafe {
					wing_desktop_macos::set_titlebar_style(&ns_window, is_fullscreen);
				}
			}
		}
	}

	if let tauri::WindowEvent::CloseRequested { api, .. } = event {
		if window.label() == "main" && background::keeps_running(window.app_handle()) {
			api.prevent_close();
			let _ = window.hide();
		}
	}

	// A destroyed window can no longer receive its events; release its streams.
	if let tauri::WindowEvent::Destroyed = event {
		release_window(window.app_handle(), window.label());
	}
}

/// Cancels the event streams and closes the terminals of the window `label`.
fn release_window<R: Runtime>(app: &AppHandle<R>, label: &str) {
	let app_clone = app.clone();
	let label_clone = label.to_string();
	tauri::async_runtime::spawn(async move {
		if let Some(app_state) = app_clone.try_state::<AppState>() {
			let count = app_state
				.subscription_manager
				.cancel_window(&label_clone)
				.await;
			tracing::info!(window = %label_clone, "Released {} subscriptions", count);
		}
	});
	if label == "wingdrop" {
		if let Some(nearby) = app.try_state::<nearby::Nearby>() {
			nearby.close();
		}
	}
	let closed = app
		.state::<terminal::TerminalSessions>()
		.close_window(label);
	if closed > 0 {
		tracing::info!(window = %label, "Closed {} terminals", closed);
	}
}

/// Restore a hidden Explorer on Dock activation and stop the owned daemon on exit.
fn handle_run_event<R: Runtime>(app: &AppHandle<R>, event: tauri::RunEvent) {
	#[cfg(target_os = "macos")]
	if let tauri::RunEvent::Reopen {
		has_visible_windows: false,
		..
	} = &event
	{
		launch::show_main_window(app);
	}
	if let tauri::RunEvent::Exit = event {
		stop_owned_daemon(app);
	}
}

/// Stops the daemon on app exit when this app spawned it.
///
/// A daemon the user installed as a service, or one that was already running,
/// is left alone so other clients keep working.
fn stop_owned_daemon<R: Runtime>(app: &AppHandle<R>) {
	let Some(state) = app.try_state::<Arc<RwLock<DaemonState>>>() else {
		return;
	};
	tauri::async_runtime::block_on(async {
		let mut state = state.write().await;
		if !state.started_by_us {
			tracing::info!("App exiting, leaving existing daemon running");
			return;
		}
		if let Some(process) = state.daemon_process.take() {
			if let Some(mut child) = process.lock().await.take() {
				tracing::info!("App exiting, stopping daemon we started");
				terminate_daemon(&mut child, &state.socket_addr);
			}
		}
		state.started_by_us = false;
	});
}
