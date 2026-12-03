use super::super::{claim_name, OpenRequest, BUS_NAME, OBJECT_PATH};
use crate::test_support::PrivateBus;

#[tokio::test]
async fn private_bus_dispatches_folders_items_and_properties() {
	let Some(bus) = PrivateBus::start() else {
		eprintln!("dbus-daemon unavailable; skipping FileManager1 contract test");
		return;
	};
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("report space.txt");
	std::fs::write(&path, "report").unwrap();
	let uris = vec![
		tauri::Url::from_directory_path(dir.path())
			.unwrap()
			.to_string(),
		tauri::Url::from_file_path(&path).unwrap().to_string(),
	];
	let selected = OpenRequest {
		directory: dir.path().to_path_buf(),
		select: Some(path),
	};
	let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
	let _server = claim_name(bus.builder(), move |requests| {
		tx.send(requests).unwrap();
	})
	.await
	.unwrap();
	let client = bus.connect().await;
	let proxy = zbus::Proxy::new(&client, BUS_NAME, OBJECT_PATH, BUS_NAME)
		.await
		.unwrap();

	for method in ["ShowFolders", "ShowItems", "ShowItemProperties"] {
		proxy.call::<_, _, ()>(method, &(&uris, "")).await.unwrap();
		let requests = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
			.await
			.unwrap()
			.unwrap();
		let expected_first = if method == "ShowFolders" {
			OpenRequest {
				directory: dir.path().to_path_buf(),
				select: None,
			}
		} else {
			OpenRequest {
				directory: dir.path().parent().unwrap().to_path_buf(),
				select: Some(dir.path().to_path_buf()),
			}
		};
		assert_eq!(requests, [expected_first, selected.clone()]);
	}
}

/// `serve` in a child process whose session bus, XDG folders and override are
/// set by the parent: the user's bus and file manager settings never change.
#[tokio::test]
async fn serve_claims_the_name_only_while_wingdrive_is_the_file_manager() {
	use std::time::Duration;

	use tauri::Manager;

	use super::super::serve;
	use crate::launch::{take_open_requests, PendingOpenRequests};

	const FIXTURE: &str = "WINGDRIVE_TEST_FILEMANAGER1_SERVE";
	const DEFAULT: &str = "WINGDRIVE_TEST_FILEMANAGER1_DEFAULT";
	let Ok(mode) = std::env::var(FIXTURE) else {
		let Some(bus) = PrivateBus::start() else {
			eprintln!("dbus-daemon unavailable; skipping FileManager1 serve test");
			return;
		};
		let root = tempfile::tempdir().unwrap();
		let applications = root.path().join("data/applications");
		std::fs::create_dir_all(&applications).unwrap();
		std::fs::create_dir_all(root.path().join("config")).unwrap();
		for id in ["wingdrive", "org.kde.dolphin"] {
			std::fs::write(
				applications.join(format!("{id}.desktop")),
				format!("[Desktop Entry]\nType=Application\nName={id}\nExec={id} %U\nMimeType=inode/directory;\n"),
			)
			.unwrap();
		}
		let missing_bus = format!("unix:path={}", root.path().join("no-bus").display());
		for (mode, default, override_value, address) in [
			("declined", "org.kde.dolphin.desktop", None, bus.address()),
			(
				"no-bus",
				"org.kde.dolphin.desktop",
				Some("1"),
				missing_bus.as_str(),
			),
			("serves", "wingdrive.desktop", None, bus.address()),
		] {
			std::fs::write(
				root.path().join("config/mimeapps.list"),
				format!("[Default Applications]\ninode/directory={default}\n"),
			)
			.unwrap();
			crate::test_support::run_child_test(
				"filemanager1::tests::private_bus::serve_claims_the_name_only_while_wingdrive_is_the_file_manager",
				|command| {
					command
						.env(FIXTURE, mode)
						.env(DEFAULT, default)
						.env("DBUS_SESSION_BUS_ADDRESS", address)
						.env("HOME", root.path())
						.env("XDG_CONFIG_HOME", root.path().join("config"))
						.env("XDG_CONFIG_DIRS", root.path().join("config-dirs"))
						.env("XDG_DATA_HOME", root.path().join("data"))
						.env("XDG_DATA_DIRS", root.path().join("data-dirs"))
						.env_remove("XDG_CURRENT_DESKTOP")
						.env_remove(super::super::OVERRIDE_ENV);
					if let Some(value) = override_value {
						command.env(super::super::OVERRIDE_ENV, value);
					}
				},
			);
		}
		return;
	};

	assert_eq!(
		file_opening_linux::default_app_for_mime("inode/directory").as_deref(),
		Some(std::env::var(DEFAULT).unwrap().as_str())
	);
	let app = tauri::test::mock_app();
	app.manage(PendingOpenRequests::new(vec![]));
	if mode != "serves" {
		// Another file manager keeps the name, and a missing bus only costs the integration.
		tokio::time::timeout(Duration::from_secs(5), serve(app.handle().clone()))
			.await
			.expect("serve returns when it does not own the name");
		return;
	}

	let server = tokio::spawn(serve(app.handle().clone()));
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
	.expect("WingDrive claims FileManager1 as the default file manager");

	let dir = tempfile::tempdir().unwrap();
	let proxy = zbus::Proxy::new(&client, BUS_NAME, OBJECT_PATH, BUS_NAME)
		.await
		.unwrap();
	let uris = vec![tauri::Url::from_directory_path(dir.path())
		.unwrap()
		.to_string()];
	proxy
		.call::<_, _, ()>("ShowFolders", &(&uris, ""))
		.await
		.unwrap();
	assert_eq!(
		take_open_requests(app.state()),
		[OpenRequest {
			directory: dir.path().to_path_buf(),
			select: None,
		}]
	);
	assert!(!server.is_finished(), "the name is held while the app runs");
	server.abort();
}
