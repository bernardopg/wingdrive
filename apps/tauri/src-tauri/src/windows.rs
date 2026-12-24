use serde::{Deserialize, Serialize};
use tauri::{
	AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

/// Window types in WingDrive
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum WingDriveWindow {
	/// Main application window
	Main,

	/// Multi-instance windows
	Explorer {
		library_id: String,
		path: String,
	},
	/// The files of another device
	Device {
		device_id: String,
	},
	MediaViewer {
		file_id: String,
	},

	/// Single-instance auxiliary windows
	Settings {
		page: Option<String>,
	},
	JobManager,
	DeviceDiscovery,
	Wingbot,

	/// Floating panels (always on top)
	Inspector {
		item_id: Option<String>,
	},
	QuickPreview {
		file_id: String,
	},

	/// Overlays (transparent, fullscreen)
	TagAssignment,
	SearchOverlay,

	/// Floating controls (small, always on top)
	FloatingControls,
	VoiceOverlay,

	/// Drag demo window
	DragDemo,

	/// Wingdrop window
	Wingdrop,

	/// Drag overlay (cursor-tracking preview during drag operations)
	DragOverlay {
		session_id: String,
	},

	/// Context menu (native transparent window at cursor)
	ContextMenu {
		context_id: String,
	},
}

impl WingDriveWindow {
	/// Generate unique label for this window
	pub fn label(&self) -> String {
		match self {
			Self::Main => "main".to_string(),
			Self::Explorer { library_id, path } => {
				format!("explorer-{}-{}", library_id, hash_string(path))
			}
			Self::Device { device_id } => format!("explorer-device-{}", device_id),
			Self::MediaViewer { file_id } => format!("media-viewer-{}", file_id),
			Self::Settings { page } => format!("settings-{}", page.as_deref().unwrap_or("general")),
			Self::JobManager => "job-manager".to_string(),
			Self::DeviceDiscovery => "device-discovery".to_string(),
			Self::Wingbot => "wingbot".to_string(),
			Self::Inspector { item_id } => {
				format!("inspector-{}", item_id.as_deref().unwrap_or("floating"))
			}
			Self::QuickPreview { file_id } => format!("quick-preview-{}", file_id),
			Self::TagAssignment => "tag-assignment".to_string(),
			Self::SearchOverlay => "search-overlay".to_string(),
			Self::FloatingControls => "floating-controls".to_string(),
			Self::VoiceOverlay => "voice-overlay".to_string(),
			Self::DragDemo => "drag-demo".to_string(),
			Self::Wingdrop => "wingdrop".to_string(),
			Self::DragOverlay { session_id } => format!("drag-overlay-{}", session_id),
			Self::ContextMenu { context_id } => format!("context-menu-{}", context_id),
		}
	}

	/// Get existing window if it exists
	pub fn get<R: Runtime>(&self, app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
		app.get_webview_window(&self.label())
	}

	/// Show or focus this window
	pub async fn show<R: Runtime>(&self, app: &AppHandle<R>) -> Result<WebviewWindow<R>, String> {
		// If window already exists, surface it. It may still be hidden when its
		// webview never reached `app_ready` (e.g. dev server reload mid-boot).
		if let Some(window) = self.get(app) {
			window.unminimize().ok();
			window.show().ok();
			window.set_focus().ok();
			return Ok(window);
		}

		// Create new window based on type
		self.create(app).await
	}

	/// Create a new window
	async fn create<R: Runtime>(&self, app: &AppHandle<R>) -> Result<WebviewWindow<R>, String> {
		let label = self.label();

		match self {
			Self::Main => {
				create_window(
					app,
					&label,
					"/",
					"WingDrive",
					(1400.0, 750.0),
					(768.0, 500.0),
					true,  // decorations
					false, // always_on_top
					false, // transparent
				)
			}

			Self::Explorer { path, .. } => {
				// The window loads the full shell; the library comes from the
				// shared current-library state, the folder from the deep link.
				create_window(
					app,
					&label,
					&explorer_url(path),
					"WingDrive",
					(1200.0, 800.0),
					(800.0, 600.0),
					true,
					false,
					false,
				)
			}

			Self::Device { device_id } => create_window(
				app,
				&label,
				&format!("/explorer?view=device&id={}", percent_encode(device_id)),
				"WingDrive",
				(1200.0, 800.0),
				(800.0, 600.0),
				true,
				false,
				false,
			),

			Self::Settings { page } => {
				let url = format!(
					"/settings/{}",
					percent_encode(page.as_deref().unwrap_or(""))
				);
				create_window(
					app,
					&label,
					&url,
					"Settings",
					(900.0, 700.0),
					(420.0, 360.0),
					true,
					false,
					false,
				)
			}

			Self::Inspector { item_id } => {
				let url = format!(
					"/inspector/{}",
					percent_encode(item_id.as_deref().unwrap_or(""))
				);
				let window = create_window(
					app,
					&label,
					&url,
					"Inspector",
					(400.0, 600.0),
					(320.0, 400.0),
					true,
					// Not always on top: it would float above unrelated applications.
					false,
					false,
				)?;

				// Listen for window close to notify main window
				let app_handle = app.clone();
				window.on_window_event(move |event| {
					if let tauri::WindowEvent::CloseRequested { .. } = event {
						app_handle.emit("inspector-window-closed", ()).ok();
					}
				});

				Ok(window)
			}

			Self::MediaViewer { file_id } => {
				let url = format!("/media-viewer/{}", percent_encode(file_id));
				create_window(
					app,
					&label,
					&url,
					"Media Viewer",
					(1200.0, 800.0),
					(800.0, 600.0),
					true,
					false,
					false,
				)
			}

			Self::JobManager => create_window(
				app,
				&label,
				"/job-manager",
				"Job Manager",
				(600.0, 500.0),
				(400.0, 300.0),
				true,
				false,
				false,
			),

			Self::DeviceDiscovery => create_window(
				app,
				&label,
				"/devices",
				"Devices",
				(800.0, 600.0),
				(600.0, 400.0),
				true,
				false,
				false,
			),

			Self::Wingbot => create_window(
				app,
				&label,
				"/wingbot",
				"Wingbot",
				(1200.0, 800.0),
				(800.0, 600.0),
				true,
				false,
				false,
			),

			Self::QuickPreview { file_id } => {
				let url = format!("/quick-preview/{}", percent_encode(file_id));
				create_window(
					app,
					&label,
					&url,
					"Quick Look",
					(800.0, 600.0),
					(600.0, 400.0),
					true,
					true, // floating
					false,
				)
			}

			Self::TagAssignment => {
				create_window(
					app,
					&label,
					"/tag-assignment",
					"Tag Assignment",
					(420.0, 320.0),
					(320.0, 240.0),
					false, // no decorations
					true,  // always on top
					true,  // transparent
				)
			}

			Self::SearchOverlay => {
				create_window(
					app,
					&label,
					"/search",
					"Search",
					(800.0, 600.0),
					(600.0, 400.0),
					false, // no decorations
					true,  // always on top
					true,  // transparent
				)
			}

			Self::FloatingControls => {
				// Small floating control panel like Cap's recording controls
				let window = WebviewWindowBuilder::new(
					app,
					label,
					WebviewUrl::App("/floating-controls".into()),
				)
				.title("Controls")
				.inner_size(200.0, 80.0)
				.resizable(false)
				.decorations(false)
				.transparent(true)
				.always_on_top(true)
				.skip_taskbar(true)
				.build()
				.map_err(|e| format!("Failed to create window: {}", e))?;

				// Position at bottom center of screen
				#[cfg(target_os = "macos")]
				{
					use tauri::Position;
					// Get screen size and position window
					if let Ok(Some(monitor)) = window.current_monitor() {
						let size = monitor.size();
						// Bottom center, 40px from bottom
						window
							.set_position(Position::Physical(tauri::PhysicalPosition {
								x: (size.width as i32) / 2 - 100,
								y: (size.height as i32) - 120,
							}))
							.ok();
					}
				}

				window.show().ok();
				Ok(window)
			}

			Self::VoiceOverlay => {
				let window =
					WebviewWindowBuilder::new(app, label, WebviewUrl::App("/voice-overlay".into()))
						.title("Voice Overlay")
						.inner_size(520.0, 112.0)
						.resizable(false)
						.decorations(false)
						.shadow(false)
						.transparent(true)
						.always_on_top(true)
						.skip_taskbar(true)
						.visible(false)
						.build()
						.map_err(|e| format!("Failed to create voice overlay: {}", e))?;

				// Without monitor information the overlay still opens, where the
				// window manager puts it, instead of staying hidden forever.
				if let Err(error) = position_overlay_window(&window, 520.0, 112.0) {
					tracing::warn!(%error, "Could not position the voice overlay");
				}

				window.show().ok();
				Ok(window)
			}

			Self::DragDemo => create_window(
				app,
				&label,
				"/drag-demo",
				"Drag Demo",
				(600.0, 400.0),
				(400.0, 300.0),
				true,
				false,
				false,
			),

			Self::Wingdrop => create_window(
				app,
				&label,
				"/wingdrop",
				"Wingdrop",
				(800.0, 600.0),
				(600.0, 400.0),
				true,
				false,
				false,
			),

			Self::DragOverlay { session_id } => {
				let url = format!("/drag-overlay?session={}", percent_encode(session_id));
				let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
					.title("")
					.inner_size(200.0, 150.0)
					.resizable(false)
					.decorations(false)
					.transparent(true)
					.always_on_top(true)
					.skip_taskbar(true)
					.visible(false)
					.build()
					.map_err(|e| format!("Failed to create drag overlay: {}", e))?;

				// macOS-specific window configuration handled by Tauri

				Ok(window)
			}

			Self::ContextMenu { context_id } => {
				let url = format!("/contextmenu?context={}", percent_encode(context_id));
				// Stays hidden until `position_context_menu` has measured the content
				// and placed it at the cursor, so the menu never flashes centered.
				let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
					.title("Context Menu")
					.inner_size(250.0, 300.0) // Initial size, adjusted by content
					.resizable(false)
					.decorations(false)
					.transparent(true)
					.shadow(false)
					.always_on_top(true)
					.skip_taskbar(true)
					.visible(false)
					.focused(true)
					.build()
					.map_err(|e| format!("Failed to create context menu: {}", e))?;

				#[cfg(target_os = "windows")]
				apply_dark_titlebar(&window);

				Ok(window)
			}
		}
	}
}

/// Helper to create a window with common configuration
#[allow(clippy::too_many_arguments)]
fn create_window<R: Runtime>(
	app: &AppHandle<R>,
	label: &str,
	url: &str,
	title: &str,
	size: (f64, f64),
	min_size: (f64, f64),
	decorations: bool,
	always_on_top: bool,
	transparent: bool,
) -> Result<WebviewWindow<R>, String> {
	let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
		.title(title)
		.inner_size(size.0, size.1)
		.min_inner_size(min_size.0, min_size.1)
		.resizable(true)
		.decorations(decorations)
		.transparent(transparent)
		.always_on_top(always_on_top)
		// Stay hidden until the webview calls `app_ready`, otherwise every popout
		// flashes an empty white frame while React boots.
		.visible(false)
		.center();

	// macOS: Hide titlebar but keep traffic lights (like main window)
	#[cfg(target_os = "macos")]
	let builder = builder.hidden_title(true);

	// Enable DevTools in dev mode
	#[cfg(debug_assertions)]
	let builder = builder.devtools(true);

	let window = builder
		.build()
		.map_err(|e| format!("Failed to create window: {}", e))?;

	// Windows: force dark titlebar + override accent color
	#[cfg(target_os = "windows")]
	apply_dark_titlebar(&window);

	Ok(window)
}

/// Opens a file chooser picker: the Explorer at `folder`, which shows its
/// confirm bar because the label starts with `file-chooser-`.
#[cfg(target_os = "linux")]
pub fn create_file_chooser_window<R: Runtime>(
	app: &AppHandle<R>,
	label: &str,
	folder: &std::path::Path,
	title: &str,
) -> Result<WebviewWindow<R>, String> {
	let title = match title.trim() {
		"" => "WingDrive",
		title => title,
	};
	create_window(
		app,
		label,
		&explorer_url(&folder.to_string_lossy()),
		title,
		(1100.0, 720.0),
		(640.0, 420.0),
		true,
		false,
		false,
	)
}

/// The Explorer route for a local folder, in the form the shell's
/// `explorerUrlForDirectory` produces: `/explorer?path=<WingPath JSON>`.
fn explorer_url(path: &str) -> String {
	let wing_path = serde_json::json!({ "Physical": { "device_slug": "local", "path": path } });
	format!("/explorer?path={}", percent_encode(&wing_path.to_string()))
}

/// Percent-encodes everything except RFC 3986 unreserved characters, matching
/// JavaScript's `encodeURIComponent` for the characters a path can contain.
fn percent_encode(value: &str) -> String {
	let mut encoded = String::with_capacity(value.len() * 3);
	for byte in value.bytes() {
		match byte {
			b'A'..=b'Z'
			| b'a'..=b'z'
			| b'0'..=b'9'
			| b'-'
			| b'_'
			| b'.'
			| b'!'
			| b'~'
			| b'*'
			| b'\''
			| b'('
			| b')' => encoded.push(byte as char),
			_ => encoded.push_str(&format!("%{byte:02X}")),
		}
	}
	encoded
}

/// Simple hash for generating window IDs
fn hash_string(s: &str) -> String {
	use std::collections::hash_map::DefaultHasher;
	use std::hash::{Hash, Hasher};

	let mut hasher = DefaultHasher::new();
	s.hash(&mut hasher);
	format!("{:x}", hasher.finish())
}

/// Shrinks `window` to the work area of its monitor and centers it there when it is larger.
///
/// The main window opens at 1400 x 750 logical pixels. On a 1280 x 800 screen with the
/// Windows taskbar, its frame went past the work area and the status bar sat behind the
/// taskbar.
pub fn fit_to_work_area<R: Runtime>(window: &WebviewWindow<R>) {
	let Ok(Some(monitor)) = window.current_monitor() else {
		return;
	};
	let (Ok(outer), Ok(inner)) = (window.outer_size(), window.inner_size()) else {
		return;
	};
	let area = monitor.work_area();
	fit_into(
		window,
		(outer.width, outer.height),
		(inner.width, inner.height),
		(
			(area.position.x, area.position.y),
			(area.size.width, area.size.height),
		),
	);
}

/// Resizes `window` and centers it on `area` when its frame does not fit there.
fn fit_into<R: Runtime>(
	window: &WebviewWindow<R>,
	outer: (u32, u32),
	inner: (u32, u32),
	area: MonitorArea,
) {
	let Some(((width, height), (x, y))) = fitted_bounds(outer, inner, area) else {
		return;
	};
	if window
		.set_size(tauri::PhysicalSize::new(width, height))
		.is_ok()
	{
		let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
	}
}

/// The inner size and outer position that center a window with this frame on
/// `area`, or `None` when it already fits.
fn fitted_bounds(
	outer: (u32, u32),
	inner: (u32, u32),
	area: MonitorArea,
) -> Option<((u32, u32), (i32, i32))> {
	let (width, height) = fitted_inner_size(outer, inner, area.1)?;
	let frame = (
		outer.0.saturating_sub(inner.0),
		outer.1.saturating_sub(inner.1),
	);
	let x = area.0 .0 + (area.1 .0.saturating_sub(width + frame.0) / 2) as i32;
	let y = area.0 .1 + (area.1 .1.saturating_sub(height + frame.1) / 2) as i32;
	Some(((width, height), (x, y)))
}

/// The inner size that keeps a window with this frame inside `area`, or `None` when it fits.
fn fitted_inner_size(outer: (u32, u32), inner: (u32, u32), area: (u32, u32)) -> Option<(u32, u32)> {
	if outer.0 <= area.0 && outer.1 <= area.1 {
		return None;
	}
	let frame = (
		outer.0.saturating_sub(inner.0),
		outer.1.saturating_sub(inner.1),
	);
	Some((
		inner.0.min(area.0.saturating_sub(frame.0)),
		inner.1.min(area.1.saturating_sub(frame.1)),
	))
}

/// A monitor's origin and size in physical pixels.
type MonitorArea = ((i32, i32), (u32, u32));

/// The area of the monitor `window` is on.
fn monitor_area<R: Runtime>(window: &WebviewWindow<R>) -> Result<MonitorArea, String> {
	let monitor = window
		.current_monitor()
		.map_err(|e| e.to_string())?
		.ok_or("No monitor found")?;
	Ok((
		(monitor.position().x, monitor.position().y),
		(monitor.size().width, monitor.size().height),
	))
}

fn position_overlay_window<R: Runtime>(
	window: &WebviewWindow<R>,
	width: f64,
	height: f64,
) -> Result<(), String> {
	place_overlay(window, monitor_area(window)?, (width, height))
}

/// Moves an overlay of `size` logical pixels to its place on `area`.
fn place_overlay<R: Runtime>(
	window: &WebviewWindow<R>,
	area: MonitorArea,
	size: (f64, f64),
) -> Result<(), String> {
	use tauri::{PhysicalPosition, Position};

	let scale_factor = window.scale_factor().map_err(|e| e.to_string())?;
	let (x, y) = overlay_position(area.0, area.1, size, scale_factor);
	window
		.set_position(Position::Physical(PhysicalPosition::new(x, y)))
		.map_err(|e| e.to_string())
}

/// Physical position that centers an overlay of `size` logical pixels
/// horizontally on the monitor, 24 logical pixels above its bottom edge.
fn overlay_position(
	monitor_position: (i32, i32),
	monitor_size: (u32, u32),
	size: (f64, f64),
	scale_factor: f64,
) -> (i32, i32) {
	let physical_width = (size.0 * scale_factor).round() as i32;
	let physical_height = (size.1 * scale_factor).round() as i32;
	let bottom_margin = (24.0 * scale_factor).round() as i32;
	(
		monitor_position.0 + (monitor_size.0 as i32 - physical_width) / 2,
		monitor_position.1 + monitor_size.1 as i32 - physical_height - bottom_margin,
	)
}

/// Places a menu of `menu_size` with its corner at `cursor` (relative to the
/// monitor), moved back inside the monitor when it would overflow an edge.
fn clamp_menu_position(
	cursor: (f64, f64),
	menu_size: (f64, f64),
	monitor_position: (i32, i32),
	monitor_size: (u32, u32),
) -> (i32, i32) {
	let clamp = |cursor: f64, menu: f64, origin: i32, extent: u32| {
		((cursor as i32) + origin)
			.min(origin + extent as i32 - menu as i32)
			.max(origin)
	};
	(
		clamp(cursor.0, menu_size.0, monitor_position.0, monitor_size.0),
		clamp(cursor.1, menu_size.1, monitor_position.1, monitor_size.1),
	)
}

/// Tauri command to show a window
#[tauri::command]
pub async fn show_window<R: Runtime>(
	app: AppHandle<R>,
	window: WingDriveWindow,
) -> Result<String, String> {
	let label = window.label();
	window.show(&app).await?;
	Ok(label)
}

/// Tauri command to close a window
#[tauri::command]
pub async fn close_window<R: Runtime>(app: AppHandle<R>, label: String) -> Result<(), String> {
	if let Some(window) = app.get_webview_window(&label) {
		window.close().map_err(|e| e.to_string())?;
	}
	Ok(())
}

pub fn toggle_voice_overlay_internal<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
	let window = WingDriveWindow::VoiceOverlay;
	let label = window.label();

	if let Some(existing) = app.get_webview_window(&label) {
		existing.close().map_err(|e| e.to_string())?;
		return Ok(());
	}

	tauri::async_runtime::spawn(async move {
		if let Err(error) = window.show(&app).await {
			tracing::warn!(?error, "Failed to open voice overlay window");
		}
	});

	Ok(())
}

#[tauri::command]
pub async fn toggle_voice_overlay<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
	toggle_voice_overlay_internal(app)
}

#[tauri::command]
pub async fn resize_overlay_window<R: Runtime>(
	app: AppHandle<R>,
	label: String,
	width: f64,
	height: f64,
) -> Result<(), String> {
	use tauri::{LogicalSize, Size};

	let window = app
		.get_webview_window(&label)
		.ok_or("Overlay window not found")?;

	window
		.set_size(Size::Logical(LogicalSize::new(width, height)))
		.map_err(|e| e.to_string())?;

	position_overlay_window(&window, width, height)?;

	Ok(())
}

/// Apply macOS window styling to current window (called from frontend when ready)
#[tauri::command]
pub fn apply_macos_styling<R: Runtime>(_app: AppHandle<R>) -> Result<(), String> {
	#[cfg(target_os = "macos")]
	{
		let window = _app
			.get_webview_window(
				&_app
					.webview_windows()
					.keys()
					.last()
					.ok_or("No windows found")?
					.clone(),
			)
			.ok_or("Could not get current window")?;

		match window.ns_window() {
			Ok(ns_window) => unsafe {
				wing_desktop_macos::set_titlebar_style(&ns_window, false);
				Ok(())
			},
			Err(e) => Err(format!("Could not get NSWindow: {}", e)),
		}
	}

	#[cfg(not(target_os = "macos"))]
	Ok(())
}

/// Tauri command to list all open windows
#[tauri::command]
pub async fn list_windows<R: Runtime>(app: AppHandle<R>) -> Result<Vec<String>, String> {
	Ok(app.webview_windows().into_keys().collect())
}

/// Tauri command to position and show context menu with screen boundary detection
#[tauri::command]
pub async fn position_context_menu<R: Runtime>(
	app: AppHandle<R>,
	label: String,
	x: f64,
	y: f64,
	menu_width: f64,
	menu_height: f64,
) -> Result<(), String> {
	let window = app
		.get_webview_window(&label)
		.ok_or("Context menu window not found")?;
	show_menu_at(
		&window,
		monitor_area(&window)?,
		(x, y),
		(menu_width, menu_height),
	)
}

/// Shows the menu window at `cursor`, kept inside `area`, and focuses it.
fn show_menu_at<R: Runtime>(
	window: &WebviewWindow<R>,
	area: MonitorArea,
	cursor: (f64, f64),
	menu_size: (f64, f64),
) -> Result<(), String> {
	use tauri::{PhysicalPosition, Position};

	let (x, y) = clamp_menu_position(cursor, menu_size, area.0, area.1);
	window
		.set_position(Position::Physical(PhysicalPosition::new(x, y)))
		.map_err(|e| e.to_string())?;
	window.show().map_err(|e| e.to_string())?;
	window.set_focus().map_err(|e| e.to_string())
}

/// Apply dark titlebar on Windows using DWM API.
///
/// Sets both `DWMWA_USE_IMMERSIVE_DARK_MODE` (dark window chrome) and
/// `DWMWA_CAPTION_COLOR` (explicit titlebar color) to override the user's
/// Windows accent color setting which would otherwise tint the titlebar.
#[cfg(target_os = "windows")]
pub fn apply_dark_titlebar_pub(window: &WebviewWindow) {
	apply_dark_titlebar(window);
}

#[cfg(target_os = "windows")]
fn apply_dark_titlebar<R: Runtime>(window: &WebviewWindow<R>) {
	#[allow(non_snake_case)]
	mod dwm {
		// DWM attribute constants
		pub const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
		pub const DWMWA_CAPTION_COLOR: u32 = 35;
		pub const DWMWA_BORDER_COLOR: u32 = 34;

		extern "system" {
			pub fn DwmSetWindowAttribute(
				hwnd: isize,
				attr: u32,
				value: *const std::ffi::c_void,
				size: u32,
			) -> i32;
		}
	}

	let Ok(hwnd) = window.hwnd() else {
		tracing::warn!("Failed to get HWND for dark titlebar");
		return;
	};
	let hwnd = hwnd.0 as isize;

	unsafe {
		let set_attr =
			|attr: u32, value: *const std::ffi::c_void, size: u32, name: &'static str| {
				let hr = dwm::DwmSetWindowAttribute(hwnd, attr, value, size);
				if hr < 0 {
					tracing::warn!(attribute = name, hr, "Failed to apply DWM window attribute");
				}
			};

		// Enable immersive dark mode (dark close/minimize/maximize icons)
		let dark_mode: i32 = 1;
		set_attr(
			dwm::DWMWA_USE_IMMERSIVE_DARK_MODE,
			&dark_mode as *const _ as *const std::ffi::c_void,
			std::mem::size_of::<i32>() as u32,
			"DWMWA_USE_IMMERSIVE_DARK_MODE",
		);

		// Force caption color to dark gray — overrides user's accent color
		// COLORREF format is 0x00BBGGRR
		let caption_color: u32 = 0x00_1E_1E_1E; // #1E1E1E in BGR
		set_attr(
			dwm::DWMWA_CAPTION_COLOR,
			&caption_color as *const _ as *const std::ffi::c_void,
			std::mem::size_of::<u32>() as u32,
			"DWMWA_CAPTION_COLOR",
		);

		// Match border color to caption
		set_attr(
			dwm::DWMWA_BORDER_COLOR,
			&caption_color as *const _ as *const std::ffi::c_void,
			std::mem::size_of::<u32>() as u32,
			"DWMWA_BORDER_COLOR",
		);
	}
}

fn focused_explorer(label: &str, focused: bool) -> bool {
	focused && (label == "main" || label.starts_with("explorer-"))
}

/// Check the invoking window on the UI thread so a delayed shortcut cannot close a background window.
#[tauri::command]
pub fn close_focused_explorer<R: Runtime>(window: WebviewWindow<R>) -> Result<(), String> {
	if focused_explorer(window.label(), window.is_focused().unwrap_or(false)) {
		window.close().map_err(|e| e.to_string())?;
	}
	Ok(())
}

/// Keep the daemon and its jobs alive when the last Explorer disappears.
#[tauri::command]
pub fn close_explorers<R: Runtime>(window: WebviewWindow<R>) -> Result<(), String> {
	if !focused_explorer(window.label(), window.is_focused().unwrap_or(false)) {
		return Ok(());
	}
	let windows = window.app_handle().webview_windows();
	if let Some(main) = windows.get("main") {
		main.hide().map_err(|e| e.to_string())?;
	}
	for (label, other) in windows {
		if label.starts_with("explorer-") {
			other.close().map_err(|e| e.to_string())?;
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_the_active_explorer_accepts_close_shortcuts() {
		for label in ["main", "explorer-42"] {
			assert!(focused_explorer(label, true));
			assert!(!focused_explorer(label, false));
		}
		assert!(!focused_explorer("settings-42", true));
	}

	#[test]
	fn a_window_taller_than_the_work_area_shrinks_to_it() {
		// 1400 x 750 inside an 8 x 39 pixel frame, on 1280 x 800 with a 48 pixel taskbar.
		assert_eq!(
			fitted_inner_size((1408, 789), (1400, 750), (1280, 752)),
			Some((1272, 713))
		);
		assert_eq!(
			fitted_inner_size((1408, 789), (1400, 750), (1920, 1032)),
			None
		);
	}

	#[test]
	fn a_shrunk_window_is_centered_on_the_work_area_with_its_frame() {
		// A second monitor at x 1920 whose work area starts below a 32 pixel top panel.
		let area = ((1920, 32), (1280, 768));
		assert_eq!(
			fitted_bounds((1408, 789), (1400, 750), area),
			Some(((1272, 729), (1920, 32)))
		);
		// Only the height is too large: the width keeps its size and the window is centered.
		assert_eq!(
			fitted_bounds((1008, 789), (1000, 750), area),
			Some(((1000, 729), (2056, 32)))
		);
		assert_eq!(fitted_bounds((1008, 700), (1000, 661), area), None);
		// A window system that reports no frame, or an inner size above the outer one,
		// still gets a position inside the area.
		assert_eq!(
			fitted_bounds((1400, 900), (1500, 950), area),
			Some(((1280, 768), (1920, 32)))
		);
	}

	#[test]
	fn fitting_needs_a_monitor_and_resizes_only_a_window_too_large() {
		let app = tauri::test::mock_app();
		let window = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
			.build()
			.unwrap();
		// The mock runtime reports no monitor, as a headless session does.
		fit_to_work_area(&window);
		fit_into(&window, (1408, 789), (1400, 750), ((0, 0), (1280, 752)));
		fit_into(&window, (800, 600), (792, 561), ((0, 0), (1280, 752)));
	}

	#[test]
	fn explorer_url_matches_the_shell_deep_link() {
		assert_eq!(
			explorer_url("/home/me/Música e Fotos"),
			"/explorer?path=%7B%22Physical%22%3A%7B%22device_slug%22%3A%22local%22%2C%22path%22%3A%22%2Fhome%2Fme%2FM%C3%BAsica%20e%20Fotos%22%7D%7D"
		);
	}
}

#[cfg(test)]
#[path = "windows/tests/mod.rs"]
mod window_tests;
