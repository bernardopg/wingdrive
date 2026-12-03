//! The backend on a private session bus: a `dbus-daemon` this test starts, so
//! the user's bus and portal never see it. Skipped where `dbus-daemon` is missing.

use std::collections::HashMap;
use std::time::Duration;

use zbus::{ObjectPath, OwnedVariant as OwnedValue, Variant as Value};

use super::super::portal::{FileChooser, BUS_NAME, OBJECT_PATH};
use super::super::*;
use super::FakeHost;
use crate::test_support::PrivateBus;

const IFACE: &str = "org.freedesktop.impl.portal.FileChooser";

struct Backend {
	bus: PrivateBus,
	host: FakeHost,
	broker: Arc<Broker>,
	_server: zbus::Connection,
	client: zbus::Connection,
}

async fn backend() -> Option<Backend> {
	let Some(bus) = PrivateBus::start() else {
		eprintln!("dbus-daemon unavailable; skipping");
		return None;
	};
	let host = FakeHost::default();
	let broker = Broker::new(host.clone());
	let server = bus
		.builder()
		.serve_at(
			OBJECT_PATH,
			FileChooser::new(broker.clone(), std::env::temp_dir()),
		)
		.name(BUS_NAME)
		.build()
		.await
		.unwrap();
	let client = bus.connect().await;
	Some(Backend {
		bus,
		host,
		broker,
		_server: server,
		client,
	})
}

type Reply = (u32, HashMap<String, OwnedValue>);

/// Calls a FileChooser method the way `xdg-desktop-portal` does.
fn call(
	client: &zbus::Connection,
	method: &'static str,
	handle: &'static str,
	options: HashMap<&'static str, Value<'static>>,
) -> tokio::task::JoinHandle<Reply> {
	let client = client.clone();
	tokio::spawn(async move {
		let reply = client
			.call_method(
				Some(BUS_NAME),
				OBJECT_PATH,
				Some(IFACE),
				method,
				&(
					ObjectPath::try_from(handle).unwrap(),
					"org.example.App",
					"x11:1a",
					"Pick something",
					options,
				),
			)
			.await
			.unwrap();
		reply.body().deserialize::<Reply>().unwrap()
	})
}

async fn shown(host: &FakeHost, count: usize) -> PickerRequest {
	for _ in 0..400 {
		if let Some(request) = host.shown.lock().unwrap().get(count - 1).cloned() {
			return request;
		}
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
	panic!("the picker never opened");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_backend_owns_its_name_and_serves_the_interface() {
	let Some(backend) = backend().await else {
		return;
	};
	let dbus = zbus::fdo::DBusProxy::new(&backend.client).await.unwrap();
	assert!(dbus
		.name_has_owner(BUS_NAME.try_into().unwrap())
		.await
		.unwrap());
	let introspection = zbus::fdo::IntrospectableProxy::builder(&backend.client)
		.destination(BUS_NAME)
		.path(OBJECT_PATH)
		.build()
		.await
		.unwrap()
		.introspect()
		.await
		.unwrap();
	for name in [IFACE, "OpenFile", "SaveFile", "SaveFiles"] {
		assert!(introspection.contains(name), "{name}");
	}
	drop(backend.bus);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_file_returns_the_chosen_uris() {
	let Some(backend) = backend().await else {
		return;
	};
	let dir = tempfile::tempdir().unwrap();
	let file = dir.path().join("photo one.png");
	std::fs::write(&file, "x").unwrap();
	let mut folder = dir.path().as_os_str().as_encoded_bytes().to_vec();
	folder.push(0);
	let task = call(
		&backend.client,
		"OpenFile",
		"/org/freedesktop/portal/desktop/request/1_1/t1",
		HashMap::from([
			("multiple", Value::from(true)),
			("current_folder", Value::from(folder)),
			(
				"filters",
				Value::from(vec![(
					"Images".to_string(),
					vec![(0u32, "*.png".to_string())],
				)]),
			),
		]),
	);
	let request = shown(&backend.host, 1).await;
	assert_eq!(request.mode, PickerMode::Open);
	assert_eq!(request.app_id, "org.example.App");
	assert_eq!(request.parent_window, "x11:1a");
	assert_eq!(request.title, "Pick something");
	assert_eq!(request.start_folder, dir.path());
	assert!(request.options.multiple);
	assert_eq!(request.options.filters[0].globs, ["*.png"]);

	backend
		.broker
		.respond(
			&request.id,
			Selection::Open {
				paths: vec![file.clone()],
				choices: vec![],
				current_filter: Some(0),
			},
		)
		.unwrap();
	let (response, results) = task.await.unwrap();
	assert_eq!(response, 0);
	let uris = Vec::<String>::try_from(results["uris"].try_clone().unwrap()).unwrap();
	assert_eq!(uris, [options::file_uri(&file)]);
	assert!(uris[0].ends_with("photo%20one.png"));
	assert!(results.contains_key("current_filter"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_the_request_cancels_the_picker() {
	let Some(backend) = backend().await else {
		return;
	};
	let handle = "/org/freedesktop/portal/desktop/request/1_1/t2";
	let task = call(
		&backend.client,
		"SaveFile",
		handle,
		HashMap::from([("current_name", Value::from("report.pdf"))]),
	);
	let request = shown(&backend.host, 1).await;
	assert_eq!(request.suggested_name.as_deref(), Some("report.pdf"));

	backend
		.client
		.call_method(
			Some(BUS_NAME),
			handle,
			Some("org.freedesktop.impl.portal.Request"),
			"Close",
			&(),
		)
		.await
		.unwrap();
	let (response, results) = task.await.unwrap();
	assert_eq!(response, 1);
	assert!(results.is_empty());
	assert_eq!(*backend.host.dismissed.lock().unwrap(), [request.id]);

	// The request object goes away with the call.
	let closed_again = backend
		.client
		.call_method(
			Some(BUS_NAME),
			handle,
			Some("org.freedesktop.impl.portal.Request"),
			"Close",
			&(),
		)
		.await;
	assert!(closed_again.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn save_files_and_parallel_requests_answer_independently() {
	let Some(backend) = backend().await else {
		return;
	};
	let dir = tempfile::tempdir().unwrap();
	std::fs::write(dir.path().join("a.txt"), "x").unwrap();
	let names: Vec<Vec<u8>> = vec![b"a.txt\0".to_vec(), b"b.txt\0".to_vec()];
	let first = call(
		&backend.client,
		"SaveFiles",
		"/org/freedesktop/portal/desktop/request/1_1/t3",
		HashMap::from([("files", Value::from(names))]),
	);
	let first_request = shown(&backend.host, 1).await;
	let second = call(
		&backend.client,
		"OpenFile",
		"/org/freedesktop/portal/desktop/request/1_1/t4",
		HashMap::new(),
	);
	let second_request = shown(&backend.host, 2).await;
	assert_ne!(first_request.id, second_request.id);

	backend.broker.cancel(&second_request.id);
	assert_eq!(second.await.unwrap().0, 1);

	backend
		.broker
		.respond(
			&first_request.id,
			Selection::SaveFiles {
				folder: dir.path().into(),
				choices: vec![],
			},
		)
		.unwrap();
	let (response, results) = first.await.unwrap();
	assert_eq!(response, 0);
	let uris = Vec::<String>::try_from(results["uris"].try_clone().unwrap()).unwrap();
	assert_eq!(
		uris,
		[
			options::file_uri(&dir.path().join("a (1).txt")),
			options::file_uri(&dir.path().join("b.txt")),
		]
	);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_options_and_a_failed_window_answer_two() {
	let Some(backend) = backend().await else {
		return;
	};
	let bad = call(
		&backend.client,
		"OpenFile",
		"/org/freedesktop/portal/desktop/request/1_1/t5",
		HashMap::from([("multiple", Value::from("yes"))]),
	);
	assert_eq!(bad.await.unwrap().0, 2);
	assert!(backend.host.shown.lock().unwrap().is_empty());

	let failing = FakeHost {
		fail: true,
		..FakeHost::default()
	};
	let broker = Broker::new(failing);
	let server = backend
		.bus
		.builder()
		.serve_at(OBJECT_PATH, FileChooser::new(broker, std::env::temp_dir()))
		.build()
		.await
		.unwrap();
	let reply = backend
		.client
		.call_method(
			server.unique_name().map(|name| name.to_string()).as_deref(),
			OBJECT_PATH,
			Some(IFACE),
			"OpenFile",
			&(
				ObjectPath::try_from("/org/freedesktop/portal/desktop/request/1_1/t6").unwrap(),
				"",
				"",
				"",
				HashMap::<&str, Value<'_>>::new(),
			),
		)
		.await
		.unwrap();
	assert_eq!(reply.body().deserialize::<Reply>().unwrap().0, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_serves_the_backend_on_the_given_bus() {
	let Some(bus) = PrivateBus::start() else {
		eprintln!("dbus-daemon unavailable; skipping");
		return;
	};
	let broker = Broker::new(FakeHost::default());
	let builder = bus.builder();
	let _server = super::super::portal::connect(builder, broker)
		.await
		.unwrap();
	let client = bus.connect().await;
	let dbus = zbus::fdo::DBusProxy::new(&client).await.unwrap();
	assert!(dbus
		.name_has_owner(BUS_NAME.try_into().unwrap())
		.await
		.unwrap());
}

/// The startup order of `main`: the name is claimed before GTK starts and the
/// window host arrives later. A portal that activates the backend in between
/// sees the name at once, and its call waits for the host instead of failing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_name_is_served_before_the_host_attaches() {
	let Some(bus) = PrivateBus::start() else {
		eprintln!("dbus-daemon unavailable; skipping");
		return;
	};
	let broker = Broker::detached(HOST_WAIT);
	let _server = super::super::portal::connect(bus.builder(), broker.clone())
		.await
		.unwrap();
	let client = bus.connect().await;
	let dbus = zbus::fdo::DBusProxy::new(&client).await.unwrap();
	assert!(dbus
		.name_has_owner(BUS_NAME.try_into().unwrap())
		.await
		.unwrap());

	let pending = call(
		&client,
		"OpenFile",
		"/org/freedesktop/portal/desktop/request/1_1/early",
		HashMap::new(),
	);
	tokio::time::sleep(Duration::from_millis(50)).await;
	assert!(!pending.is_finished(), "the call waits for the host");

	let host = FakeHost::default();
	broker.attach(host.clone());
	let request = shown(&host, 1).await;
	broker.cancel(&request.id);
	let (code, _) = pending.await.unwrap();
	assert_eq!(code, 1);
}

/// `start`, `serve` and `attach` as `main` runs them, in a child process whose
/// session bus, data folders and override the parent sets. The mime table comes
/// from the child's `XDG_DATA_HOME` and `XDG_DATA_DIRS`, not the system's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_backend_starts_from_the_session_environment() {
	use tauri::Manager;

	const FIXTURE: &str = "WINGDRIVE_TEST_FILE_CHOOSER_START";
	let Ok(mode) = std::env::var(FIXTURE) else {
		let Some(bus) = PrivateBus::start() else {
			eprintln!("dbus-daemon unavailable; skipping");
			return;
		};
		let root = tempfile::tempdir().unwrap();
		for (dir, table) in [
			("data/mime", "50:application/x-wingdrive-test:*.wdtest\n"),
			("data-dirs/mime", "50:application/x-wingdrive-test:*.wdt\n"),
		] {
			std::fs::create_dir_all(root.path().join(dir)).unwrap();
			std::fs::write(root.path().join(dir).join("globs2"), table).unwrap();
		}
		let missing_bus = format!("unix:path={}", root.path().join("no-bus").display());
		for (mode, override_value, address) in [
			("off", Some("off"), bus.address()),
			("no-bus", None, missing_bus.as_str()),
			("serves", Some("1"), bus.address()),
		] {
			crate::test_support::run_child_test(
				"file_chooser::tests::bus::the_backend_starts_from_the_session_environment",
				|command| {
					command
						.env(FIXTURE, mode)
						.env("DBUS_SESSION_BUS_ADDRESS", address)
						.env("HOME", root.path())
						.env("XDG_DATA_HOME", root.path().join("data"))
						.env("XDG_DATA_DIRS", root.path().join("data-dirs"))
						.env_remove(OVERRIDE_ENV);
					if let Some(value) = override_value {
						command.env(OVERRIDE_ENV, value);
					}
				},
			);
		}
		return;
	};

	match mode.as_str() {
		"off" => assert!(start().is_none()),
		"no-bus" => {
			// Without a session bus the app goes on without the backend.
			tokio::time::timeout(Duration::from_secs(5), serve(Broker::detached(HOST_WAIT)))
				.await
				.expect("serve gives up when the bus is unreachable");
		}
		_ => {
			let broker = start().expect("the backend starts unless turned off");
			let client = zbus::Connection::session().await.unwrap();
			let dbus = zbus::fdo::DBusProxy::new(&client).await.unwrap();
			tokio::time::timeout(Duration::from_secs(5), async {
				while !dbus
					.name_has_owner(BUS_NAME.try_into().unwrap())
					.await
					.unwrap()
				{
					tokio::time::sleep(Duration::from_millis(20)).await;
				}
			})
			.await
			.expect("the backend claims its name");

			let without = tauri::test::mock_app();
			attach(without.handle(), None);
			assert!(without.try_state::<Arc<Broker>>().is_none());
			let app = tauri::test::mock_app();
			attach(app.handle(), Some(broker.clone()));
			assert!(Arc::ptr_eq(&app.state::<Arc<Broker>>(), &broker));

			let pending = call(
				&client,
				"OpenFile",
				"/org/freedesktop/portal/desktop/request/1_1/started",
				HashMap::from([(
					"filters",
					Value::from(vec![(
						"Tests".to_string(),
						vec![(1u32, "application/x-wingdrive-test".to_string())],
					)]),
				)]),
			);
			let label = format!("{WINDOW_PREFIX}1");
			tokio::time::timeout(Duration::from_secs(5), async {
				while app.get_webview_window(&label).is_none() {
					tokio::time::sleep(Duration::from_millis(5)).await;
				}
			})
			.await
			.expect("the attached host opens the picker window");
			let request = broker.request("1").unwrap();
			// User data comes first, then each data folder.
			assert_eq!(request.options.filters[0].globs, ["*.wdtest", "*.wdt"]);
			broker.cancel("1");
			assert_eq!(pending.await.unwrap().0, 1);
		}
	}
}
