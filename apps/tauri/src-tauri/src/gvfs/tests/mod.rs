use super::*;

#[test]
fn mount_listing_does_not_take_attributes_from_a_neighboring_drive() {
	let listing = "Volume(0): Incomplete\n  activation_root=smb://nas/incomplete\nDrive(1): Neighbor\n  can_mount=1\nVolume(1): Ready\n  can_mount=1\n  activation_root=sftp://nas/ready\n";
	assert_eq!(
		parse_mountable(listing),
		[MountableVolume {
			name: "Ready".into(),
			uri: "sftp://nas/ready".into()
		}]
	);
}

#[test]
fn fuse_listing_sorts_labels_without_changing_mount_paths() {
	let root = tempfile::tempdir().unwrap();
	for folder in ["sftp:host=Zebra", "smb-share:host=nas,share=alpha%20Docs"] {
		std::fs::create_dir(root.path().join(folder)).unwrap();
	}
	let mounts = list_in(root.path());
	assert_eq!(
		mounts[0].path,
		root.path()
			.join("smb-share:host=nas,share=alpha%20Docs")
			.to_string_lossy()
	);
	assert_eq!(
		mounts[1].path,
		root.path().join("sftp:host=Zebra").to_string_lossy()
	);
	assert_eq!(
		mounts.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
		["alpha Docs on nas (SMB)", "Zebra (SFTP)"]
	);
	for mount in mounts {
		assert_eq!(
			std::path::Path::new(&mount.path).parent(),
			Some(root.path())
		);
		assert!(std::path::Path::new(&mount.path).is_dir());
	}
}

/// Each gvfs backend shows under the name users know it by; an unknown one keeps
/// its scheme, and a mount without a host shows only the label.
#[test]
fn mount_labels_name_each_backend() {
	for (folder, name) in [
		("ftp:host=files", "files (FTP)"),
		("ftps:host=files", "files (FTP)"),
		("dav:host=cloud", "cloud (WebDAV)"),
		("davs:host=cloud,user=me", "me on cloud (WebDAV)"),
		("mtp:host=Pixel", "Pixel (Phone)"),
		("gphoto2:host=Canon", "Canon (Camera)"),
		("afc:host=00008030", "00008030 (iPhone)"),
		("nfs:host=nas", "nas (NFS)"),
		(
			"archive:host=file%3A%2F%2F%2Ftmp%2Fa.zip",
			"file:///tmp/a.zip (archive)",
		),
		("mtp", "Phone"),
		("google-drive", "google-drive"),
	] {
		let mount = describe(folder);
		assert_eq!(mount.name, name, "{folder}");
		assert_eq!(mount.kind, folder.split(':').next().unwrap());
		assert!(mount.path.is_empty());
	}
}

#[test]
fn mount_labels_decode_complete_utf8_and_keep_invalid_escapes() {
	assert_eq!(
		describe("sftp:host=nas,user=Jos%C3%A9").name,
		"José on nas (SFTP)"
	);
	for (input, expected) in [
		("user%", "user%"),
		("user%A", "user%A"),
		("user%+A", "user%+A"),
		("user%XY", "user%XY"),
		("user%40host", "user@host"),
	] {
		assert_eq!(percent_decode(input), expected, "{input}");
	}
}

#[test]
fn mount_listing_selects_unmounted_volumes_at_multiple_drive_levels() {
	let listing = "\
Drive(0): Drive A
  Volume(0): Empty URI
    can_mount=1
  Volume(1): Already mounted
    activation_root=smb://server/mounted
    can_mount=1
    Mount(0): Already mounted
  Volume(2): Shared documents
    activation_root=smb://server/docs
    can_mount=1
Drive(1): Drive B
  Volume(0): Phone
    activation_root=mtp://phone/
    can_mount=1
  Volume(1): Disabled
    activation_root=sftp://disabled/
    can_mount=0
";
	assert_eq!(
		parse_mountable(listing),
		vec![
			MountableVolume {
				name: "Shared documents".into(),
				uri: "smb://server/docs".into(),
			},
			MountableVolume {
				name: "Phone".into(),
				uri: "mtp://phone/".into(),
			},
		]
	);
}

#[tokio::test]
async fn mount_and_unmount_reject_input_before_running_gio() {
	let error = mount_network_location("  server/share ".into(), None)
		.await
		.unwrap_err();
	assert!(error.starts_with("Enter an address"), "{error}");
	for path in ["/tmp/gvfs/sftp:host=x", "/", "relative"] {
		assert_eq!(
			unmount_network_location(path.into()).await.unwrap_err(),
			"Not a network location"
		);
	}
}

/// `sh -c script` standing in for `gio mount`; `$0` is the URI.
fn mount_script(script: &str) -> std::process::Command {
	let mut command = std::process::Command::new("sh");
	command.args(["-c", script, "sftp://server/"]);
	command
}

#[tokio::test]
async fn mount_reports_gio_results_and_answers_the_password_prompt() {
	use std::time::Duration;

	use super::run_mount_command;

	async fn run(script: &str, password: Option<&str>) -> Result<(), String> {
		run_mount_command(
			mount_script(script),
			"sftp://server/",
			password,
			Duration::from_secs(10),
		)
		.await
	}
	run("exit 0", None).await.unwrap();
	// The password is the only line gio reads from stdin.
	run("read line; [ \"$line\" = secret ]", Some("secret"))
		.await
		.unwrap();
	assert!(run("read line; [ \"$line\" = secret ]", Some("wrong"))
		.await
		.is_err());
	// A location that is already mounted is what the caller wanted.
	run(
		"echo 'gio: sftp://server/: Location is already mounted' >&2; exit 2",
		None,
	)
	.await
	.unwrap();
	assert_eq!(
		run(
			"echo 'first' >&2; echo 'gio: sftp://server/: Permission denied' >&2; exit 2",
			None
		)
		.await
		.unwrap_err(),
		"sftp://server/: Permission denied"
	);
	assert_eq!(
		run("exit 1", None).await.unwrap_err(),
		"Could not mount sftp://server/"
	);
}

#[tokio::test]
async fn mount_gives_up_on_a_prompt_that_never_ends() {
	use std::time::Duration;

	let error = super::run_mount_command(
		mount_script("exec sleep 30"),
		"sftp://server/",
		None,
		Duration::from_millis(200),
	)
	.await
	.unwrap_err();
	assert_eq!(error, "Timed out connecting to sftp://server/");
	let error = super::run_mount_command(
		std::process::Command::new("/nonexistent/gio"),
		"sftp://server/",
		None,
		Duration::from_secs(1),
	)
	.await
	.unwrap_err();
	assert!(error.starts_with("gio is not available"), "{error}");
}

#[tokio::test]
async fn mount_drains_diagnostics_before_the_child_exits() {
	let script = "head -c 262144 /dev/zero >&2; printf '\ngio: Permission denied\n' >&2; exit 1";
	let error = run_mount_command(
		mount_script(script),
		"sftp://fixture.invalid/",
		None,
		Duration::from_secs(3),
	)
	.await
	.unwrap_err();
	assert_eq!(error, "Permission denied");
}

#[tokio::test]
async fn mountable_listing_distinguishes_a_failed_command_from_an_empty_list() {
	assert!(list_mountable_command(mount_script("exit 0"))
		.await
		.unwrap()
		.is_empty());
	let result = list_mountable_command(mount_script(
		"printf 'gio: volume monitor unavailable\\n' >&2; exit 1",
	))
	.await;
	assert_eq!(result.unwrap_err(), "volume monitor unavailable");
	let error = list_mountable_command(mount_script("exit 2"))
		.await
		.unwrap_err();
	assert!(
		error.contains("gio mount -li failed") && error.contains("2"),
		"{error}"
	);
	let error = list_mountable_command(Command::new("/nonexistent/gio"))
		.await
		.unwrap_err();
	assert!(error.starts_with("gio is not available:"), "{error}");
}

#[tokio::test]
async fn network_commands_use_gio_and_the_session_mount_directory() {
	use std::os::unix::fs::PermissionsExt;

	const FIXTURE: &str = "WINGDRIVE_TEST_GVFS_RUNTIME";
	if let Some(runtime) = std::env::var_os(FIXTURE) {
		let gvfs = PathBuf::from(runtime).join("gvfs");
		assert!(list_network_mounts().is_empty());
		assert_eq!(
			list_mountable_volumes().await.unwrap(),
			[MountableVolume {
				name: "Fixture phone".into(),
				uri: "mtp://fixture/".into(),
			}]
		);

		let mount = mount_network_location(" sftp://fixture/docs ".into(), Some("fixture".into()))
			.await
			.unwrap();
		let path = gvfs.join("sftp:host=fixture,user=guest");
		assert_eq!(mount.name, "guest on fixture (SFTP)");
		assert_eq!(Path::new(&mount.path), path);
		assert_eq!(list_network_mounts(), std::slice::from_ref(&mount));
		assert_eq!(
			mount_network_location("sftp://fixture/docs".into(), None)
				.await
				.unwrap(),
			mount
		);

		assert_eq!(
			unmount_network_location(gvfs.join("missing").to_string_lossy().into_owned())
				.await
				.unwrap_err(),
			"No such mount"
		);
		unmount_network_location(mount.path).await.unwrap();
		assert!(!path.exists());
		assert_eq!(
			mount_network_location("sftp://fixture/missing".into(), None)
				.await
				.unwrap_err(),
			"Mounted, but the location did not appear under gvfs"
		);
		return;
	}

	let runtime = tempfile::tempdir().unwrap();
	std::fs::create_dir(runtime.path().join("gvfs")).unwrap();
	let gio = runtime.path().join("gio");
	std::fs::write(
		&gio,
		r#"#!/bin/sh
[ "$1" = mount ] || exit 2
case "$2" in
	-li) printf 'Volume(0): Fixture phone\n  activation_root=mtp://fixture/\n  can_mount=1\n' ;;
	-u) /usr/bin/rmdir -- "$3" 2>/dev/null || { printf 'gio: No such mount\n' >&2; exit 1; } ;;
	sftp://fixture/docs)
		mount="$XDG_RUNTIME_DIR/gvfs/sftp:host=fixture,user=guest"
		if [ -d "$mount" ]; then printf 'gio: Location already mounted\n' >&2; exit 1; fi
		IFS= read -r password && [ "$password" = fixture ] && /usr/bin/mkdir -- "$mount"
		;;
	sftp://fixture/missing) exit 0 ;;
	*) exit 2 ;;
esac
"#,
	)
	.unwrap();
	std::fs::set_permissions(&gio, std::fs::Permissions::from_mode(0o700)).unwrap();
	crate::test_support::run_child_test(
		"gvfs::contract_tests::network_commands_use_gio_and_the_session_mount_directory",
		|command| {
			command
				.env(FIXTURE, runtime.path())
				.env("XDG_RUNTIME_DIR", runtime.path())
				.env("PATH", runtime.path())
				.env_remove("APPDIR");
		},
	);
}
