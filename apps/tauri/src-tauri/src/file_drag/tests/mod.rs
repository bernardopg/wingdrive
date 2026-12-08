//! The hand-off from the drag command to GTK, with a recorder in place of GTK.

use std::sync::{Arc, Mutex};

use tauri::{WebviewUrl, WebviewWindowBuilder};

use super::{drag_on_main_thread, start_file_drag};

type Calls = Arc<Mutex<Vec<(String, Vec<String>, &'static str)>>>;

fn window() -> (
	tauri::App<tauri::test::MockRuntime>,
	tauri::WebviewWindow<tauri::test::MockRuntime>,
) {
	let app = tauri::test::mock_app();
	let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
		.build()
		.unwrap();
	(app, window)
}

async fn drag(
	window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
	paths: &[String],
	result: Result<(), String>,
) -> (Result<(), String>, Calls) {
	let calls: Calls = Arc::default();
	let sink = calls.clone();
	let outcome = drag_on_main_thread(window.clone(), paths.to_vec(), move |target, uris, icon| {
		sink.lock()
			.unwrap()
			.push((target.label().to_string(), uris, icon));
		result
	})
	.await;
	(outcome, calls)
}

#[tokio::test]
async fn an_empty_selection_is_refused_before_reaching_gtk() {
	let (_app, window) = window();
	assert_eq!(
		start_file_drag(window, vec![]).await.unwrap_err(),
		"Nothing to drag"
	);
}

#[tokio::test]
async fn gtk_receives_encoded_uris_from_the_source_window() {
	let dir = tempfile::tempdir().unwrap();
	let file = dir.path().join("a b#1.txt");
	std::fs::write(&file, "x").unwrap();
	let file = file.to_string_lossy().into_owned();
	let (_app, window) = window();

	let (outcome, calls) = drag(&window, std::slice::from_ref(&file), Ok(())).await;
	outcome.unwrap();
	let calls = calls.lock().unwrap();
	let (label, uris, icon) = &calls[0];
	assert_eq!(label, "main");
	assert_eq!(*icon, "text-x-generic");
	assert_eq!(uris.len(), 1);
	assert!(uris[0].starts_with("file:///"), "{}", uris[0]);
	assert!(uris[0].ends_with("/a%20b%231.txt"), "{}", uris[0]);
	assert_eq!(
		tauri::Url::parse(&uris[0]).unwrap().to_file_path().unwrap(),
		std::path::PathBuf::from(file)
	);
}

/// Only a single folder shows the folder icon; mixed or multiple items, and
/// paths that vanished, show a generic file.
#[tokio::test]
async fn the_drag_icon_follows_the_selection() {
	let dir = tempfile::tempdir().unwrap();
	let folder = dir.path().to_string_lossy().into_owned();
	let file = dir.path().join("f.txt");
	std::fs::write(&file, "x").unwrap();
	let file = file.to_string_lossy().into_owned();
	let missing = dir.path().join("gone").to_string_lossy().into_owned();
	let (_app, window) = window();

	for (paths, expected) in [
		(vec![folder.clone()], "folder"),
		(vec![folder.clone(), folder.clone()], "text-x-generic"),
		(vec![folder, file], "text-x-generic"),
		(vec![missing], "text-x-generic"),
	] {
		let (outcome, calls) = drag(&window, &paths, Ok(())).await;
		outcome.unwrap();
		assert_eq!(calls.lock().unwrap()[0].2, expected, "{paths:?}");
		assert_eq!(calls.lock().unwrap()[0].1.len(), paths.len());
	}
}

#[tokio::test]
async fn relative_paths_and_gtk_failures_return_errors() {
	let (_app, window) = window();
	let (outcome, calls) = drag(&window, &["/tmp/ok".into(), "relative.txt".into()], Ok(())).await;
	assert_eq!(
		outcome.unwrap_err(),
		"Clipboard path must be absolute: relative.txt"
	);
	assert!(calls.lock().unwrap().is_empty());

	let (outcome, calls) = drag(
		&window,
		&["/tmp/ok".into()],
		Err("GTK refused to start the drag".into()),
	)
	.await;
	assert_eq!(outcome.unwrap_err(), "GTK refused to start the drag");
	assert_eq!(calls.lock().unwrap().len(), 1);
}

/// Runs the main loop until `done` holds, for at most five seconds.
fn settle(done: impl Fn() -> bool) {
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	while !done() && std::time::Instant::now() < deadline {
		while gtk::events_pending() {
			gtk::main_iteration();
		}
		std::thread::sleep(std::time::Duration::from_millis(10));
	}
}

#[test]
#[ignore = "needs a display"]
fn a_real_gtk_drag_offers_uris_and_drops_its_handlers_when_it_ends() {
	use gtk::{
		glib::{prelude::StaticType, signal::signal_has_handler_pending, subclass::SignalId},
		prelude::*,
	};

	const CHILD_ENV: &str = "WINGDRIVE_TEST_GTK_DRAG_CHILD";
	if std::env::var_os(CHILD_ENV).is_none() {
		crate::test_support::run_on_private_display(
			"file_drag::tests::a_real_gtk_drag_offers_uris_and_drops_its_handlers_when_it_ends",
			CHILD_ENV,
		);
		return;
	}

	gtk::init().unwrap();
	let window = gtk::Window::new(gtk::WindowType::Toplevel);
	window.show_all();
	settle(|| window.is_visible() && window.is_realized());
	let widget: &gtk::Widget = window.upcast_ref();
	let pending = |name: &str| {
		let signal = SignalId::lookup(name, gtk::Widget::static_type()).unwrap();
		signal_has_handler_pending(widget, signal, None, true)
	};
	assert!(!pending("drag-data-get") && !pending("drag-end"));

	let context = super::drag_from(
		widget,
		vec!["file:///tmp/a%20b.txt".to_string()],
		"text-x-generic",
	)
	.expect("GTK starts the drag on a mapped window");
	let targets: Vec<String> = context
		.list_targets()
		.iter()
		.map(|target| target.name().to_string())
		.collect();
	assert_eq!(targets, ["text/uri-list"]);
	assert_eq!(context.drag_get_source_widget().as_ref(), Some(widget));
	assert!(
		pending("drag-data-get") && pending("drag-end"),
		"the drag serves the URIs while it runs"
	);

	context.drag_cancel();
	settle(|| !pending("drag-end"));
	assert!(
		!pending("drag-data-get") && !pending("drag-end"),
		"a cancelled drag leaves no handler on the window"
	);
}
