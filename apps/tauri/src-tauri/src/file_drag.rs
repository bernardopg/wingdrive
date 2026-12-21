//! # Dragging Files Out to Other Apps
//!
//! Starts an OS drag carrying `text/uri-list`, so browsers, chat apps, editors
//! and other file managers receive the files. The in-app drag (dnd-kit) hands
//! over to this when the pointer leaves the window. The target can be
//! another application or an independent Explorer window.

#[cfg(target_os = "linux")]
use gtk::{gdk, glib::SignalHandlerId, prelude::*, TargetEntry, TargetFlags, TargetList};
#[cfg(target_os = "linux")]
use std::{cell::RefCell, rc::Rc};

#[tauri::command]
pub async fn start_file_drag<R: tauri::Runtime>(
	window: tauri::WebviewWindow<R>,
	paths: Vec<String>,
) -> Result<(), String> {
	if paths.is_empty() {
		return Err("Nothing to drag".to_string());
	}

	#[cfg(target_os = "linux")]
	{
		drag_on_main_thread(window, paths, begin_gtk_drag).await
	}

	#[cfg(windows)]
	{
		let (tx, rx) = tokio::sync::oneshot::channel();
		let source = window.clone();
		window
			.run_on_main_thread(move || {
				let result = source
					.hwnd()
					.map_err(|err| err.to_string())
					.and_then(|hwnd| windows_drag(hwnd.0, paths).map_err(|err| err.to_string()));
				let _ = tx.send(result);
			})
			.map_err(|err| err.to_string())?;
		rx.await.map_err(|err| err.to_string())?
	}

	#[cfg(not(any(target_os = "linux", windows)))]
	{
		let _ = window;
		Err("Dragging files to other apps is not available on this platform yet".to_string())
	}
}

/// Run on the WebView's OLE thread. Only the confirmed WingDrive job may delete sources.
#[cfg(windows)]
fn windows_drag(hwnd: *mut std::ffi::c_void, paths: Vec<String>) -> ::windows::core::Result<()> {
	use ::windows::{
		core::{Error, HSTRING},
		Win32::{
			Foundation::{E_INVALIDARG, HWND},
			System::{Com::IDataObject, Ole::DROPEFFECT_COPY},
			UI::Shell::{
				Common::ITEMIDLIST, ILFree, SHCreateDataObject, SHDoDragDrop, SHParseDisplayName,
			},
		},
	};

	struct Item(*mut ITEMIDLIST);
	impl Drop for Item {
		fn drop(&mut self) {
			// SHParseDisplayName transfers ownership of the absolute identifier.
			unsafe { ILFree(Some(self.0)) };
		}
	}

	let mut items = Vec::new();
	for path in paths {
		if !std::path::Path::new(&path).is_absolute() || path.contains('\0') {
			return Err(Error::from_hresult(E_INVALIDARG));
		}
		let mut item = std::ptr::null_mut();
		// The wide name remains valid until the shell has parsed it.
		unsafe { SHParseDisplayName(&HSTRING::from(path.as_str()), None, &mut item, 0, None)? };
		items.push(Item(item));
	}
	let ids: Vec<_> = items.iter().map(|i| i.0.cast_const()).collect();
	// A null parent means each PIDL is absolute. The items outlive the modal drag loop.
	unsafe {
		let data: IDataObject = SHCreateDataObject(None, Some(&ids), None)?;
		SHDoDragDrop(Some(HWND(hwnd)), &data, None, DROPEFFECT_COPY)?;
	}
	Ok(())
}

/// Hands the drag to `begin` on the main thread, which owns the GTK window.
#[cfg(target_os = "linux")]
async fn drag_on_main_thread<R: tauri::Runtime>(
	window: tauri::WebviewWindow<R>,
	paths: Vec<String>,
	begin: impl FnOnce(&tauri::WebviewWindow<R>, Vec<String>, &'static str) -> Result<(), String>
		+ Send
		+ 'static,
) -> Result<(), String> {
	let uris = crate::clipboard::file_uris(&paths)?;
	let icon = drag_icon(&paths);
	let (tx, rx) = tokio::sync::oneshot::channel();
	let target = window.clone();
	window
		.run_on_main_thread(move || {
			let _ = tx.send(begin(&target, uris, icon));
		})
		.map_err(|e| format!("Failed to reach the main thread: {e}"))?;
	rx.await
		.map_err(|_| "The drag was dropped before it started".to_string())?
}

/// Icon name shown under the pointer: a folder only for a single folder.
#[cfg(target_os = "linux")]
fn drag_icon(paths: &[String]) -> &'static str {
	if paths.len() == 1 && std::path::Path::new(&paths[0]).is_dir() {
		"folder"
	} else {
		"text-x-generic"
	}
}

#[cfg(target_os = "linux")]
fn begin_gtk_drag<R: tauri::Runtime>(
	window: &tauri::WebviewWindow<R>,
	uris: Vec<String>,
	icon: &str,
) -> Result<(), String> {
	let gtk_window = window.gtk_window().map_err(|e| e.to_string())?;
	drag_from(gtk_window.upcast_ref(), uris, icon).map(|_| ())
}

/// Starts a drag from `widget` that offers `uris` to other apps until it ends.
#[cfg(target_os = "linux")]
fn drag_from(
	widget: &gtk::Widget,
	uris: Vec<String>,
	icon: &str,
) -> Result<gdk::DragContext, String> {
	let targets = TargetList::new(&[TargetEntry::new("text/uri-list", TargetFlags::empty(), 0)]);

	// Both handlers go when the drag ends, dropped or cancelled.
	let handlers: Rc<RefCell<Vec<SignalHandlerId>>> = Rc::default();
	let data_get = widget.connect_drag_data_get(move |_, _, data, _, _| {
		let refs: Vec<&str> = uris.iter().map(String::as_str).collect();
		if !data.set_uris(&refs) {
			tracing::warn!("Drop target rejected the file URI list");
		}
	});
	handlers.borrow_mut().push(data_get);
	let ended = handlers.clone();
	let drag_end = widget.connect_drag_end(move |widget, _| {
		for id in ended.borrow_mut().drain(..) {
			widget.disconnect(id);
		}
	});
	handlers.borrow_mut().push(drag_end);

	let actions = gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK;
	match widget.drag_begin_with_coordinates(&targets, actions, 1, None, -1, -1) {
		Some(context) => {
			context.drag_set_icon_name(icon, 0, 0);
			Ok(context)
		}
		None => {
			for id in handlers.borrow_mut().drain(..) {
				widget.disconnect(id);
			}
			Err("GTK refused to start the drag".to_string())
		}
	}
}

/// Check the destination without creating a probe file before the user approves.
#[tauri::command]
pub async fn drop_target_writable(path: std::path::PathBuf) -> bool {
	tokio::task::spawn_blocking(move || {
		if !path.is_absolute() || !path.is_dir() {
			return false;
		}
		#[cfg(unix)]
		{
			use std::os::unix::ffi::OsStrExt;
			let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
				return false;
			};
			// The CString is alive for the call. The copy job still checks the actual write.
			unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
		}
		#[cfg(not(unix))]
		{
			path.metadata().is_ok_and(|m| !m.permissions().readonly())
		}
	})
	.await
	.unwrap_or(false)
}

#[cfg(all(test, target_os = "linux"))]
#[path = "file_drag/tests/mod.rs"]
mod tests;
