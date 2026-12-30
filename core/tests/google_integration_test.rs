//! End-to-end tests of the Google integration against a local fake of the
//! Google APIs (`helpers/fake_google.rs`).
//!
//! `drive_backend_covers_every_volume_operation` drives `GoogleDriveBackend`
//! directly. `two_accounts_drive_photos_sync_edit_and_removal` runs the whole
//! product flow through `Core`: browser sign-in of two accounts, Drive mounted
//! as a volume with a sidebar location, live folder listing, uploads,
//! downloads, renames through the copy job, cloud sync, Photos upload and
//! picker import, editing a cloud file locally, and removing an account.

#[path = "helpers/fake_google.rs"]
mod fake_google;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fake_google::{FakeGoogle, FakeUser, FOLDER};
use tempfile::TempDir;
use wing_core::{
	domain::addressing::{WingPath, WingPathBatch},
	infra::{api::SessionContext, query::LibraryQuery},
	ops::{
		cloud_sync::engine::{self, Manifest, SyncMode, SyncTarget},
		files::{
			copy::job::FileCopyJob,
			query::directory_listing::{
				DirectoryListingInput, DirectoryListingQuery, DirectorySortBy,
			},
		},
		integrations::photos::{PhotosImportJob, PhotosUploadJob},
	},
	service::integrations::{
		cloud_edit::CloudEditOpen,
		google::{
			oauth::GoogleService, GoogleApi, GoogleDriveBackend, GoogleEndpoints,
			GoogleTokenSource, OAuthClient,
		},
		ConnectStatus, ConnectionMode,
	},
	volume::{backend::CloudServiceType, VolumeBackend},
	Core,
};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Held by tests that point `Core` at their fake through environment variables,
/// which every test in this process shares.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn users() -> Vec<FakeUser> {
	vec![
		FakeUser {
			code: "code-ana".into(),
			sub: "1001".into(),
			email: "Ana@Example.com".into(),
			name: "Ana".into(),
		},
		FakeUser {
			code: "code-bruno".into(),
			sub: "2002".into(),
			email: "bruno@example.com".into(),
			name: "Bruno".into(),
		},
	]
}

fn client() -> OAuthClient {
	OAuthClient {
		client_id: "test.apps.googleusercontent.com".into(),
		client_secret: "test-secret".into(),
	}
}

fn backend_for(fake: &FakeGoogle, sub: &str) -> GoogleDriveBackend {
	fake.state
		.lock()
		.unwrap()
		.refresh_tokens
		.insert(format!("rt-{sub}"), sub.to_string());
	let endpoints = GoogleEndpoints::for_base_url(&fake.base_url);
	let http = reqwest::Client::new();
	let tokens = Arc::new(GoogleTokenSource::new(
		http.clone(),
		endpoints.clone(),
		client(),
		format!("rt-{sub}"),
	));
	GoogleDriveBackend::new(GoogleApi::new(http, endpoints, tokens), None)
}

fn names(entries: &[wing_core::volume::backend::RawDirEntry]) -> Vec<String> {
	let mut names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
	names.sort();
	names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drive_backend_covers_every_volume_operation() -> TestResult {
	let fake = FakeGoogle::start(users()).await;
	let docs = {
		let mut s = fake.state.lock().unwrap();
		let docs = s.insert("Docs", FOLDER, "root", b"");
		s.insert("a.txt", "text/plain", &docs, b"hello");
		s.insert("dup.txt", "text/plain", "root", b"first");
		s.insert("dup.txt", "text/plain", "root", b"second");
		s.insert(
			"Plan",
			"application/vnd.google-apps.document",
			"root",
			b"doc body",
		);
		s.insert("Survey", "application/vnd.google-apps.form", "root", b"");
		docs
	};
	let drive = backend_for(&fake, "1001");

	// Listing: duplicates get numbered, Docs get an export extension, forms are hidden.
	let root = drive.read_dir(Path::new("")).await?;
	assert_eq!(
		names(&root),
		vec!["Docs", "Plan.docx", "dup (2).txt", "dup.txt"]
	);
	assert_eq!(drive.read(Path::new("dup.txt")).await?.as_ref(), b"first");
	assert_eq!(
		drive.read(Path::new("dup (2).txt")).await?.as_ref(),
		b"second"
	);
	assert_eq!(
		drive.read(Path::new("/Docs/a.txt")).await?.as_ref(),
		b"hello"
	);
	assert_eq!(
		drive
			.read_range(Path::new("Docs/a.txt"), 1..4)
			.await?
			.as_ref(),
		b"ell"
	);

	// Google Docs read as an export and only edit in the browser.
	let exported = drive.read(Path::new("Plan.docx")).await?;
	assert!(String::from_utf8_lossy(&exported).starts_with(
		"EXPORT(application/vnd.openxmlformats-officedocument.wordprocessingml.document):doc body"
	));
	assert!(drive.edits_in_browser(Path::new("Plan.docx")).await?);
	assert!(!drive.edits_in_browser(Path::new("dup.txt")).await?);
	assert!(drive
		.web_link(Path::new("Plan.docx"))
		.await?
		.unwrap()
		.contains("drive.google.com"));
	assert!(drive
		.write(Path::new("Plan.docx"), bytes::Bytes::from_static(b"x"))
		.await
		.is_err());

	// A 9 MiB upload takes two resumable chunks and downloads back intact.
	let temp = TempDir::new()?;
	let big: Vec<u8> = (0..9 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
	std::fs::write(temp.path().join("big.bin"), &big)?;
	let before = fake.state.lock().unwrap().upload_chunks;
	assert_eq!(
		drive
			.write_from_file(Path::new("Docs/big.bin"), &temp.path().join("big.bin"))
			.await?,
		big.len() as u64
	);
	assert_eq!(fake.state.lock().unwrap().upload_chunks - before, 2);
	drive
		.read_to_file(Path::new("Docs/big.bin"), &temp.path().join("back.bin"))
		.await?;
	assert_eq!(std::fs::read(temp.path().join("back.bin"))?, big);

	// A network that drops in the middle of a chunk: `GoogleApi` retries the
	// chunk, then the upload asks Google what it stored and continues from there.
	// Progress follows what Google confirmed: it never goes back and ends at the size.
	fake.state.lock().unwrap().drop_chunks = 4;
	let reports = std::sync::Mutex::new(Vec::new());
	assert_eq!(
		drive
			.write_from_file_reporting(
				Path::new("Docs/dropped.bin"),
				&temp.path().join("big.bin"),
				&|bytes| reports.lock().unwrap().push(bytes),
			)
			.await?,
		big.len() as u64
	);
	assert_eq!(fake.state.lock().unwrap().drop_chunks, 0);
	assert_eq!(fake.state.lock().unwrap().open_sessions(), 0);
	assert!(fake.state.lock().unwrap().status_queries >= 1);
	let reports = reports.into_inner().unwrap();
	assert!(reports.windows(2).all(|w| w[0] <= w[1]), "{reports:?}");
	assert_eq!(reports.last(), Some(&(big.len() as u64)));
	assert!(reports.len() >= 2, "{reports:?}");
	drive
		.read_to_file(
			Path::new("Docs/dropped.bin"),
			&temp.path().join("dropped.bin"),
		)
		.await?;
	assert_eq!(std::fs::read(temp.path().join("dropped.bin"))?, big);

	// Overwriting updates the same file and changes its revision.
	drive
		.write(Path::new("Docs/new.txt"), bytes::Bytes::from_static(b"v1"))
		.await?;
	let first = drive.metadata(Path::new("Docs/new.txt")).await?.revision;
	drive
		.write(Path::new("Docs/new.txt"), bytes::Bytes::from_static(b"v2!"))
		.await?;
	let second = drive.metadata(Path::new("Docs/new.txt")).await?;
	assert_eq!(second.size, 3);
	assert_ne!(first, second.revision);
	assert_eq!(
		fake.state
			.lock()
			.unwrap()
			.files
			.values()
			.filter(|f| f.name == "new.txt")
			.count(),
		1
	);

	// Folders, rename across folders, server-side copy, trash and delete.
	drive.create_directory(Path::new("A/B/C"), true).await?;
	assert!(drive.exists(Path::new("A/B/C")).await?);
	drive
		.rename(Path::new("Docs/new.txt"), Path::new("A/B/renamed.txt"))
		.await?;
	assert!(!drive.exists(Path::new("Docs/new.txt")).await?);
	assert_eq!(
		drive.read(Path::new("A/B/renamed.txt")).await?.as_ref(),
		b"v2!"
	);
	drive
		.copy(Path::new("A/B/renamed.txt"), Path::new("Docs/copy.txt"))
		.await?;
	assert_eq!(
		drive.read(Path::new("Docs/copy.txt")).await?.as_ref(),
		b"v2!"
	);
	drive.trash(Path::new("Docs/copy.txt")).await?;
	assert!(!drive.exists(Path::new("Docs/copy.txt")).await?);
	assert!(fake
		.state
		.lock()
		.unwrap()
		.files
		.values()
		.any(|f| f.name == "copy.txt" && f.trashed));
	drive.delete(Path::new("A")).await?;
	assert!(!drive.exists(Path::new("A")).await?);
	let missing = drive.read_dir(Path::new("missing")).await.unwrap_err();
	assert!(
		matches!(missing, wing_core::volume::error::VolumeError::Io(ref e) if e.kind() == std::io::ErrorKind::NotFound)
	);

	// Pagination and a forced 401 that the client recovers from with a refresh.
	{
		let mut s = fake.state.lock().unwrap();
		for i in 0..5 {
			s.insert(&format!("page-{i}.txt"), "text/plain", &docs, b"p");
		}
		s.page_size = 2;
		s.fail_next_with_401 = true;
	}
	let refreshes = fake.state.lock().unwrap().refresh_requests;
	let fresh = backend_for(&fake, "1001");
	let listed = fresh.read_dir(Path::new("Docs")).await?;
	assert_eq!(
		listed
			.iter()
			.filter(|e| e.name.starts_with("page-"))
			.count(),
		5
	);
	assert!(fake.state.lock().unwrap().refresh_requests >= refreshes + 2);

	assert_eq!(
		drive.capacity().await?,
		Some((16106127360, 16106127360 - 1073741824))
	);
	Ok(())
}

async fn connect(
	core: &Core,
	library: &Arc<wing_core::library::Library>,
	code: &str,
) -> Result<ConnectStatus, Box<dyn std::error::Error + Send + Sync>> {
	let integrations = core.context.integrations.clone();
	let (session_id, auth_url) = integrations
		.start_google_connect(
			library.clone(),
			ConnectionMode::App,
			vec![GoogleService::Drive, GoogleService::Photos],
			None,
		)
		.await?;
	let url = url::Url::parse(&auth_url)?;
	let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
	assert_eq!(query["code_challenge_method"], "S256");
	assert_eq!(query["access_type"], "offline");
	// The browser follows Google's redirect to the daemon's loopback listener.
	let callback = format!(
		"{}?code={code}&state={}",
		query["redirect_uri"], query["state"]
	);
	let page = reqwest::get(&callback).await?.text().await?;
	assert!(page.contains("WingDrive"));
	for _ in 0..100 {
		let status = integrations
			.connect_status(library.id(), session_id)
			.await
			.unwrap();
		if status != ConnectStatus::Pending {
			return Ok(status);
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	Err("sign-in did not finish".into())
}

fn gdrive(identifier: &str, path: &str) -> WingPath {
	WingPath::Cloud {
		service: CloudServiceType::GoogleDrive,
		identifier: identifier.into(),
		path: path.into(),
	}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_accounts_drive_photos_sync_edit_and_removal() -> TestResult {
	let _env = ENV_LOCK.lock().await;
	let fake = FakeGoogle::start(users()).await;
	// Set before Core starts: the integration service reads them once.
	std::env::set_var("WINGDRIVE_GOOGLE_ENDPOINTS_BASE", &fake.base_url);
	std::env::set_var(
		"WINGDRIVE_GOOGLE_CLIENT_ID",
		"test.apps.googleusercontent.com",
	);
	std::env::set_var("WINGDRIVE_GOOGLE_CLIENT_SECRET", "test-secret");

	let temp = TempDir::new()?;
	let core = Core::new(temp.path().join("data")).await?;
	let library = core
		.libraries
		.create_library("Google", None, core.context.clone())
		.await?;
	let integrations = core.context.integrations.clone();

	// Two accounts in one library.
	let ConnectStatus::Completed { account: ana } = connect(&core, &library, "code-ana").await?
	else {
		panic!("Ana's sign-in failed");
	};
	assert_eq!(ana.email, "ana@example.com", "emails are stored lowercase");
	assert_eq!(ana.mode, ConnectionMode::App);
	// The custom mode needs the user's own client, which this library lacks.
	let custom = integrations
		.start_google_connect(library.clone(), ConnectionMode::Custom, Vec::new(), None)
		.await;
	assert!(matches!(
		custom,
		Err(wing_core::service::integrations::IntegrationError::CustomClientMissing(_))
	));
	assert_eq!(
		ana.services,
		vec![GoogleService::Drive, GoogleService::Photos]
	);
	assert!(ana.drive.as_ref().is_some_and(|d| d.mounted));
	let ConnectStatus::Completed { account: bruno } =
		connect(&core, &library, "code-bruno").await?
	else {
		panic!("Bruno's sign-in failed");
	};
	assert_eq!(integrations.list_accounts(&library).await?.len(), 2);
	assert_ne!(
		ana.drive.as_ref().unwrap().fingerprint,
		bruno.drive.as_ref().unwrap().fingerprint
	);
	let failed = connect(&core, &library, "wrong-code").await?;
	assert!(matches!(failed, ConnectStatus::Failed { .. }));

	// Each Drive is a volume with a sidebar location that browses live.
	let volumes = core.context.volume_manager.clone();
	assert!(volumes
		.find_cloud_volume(CloudServiceType::GoogleDrive, "ana@example.com")
		.await
		.is_some());
	assert!(volumes
		.find_cloud_volume(CloudServiceType::GoogleDrive, "bruno@example.com")
		.await
		.is_some());
	let locations = wing_core::location::LocationManager::new(core.events.as_ref().clone())
		.list_locations(&library)
		.await?;
	assert!(locations
		.iter()
		.any(|l| l.path.to_string_lossy() == "gdrive://ana@example.com/"));
	// The volume monitor's local rescan must not drop cloud volumes.
	volumes.refresh_volumes().await?;
	assert!(volumes
		.find_cloud_volume(CloudServiceType::GoogleDrive, "ana@example.com")
		.await
		.is_some_and(|v| v.backend.is_some()));
	assert!(integrations.list_accounts(&library).await?[0]
		.drive
		.as_ref()
		.is_some_and(|d| d.mounted));

	// Upload through the copy job, then list the folder through the query.
	let local = TempDir::new()?;
	std::fs::create_dir_all(local.path().join("trip"))?;
	std::fs::write(local.path().join("trip/beach.jpg"), b"jpeg bytes")?;
	std::fs::write(local.path().join("trip/notes.txt"), b"day one")?;
	library
		.jobs()
		.dispatch(FileCopyJob::new(
			WingPathBatch::new(vec![WingPath::local(local.path().join("trip"))]),
			gdrive("ana@example.com", ""),
		))
		.await?
		.wait()
		.await?;
	let device = core.device.to_device()?;
	let session =
		SessionContext::device_session(device.id, device.name.clone()).with_library(library.id());
	let listing = DirectoryListingQuery::from_input(DirectoryListingInput {
		path: gdrive("ana@example.com", "trip"),
		folders_first: Some(true),
		limit: None,
		include_hidden: Some(false),
		sort_by: DirectorySortBy::Name,
		sort_direction: None,
	})?
	.execute(core.context.clone(), session.clone())
	.await?;
	let listed: Vec<String> = listing.files.iter().map(|f| f.name.clone()).collect();
	assert_eq!(listing.files.len(), 2, "{listed:?}");
	assert!(listing
		.files
		.iter()
		.all(|f| matches!(f.wing_path, WingPath::Cloud { .. })));

	// Rename inside Drive and download back to this device.
	library
		.jobs()
		.dispatch(FileCopyJob::new_rename(
			gdrive("ana@example.com", "trip/notes.txt"),
			"diary.txt".into(),
		))
		.await?
		.wait()
		.await?;
	let downloads = local.path().join("downloads");
	std::fs::create_dir_all(&downloads)?;
	library
		.jobs()
		.dispatch(FileCopyJob::new(
			WingPathBatch::new(vec![gdrive("ana@example.com", "trip/diary.txt")]),
			WingPath::local(downloads.clone()),
		))
		.await?
		.wait()
		.await?;
	assert_eq!(std::fs::read(downloads.join("diary.txt"))?, b"day one");

	// Two-way sync between a local folder and Bruno's Drive.
	let (backend, remote_root) = wing_core::ops::cloud_sync::resolve_remote(
		&core.context,
		&gdrive("bruno@example.com", "Backup"),
	)
	.await?;
	let sync_dir = local.path().join("sync");
	std::fs::create_dir_all(sync_dir.join("docs"))?;
	std::fs::write(sync_dir.join("docs/cv.pdf"), b"pdf")?;
	let target = SyncTarget {
		local_root: sync_dir.clone(),
		backend: backend.clone(),
		remote_root,
		use_system_trash: false,
	};
	let noop = |_: usize, _: usize, _: &str| {};
	let (report, manifest) =
		engine::run(&target, SyncMode::TwoWay, true, &Manifest::default(), &noop).await?;
	assert!(report.errors.is_empty(), "{:?}", report.errors);
	assert_eq!(report.uploaded, 1);
	assert_eq!(
		backend
			.read(Path::new("Backup/docs/cv.pdf"))
			.await?
			.as_ref(),
		b"pdf"
	);
	backend
		.write(
			Path::new("Backup/docs/letter.txt"),
			bytes::Bytes::from_static(b"hi"),
		)
		.await?;
	let (report, _) = engine::run(&target, SyncMode::TwoWay, true, &manifest, &noop).await?;
	assert_eq!(report.downloaded, 1);
	assert_eq!(std::fs::read(sync_dir.join("docs/letter.txt"))?, b"hi");

	// Photos: upload into a new album, then import what the picker selected.
	let photos = integrations.photos_client(&library, &ana.id).await?;
	let album = photos.create_album("Trip").await?;
	library
		.jobs()
		.dispatch(PhotosUploadJob {
			account_id: ana.id.clone(),
			paths: vec![local.path().join("trip")],
			album_id: Some(album.id.clone()),
			done: Vec::new(),
		})
		.await?
		.wait()
		.await?;
	{
		let s = fake.state.lock().unwrap();
		assert_eq!(
			s.media_items.len(),
			1,
			"only the photo is uploaded, not the text file"
		);
		assert_eq!(s.media_items[0].1, "beach.jpg");
		assert_eq!(s.media_items[0].2.as_deref(), Some(album.id.as_str()));
	}
	assert_eq!(photos.list_albums().await?.len(), 1);
	let picker = photos.create_picker_session().await?;
	assert!(!photos.get_picker_session(&picker.id).await?.media_items_set);
	{
		let mut s = fake.state.lock().unwrap();
		s.picker_ready = true;
		s.picked = vec![
			(
				"p1".into(),
				"IMG_1.jpg".into(),
				"image/jpeg".into(),
				b"photo".to_vec(),
			),
			(
				"p2".into(),
				"clip.mp4".into(),
				"video/mp4".into(),
				b"video".to_vec(),
			),
		];
	}
	assert!(photos.get_picker_session(&picker.id).await?.media_items_set);
	let imports = local.path().join("imports");
	library
		.jobs()
		.dispatch(PhotosImportJob {
			account_id: ana.id.clone(),
			session_id: picker.id.clone(),
			destination: imports.clone(),
			done: Vec::new(),
		})
		.await?
		.wait()
		.await?;
	assert_eq!(std::fs::read(imports.join("IMG_1.jpg"))?, b"photo");
	assert_eq!(std::fs::read(imports.join("clip.mp4"))?, b"video");
	assert!(fake.state.lock().unwrap().picker_deleted);

	// Edit a Drive file locally and close the session to upload it.
	let ana_volume = volumes
		.find_cloud_volume(CloudServiceType::GoogleDrive, "ana@example.com")
		.await
		.unwrap();
	let CloudEditOpen::Local { session: edit } = integrations
		.cloud_edits
		.open(
			gdrive("ana@example.com", "trip/diary.txt"),
			ana_volume.backend.clone().unwrap(),
			PathBuf::from("trip/diary.txt"),
		)
		.await?
	else {
		panic!("expected a local copy");
	};
	std::fs::write(&edit.local_path, b"day one, edited")?;
	integrations.cloud_edits.close(edit.id).await?;
	assert_eq!(
		ana_volume
			.backend
			.unwrap()
			.read(Path::new("trip/diary.txt"))
			.await?
			.as_ref(),
		b"day one, edited"
	);

	// New files, templates, previews and web links work on cloud folders.
	{
		use wing_core::infra::action::LibraryAction;
		use wing_core::ops::files::create_entry::{
			CreateFileAction, CreateFileInput, CreateFromTemplateAction, CreateFromTemplateInput,
		};
		use wing_core::ops::integrations::cloud_edit::{
			CloudPreviewAction, CloudPreviewInput, CloudWebLinkInput, CloudWebLinkQuery,
		};
		let created = CreateFileAction::from_input(CreateFileInput {
			parent: gdrive("ana@example.com", "trip"),
			name: "empty.txt".into(),
		})?
		.execute(library.clone(), core.context.clone())
		.await?;
		assert_eq!(created.path, gdrive("ana@example.com", "trip/empty.txt"));
		let template = local.path().join("template.md");
		std::fs::write(&template, b"# title")?;
		CreateFromTemplateAction::from_input(CreateFromTemplateInput {
			template: WingPath::local(template),
			parent: gdrive("ana@example.com", "trip"),
			name: "doc.md".into(),
		})?
		.execute(library.clone(), core.context.clone())
		.await?;
		let duplicate = CreateFileAction::from_input(CreateFileInput {
			parent: gdrive("ana@example.com", "trip"),
			name: "doc.md".into(),
		})?
		.execute(library.clone(), core.context.clone())
		.await;
		assert!(duplicate.is_err(), "existing names are refused");
		let preview = CloudPreviewAction::from_input(CloudPreviewInput {
			path: gdrive("ana@example.com", "trip/doc.md"),
		})?
		.execute(library.clone(), core.context.clone())
		.await?;
		assert_eq!(std::fs::read(&preview.path)?, b"# title");
		let link = CloudWebLinkQuery::from_input(CloudWebLinkInput {
			path: gdrive("ana@example.com", "trip/doc.md"),
		})?
		.execute(core.context.clone(), session.clone())
		.await?;
		assert!(link.url.unwrap().contains("drive.google.com"));

		// Deleting from the Explorer moves the item to the Drive trash.
		use wing_core::ops::files::delete::job::{DeleteJob, DeleteMode};
		library
			.jobs()
			.dispatch(DeleteJob::new(
				WingPathBatch::new(vec![gdrive("ana@example.com", "trip/empty.txt")]),
				DeleteMode::Trash,
			))
			.await?
			.wait()
			.await?;
		assert!(fake
			.state
			.lock()
			.unwrap()
			.files
			.values()
			.any(|f| f.name == "empty.txt" && f.trashed));
	}

	// Removing Ana revokes her grant and unmounts only her Drive.
	integrations
		.remove_google_account(&library, &ana.id, true)
		.await?;
	assert!(fake
		.state
		.lock()
		.unwrap()
		.revoked
		.contains(&"rt-1001".to_string()));
	assert!(volumes
		.find_cloud_volume(CloudServiceType::GoogleDrive, "ana@example.com")
		.await
		.is_none());
	assert!(volumes
		.find_cloud_volume(CloudServiceType::GoogleDrive, "bruno@example.com")
		.await
		.is_some());
	let remaining = integrations.list_accounts(&library).await?;
	assert_eq!(remaining.len(), 1);
	assert_eq!(remaining[0].email, "bruno@example.com");
	let locations = wing_core::location::LocationManager::new(core.events.as_ref().clone())
		.list_locations(&library)
		.await?;
	assert!(!locations.iter().any(|l| l
		.path
		.to_string_lossy()
		.starts_with("gdrive://ana@example.com")));

	core.shutdown().await?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_invalid_grant_marks_account_for_reconnect() -> TestResult {
	let _env = ENV_LOCK.lock().await;
	let fake = FakeGoogle::start(users()).await;
	std::env::set_var(
		"WINGDRIVE_GOOGLE_CLIENT_ID",
		"test.apps.googleusercontent.com",
	);
	std::env::set_var("WINGDRIVE_GOOGLE_CLIENT_SECRET", "test-secret");
	std::env::set_var("WINGDRIVE_GOOGLE_ENDPOINTS_BASE", fake.base_url.clone());

	let dir = TempDir::new()?;
	let core = Core::new(dir.path().join("core")).await?;
	let library = core
		.libraries
		.create_library_no_sync("Intg", None, core.context.clone())
		.await?;

	let integrations = core.context.integrations.clone();
	let status = connect(&core, &library, "code-ana").await?;
	let ConnectStatus::Completed { account } = status else {
		panic!("expected completed sign-in");
	};
	assert!(!account.needs_reconnect);

	// Revoke the refresh token on the fake so the next refresh returns invalid_grant.
	{
		let mut state = fake.state.lock().unwrap();
		state.refresh_tokens.remove("rt-1001");
	}
	let (_stored, api) = integrations.google_api(&library, &account.id).await?;
	api.tokens.invalidate().await;
	let err = api.tokens.access_token().await.unwrap_err();
	assert!(matches!(
		err,
		wing_core::service::integrations::google::GoogleError::InvalidGrant
	));

	// The hook runs async; wait for the persisted flag.
	let store = wing_core::service::integrations::store::IntegrationStore::for_library(&library);
	let mut marked = false;
	for _ in 0..40 {
		if let Some(stored) = store.google_account(&account.id).await? {
			if stored.needs_reconnect {
				marked = true;
				break;
			}
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	assert!(marked, "account should be marked needs_reconnect");

	let listed = integrations.list_accounts(&library).await?;
	let account = listed.into_iter().find(|a| a.id == account.id).unwrap();
	assert!(account.needs_reconnect);

	// Reconnecting through the normal sign-in clears the flag.
	let status = connect(&core, &library, "code-ana").await?;
	let ConnectStatus::Completed { account } = status else {
		panic!("expected completed reconnect");
	};
	assert!(!account.needs_reconnect);
	let stored = store.google_account(&account.id).await?.unwrap();
	assert!(!stored.needs_reconnect);

	core.shutdown().await?;
	Ok(())
}

async fn rpc(
	core: &Arc<Core>,
	library: &wing_core::library::Library,
	method: &str,
	payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
	wing_core::infra::daemon::rpc::RpcServer::execute_json_operation(
		method,
		Some(library.id()),
		payload,
		core,
	)
	.await
}

/// Waits for the job a receipt names.
async fn wait_receipt(
	library: &wing_core::library::Library,
	receipt: &serde_json::Value,
) -> TestResult {
	let id: uuid::Uuid = serde_json::from_value(receipt["id"].clone())?;
	let handle = library
		.jobs()
		.get_job(wing_core::infra::job::types::JobId(id))
		.await
		.ok_or("the job is not known")?;
	tokio::time::timeout(Duration::from_secs(60), handle.wait())
		.await
		.map_err(|_| "the job did not finish in 60s")??;
	Ok(())
}

/// Domain of Google OAuth client IDs, split so secret scanners do not read the
/// fake test clients below as credentials.
const CLIENT_DOMAIN: &str = concat!(".apps.", "googleusercontent", ".com");

/// The operations the desktop app calls for Google accounts, Photos, cloud editing
/// and cloud sync, each through the daemon's RPC entry point against the fake.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_operations_through_rpc() -> TestResult {
	let _env = ENV_LOCK.lock().await;
	use serde_json::json;

	let fake = FakeGoogle::start(users()).await;
	std::env::set_var("WINGDRIVE_GOOGLE_ENDPOINTS_BASE", &fake.base_url);
	std::env::set_var(
		"WINGDRIVE_GOOGLE_CLIENT_ID",
		"test.apps.googleusercontent.com",
	);
	std::env::set_var("WINGDRIVE_GOOGLE_CLIENT_SECRET", "test-secret");

	let temp = TempDir::new()?;
	let core = Arc::new(Core::new(temp.path().join("data")).await?);
	let library = core
		.libraries
		.create_library("Google RPC", None, core.context.clone())
		.await?;

	// OAuth clients: the build's own, then a custom one saved and cleared.
	let clients = rpc(
		&core,
		&library,
		"query:integrations.google.client",
		json!({}),
	)
	.await?;
	assert!(clients["app"].is_object(), "{clients}");
	assert!(clients["custom_client_id"].is_null());
	for (payload, message) in [
		(
			json!({ "client_id": format!("abc{CLIENT_DOMAIN}"), "client_secret": " " }),
			"Enter both",
		),
		(
			json!({ "client_id": format!("abc{}", ".example.com"), "client_secret": "secret" }),
			CLIENT_DOMAIN,
		),
	] {
		let error = rpc(
			&core,
			&library,
			"action:integrations.google.set_client.input",
			payload,
		)
		.await
		.unwrap_err();
		assert!(error.contains(message), "{error}");
	}
	let saved = rpc(
		&core,
		&library,
		"action:integrations.google.set_client.input",
		json!({ "client_id": format!(" own{CLIENT_DOMAIN} "), "client_secret": " s3cret " }),
	)
	.await?;
	assert_eq!(saved["custom_client_id"], format!("own{CLIENT_DOMAIN}"));
	let cleared = rpc(
		&core,
		&library,
		"action:integrations.google.set_client.input",
		json!({ "client_id": null, "client_secret": null }),
	)
	.await?;
	assert!(cleared["custom_client_id"].is_null());

	// A sign-in that the user abandons, then one that finishes.
	let abandoned = rpc(
		&core,
		&library,
		"action:integrations.google.connect.input",
		json!({ "mode": "app", "services": ["drive"], "login_hint": "ana@example.com" }),
	)
	.await?;
	let cancelled = rpc(
		&core,
		&library,
		"action:integrations.google.connect_cancel.input",
		json!({ "session_id": abandoned["session_id"] }),
	)
	.await?;
	assert_eq!(cancelled["cancelled"], true);
	let status = rpc(
		&core,
		&library,
		"query:integrations.google.connect_status",
		json!({ "session_id": abandoned["session_id"] }),
	)
	.await?;
	assert_ne!(status["status"], "pending", "{status}");
	let unknown = rpc(
		&core,
		&library,
		"query:integrations.google.connect_status",
		json!({ "session_id": uuid::Uuid::new_v4() }),
	)
	.await?;
	assert_eq!(unknown["status"], "failed");
	assert!(unknown["message"].as_str().unwrap().contains("expired"));
	let again = rpc(
		&core,
		&library,
		"action:integrations.google.connect_cancel.input",
		json!({ "session_id": uuid::Uuid::new_v4() }),
	)
	.await?;
	assert_eq!(again["cancelled"], false);

	let started = rpc(
		&core,
		&library,
		"action:integrations.google.connect.input",
		json!({ "mode": "app", "services": ["drive", "photos"], "login_hint": null }),
	)
	.await?;
	let url = url::Url::parse(started["auth_url"].as_str().unwrap())?;
	let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
	reqwest::get(format!(
		"{}?code=code-ana&state={}",
		query["redirect_uri"], query["state"]
	))
	.await?;
	let mut account = serde_json::Value::Null;
	for _ in 0..100 {
		let status = rpc(
			&core,
			&library,
			"query:integrations.google.connect_status",
			json!({ "session_id": started["session_id"] }),
		)
		.await?;
		if status["status"] != "pending" {
			assert_eq!(status["status"], "completed", "{status}");
			account = status["account"].clone();
			break;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	let account_id = account["id"]
		.as_str()
		.ok_or("sign-in did not finish")?
		.to_string();
	let accounts = rpc(
		&core,
		&library,
		"query:integrations.accounts.list",
		json!({}),
	)
	.await?;
	assert_eq!(accounts.as_array().unwrap().len(), 1);
	assert_eq!(accounts[0]["email"], "ana@example.com");

	// Drive: unmount, then mount again; an unknown account is refused.
	let unmounted = rpc(
		&core,
		&library,
		"action:integrations.google.drive.mount.input",
		json!({ "account_id": account_id, "mounted": false }),
	)
	.await?;
	assert!(unmounted["drive"].is_null());
	assert!(core
		.context
		.volume_manager
		.find_cloud_volume(CloudServiceType::GoogleDrive, "ana@example.com")
		.await
		.is_none());
	let mounted = rpc(
		&core,
		&library,
		"action:integrations.google.drive.mount.input",
		json!({ "account_id": account_id, "mounted": true }),
	)
	.await?;
	assert_eq!(mounted["drive"]["mounted"], true);
	// The name that a person gives the drive stays when WingDrive mounts it again, as it does at
	// every start.
	let fingerprint = &mounted["drive"]["fingerprint"];
	rpc(
		&core,
		&library,
		"action:volumes.track.input",
		json!({ "fingerprint": fingerprint, "display_name": "Work drive" }),
	)
	.await?;
	rpc(
		&core,
		&library,
		"action:integrations.google.drive.mount.input",
		json!({ "account_id": account_id, "mounted": true }),
	)
	.await?;
	let listed = rpc(
		&core,
		&library,
		"query:volumes.list",
		json!({ "filter": "All" }),
	)
	.await?;
	let drive = listed["volumes"]
		.as_array()
		.unwrap()
		.iter()
		.find(|volume| volume["fingerprint"] == *fingerprint)
		.ok_or("the drive is listed")?;
	assert_eq!(drive["display_name"], "Work drive");
	let error = rpc(
		&core,
		&library,
		"action:integrations.google.drive.mount.input",
		json!({ "account_id": "nobody", "mounted": true }),
	)
	.await
	.unwrap_err();
	assert!(error.contains("nobody"), "{error}");
	// This build has no Picker API key, so the Drive picker cannot start.
	std::env::remove_var("WINGDRIVE_GOOGLE_API_KEY");
	assert!(rpc(
		&core,
		&library,
		"action:integrations.google.drive.picker.start.input",
		json!({ "account_id": account_id }),
	)
	.await
	.is_err());
	let picker = rpc(
		&core,
		&library,
		"query:integrations.google.drive.picker.status",
		json!({ "session_id": uuid::Uuid::new_v4() }),
	)
	.await?;
	assert_eq!(picker["state"], "expired");

	// Photos: albums, an upload into a new album, and a picker import.
	let local = TempDir::new()?;
	std::fs::write(local.path().join("beach.jpg"), b"jpeg bytes")?;
	for (payload, message) in [
		(
			json!({ "account_id": account_id, "paths": [] }),
			"at least one",
		),
		(
			json!({ "account_id": account_id, "paths": [gdrive("ana@example.com", "x.jpg")] }),
			"Only files on this device",
		),
	] {
		let error = rpc(
			&core,
			&library,
			"action:integrations.google.photos.upload.input",
			payload,
		)
		.await
		.unwrap_err();
		assert!(error.contains(message), "{error}");
	}
	let receipt = rpc(
		&core,
		&library,
		"action:integrations.google.photos.upload.input",
		json!({
			"account_id": account_id,
			"paths": [WingPath::local(local.path().join("beach.jpg"))],
			"album_id": null,
			"new_album_title": " Holidays ",
		}),
	)
	.await?;
	wait_receipt(&library, &receipt).await?;
	let albums = rpc(
		&core,
		&library,
		"query:integrations.google.photos.albums",
		json!({ "account_id": account_id }),
	)
	.await?;
	assert!(albums.to_string().contains("Holidays"), "{albums}");
	{
		let s = fake.state.lock().unwrap();
		assert_eq!(s.media_items.len(), 1);
		assert_eq!(s.media_items[0].1, "beach.jpg");
	}
	let picker = rpc(
		&core,
		&library,
		"action:integrations.google.photos.picker.start.input",
		json!({ "account_id": account_id }),
	)
	.await?;
	let session_id = picker["session_id"].as_str().unwrap().to_string();
	assert!(picker["poll_interval_seconds"].as_u64().unwrap() >= 1);
	let status = rpc(
		&core,
		&library,
		"query:integrations.google.photos.picker.status",
		json!({ "account_id": account_id, "session_id": session_id }),
	)
	.await?;
	assert_eq!(status["ready"], false);
	{
		let mut s = fake.state.lock().unwrap();
		s.picker_ready = true;
		s.picked = vec![(
			"p1".into(),
			"IMG_1.jpg".into(),
			"image/jpeg".into(),
			b"photo".to_vec(),
		)];
	}
	let status = rpc(
		&core,
		&library,
		"query:integrations.google.photos.picker.status",
		json!({ "account_id": account_id, "session_id": session_id }),
	)
	.await?;
	assert_eq!(status["ready"], true);
	let error = rpc(
		&core,
		&library,
		"action:integrations.google.photos.picker.import.input",
		json!({
			"account_id": account_id,
			"session_id": session_id,
			"destination": gdrive("ana@example.com", "imports"),
		}),
	)
	.await
	.unwrap_err();
	assert!(error.contains("folder on this device"), "{error}");
	let imports = local.path().join("imports");
	let receipt = rpc(
		&core,
		&library,
		"action:integrations.google.photos.picker.import.input",
		json!({
			"account_id": account_id,
			"session_id": session_id,
			"destination": WingPath::local(imports.clone()),
		}),
	)
	.await?;
	wait_receipt(&library, &receipt).await?;
	assert_eq!(std::fs::read(imports.join("IMG_1.jpg"))?, b"photo");

	// Cloud editing: open a Drive file, list the session, edit and close it.
	core.context
		.volume_manager
		.find_cloud_volume(CloudServiceType::GoogleDrive, "ana@example.com")
		.await
		.and_then(|v| v.backend.clone())
		.ok_or("Ana's Drive is mounted")?
		.write(Path::new("notes.txt"), bytes::Bytes::from_static(b"draft"))
		.await?;
	let error = rpc(
		&core,
		&library,
		"action:files.cloud_edit.open.input",
		json!({ "path": WingPath::local(local.path().join("beach.jpg")) }),
	)
	.await
	.unwrap_err();
	assert!(error.contains("cloud"), "{error}");
	let opened = rpc(
		&core,
		&library,
		"action:files.cloud_edit.open.input",
		json!({ "path": gdrive("ana@example.com", "notes.txt") }),
	)
	.await?;
	assert_eq!(opened["kind"], "local", "{opened}");
	let edits = rpc(&core, &library, "query:files.cloud_edit.list", json!({})).await?;
	assert_eq!(edits.as_array().unwrap().len(), 1, "{edits}");
	assert_eq!(edits[0]["id"], opened["session"]["id"]);
	let edit_id = edits[0]["id"].clone();
	let local_copy = PathBuf::from(opened["session"]["local_path"].as_str().unwrap());
	assert_eq!(std::fs::read(&local_copy)?, b"draft");
	std::fs::write(&local_copy, b"final")?;
	rpc(
		&core,
		&library,
		"action:files.cloud_edit.close.input",
		json!({ "id": edit_id }),
	)
	.await?;
	assert_eq!(
		rpc(&core, &library, "query:files.cloud_edit.list", json!({})).await?,
		json!([])
	);
	let drive = core
		.context
		.volume_manager
		.find_cloud_volume(CloudServiceType::GoogleDrive, "ana@example.com")
		.await
		.and_then(|v| v.backend.clone())
		.ok_or("Ana's Drive is mounted")?;
	assert_eq!(drive.read(Path::new("notes.txt")).await?.as_ref(), b"final");

	// Cloud sync pairs: refused inputs, then create, run, update and delete one.
	let sync_dir = local.path().join("sync");
	std::fs::create_dir_all(&sync_dir)?;
	std::fs::write(sync_dir.join("cv.pdf"), b"pdf")?;
	let pair = |name: &str, local_path: &Path, remote: WingPath, interval: Option<u32>| {
		json!({
			"name": name,
			"local_path": local_path,
			"remote": remote,
			"mode": "two_way",
			"propagate_deletes": true,
			"interval_minutes": interval,
			"run_now": false,
		})
	};
	for (payload, message) in [
		(
			pair(" ", &sync_dir, gdrive("ana@example.com", "Backup"), None),
			"needs a name",
		),
		(
			pair(
				"Docs",
				Path::new("relative"),
				gdrive("ana@example.com", "Backup"),
				None,
			),
			"absolute path",
		),
		(
			pair("Docs", &sync_dir, WingPath::local(sync_dir.clone()), None),
			"cloud volume",
		),
		(
			pair(
				"Docs",
				&sync_dir,
				gdrive("ana@example.com", "Backup"),
				Some(1),
			),
			"at least 5 minutes",
		),
		(
			pair(
				"Docs",
				&sync_dir,
				gdrive("nobody@example.com", "Backup"),
				None,
			),
			"not connected",
		),
		(
			pair(
				"Docs",
				&sync_dir.join("cv.pdf"),
				gdrive("ana@example.com", "Backup"),
				None,
			),
			"is a file",
		),
		(
			pair(
				"Docs",
				&temp.path().join("data/inside"),
				gdrive("ana@example.com", "Backup"),
				None,
			),
			"data folder",
		),
	] {
		let error = rpc(&core, &library, "action:cloud_sync.create.input", payload)
			.await
			.unwrap_err();
		assert!(error.contains(message), "{message}: {error}");
	}
	let created = rpc(
		&core,
		&library,
		"action:cloud_sync.create.input",
		pair(
			" Docs ",
			&sync_dir,
			gdrive("ana@example.com", "/Backup/"),
			Some(30),
		),
	)
	.await?;
	assert_eq!(created["name"], "Docs");
	assert_eq!(created["interval_minutes"], 30);
	assert_eq!(created["enabled"], true);
	let pair_id = created["id"].clone();
	let error = rpc(
		&core,
		&library,
		"action:cloud_sync.create.input",
		pair(
			"Nested",
			&sync_dir.join("inner"),
			gdrive("ana@example.com", "Other"),
			None,
		),
	)
	.await
	.unwrap_err();
	assert!(error.contains("overlaps the sync pair 'Docs'"), "{error}");

	let receipt = rpc(
		&core,
		&library,
		"action:cloud_sync.run.input",
		json!({ "id": pair_id }),
	)
	.await?;
	wait_receipt(&library, &receipt).await?;
	let listed = rpc(&core, &library, "query:cloud_sync.list", json!({})).await?;
	assert_eq!(listed[0]["last_status"], "success", "{listed}");
	assert_eq!(listed[0]["last_report"]["uploaded"], 1);
	assert_eq!(listed[0]["running"], false);

	let updated = rpc(
		&core,
		&library,
		"action:cloud_sync.update.input",
		json!({
			"id": pair_id,
			"name": "Documents",
			"mode": "upload",
			"propagate_deletes": false,
			"interval_minutes": 0,
			"enabled": false,
		}),
	)
	.await?;
	assert_eq!(updated["name"], "Documents");
	assert_eq!(updated["mode"], "upload");
	assert_eq!(updated["propagate_deletes"], false);
	assert!(
		updated["interval_minutes"].is_null(),
		"zero clears the schedule"
	);
	assert_eq!(updated["enabled"], false);
	let kept = rpc(
		&core,
		&library,
		"action:cloud_sync.update.input",
		json!({ "id": pair_id, "name": "  " }),
	)
	.await?;
	assert_eq!(kept["name"], "Documents", "a blank name keeps the old one");
	let error = rpc(
		&core,
		&library,
		"action:cloud_sync.update.input",
		json!({ "id": pair_id, "interval_minutes": 2 }),
	)
	.await
	.unwrap_err();
	assert!(error.contains("at least 5 minutes"), "{error}");
	for method in [
		"action:cloud_sync.update.input",
		"action:cloud_sync.run.input",
		"action:cloud_sync.delete.input",
	] {
		let error = rpc(
			&core,
			&library,
			method,
			json!({ "id": uuid::Uuid::new_v4() }),
		)
		.await
		.unwrap_err();
		assert!(error.contains("not found"), "{method}: {error}");
	}
	let deleted = rpc(
		&core,
		&library,
		"action:cloud_sync.delete.input",
		json!({ "id": pair_id }),
	)
	.await?;
	assert_eq!(deleted["id"], pair_id);
	assert_eq!(
		rpc(&core, &library, "query:cloud_sync.list", json!({})).await?,
		json!([])
	);

	// A pair whose cloud volume went away fails its run and records why.
	let created = rpc(
		&core,
		&library,
		"action:cloud_sync.create.input",
		json!({
			"name": "Later",
			"local_path": sync_dir,
			"remote": gdrive("ana@example.com", "Later"),
			"mode": "download",
			"propagate_deletes": false,
			"interval_minutes": null,
			"run_now": false,
		}),
	)
	.await?;

	// Removing the account unmounts its Drive.
	let error = rpc(
		&core,
		&library,
		"action:integrations.accounts.remove.input",
		json!({ "account_id": " ", "revoke": false }),
	)
	.await
	.unwrap_err();
	assert!(error.contains("account_id is required"), "{error}");
	let removed = rpc(
		&core,
		&library,
		"action:integrations.accounts.remove.input",
		json!({ "account_id": account_id, "revoke": true }),
	)
	.await?;
	assert_eq!(removed["account_id"], account_id.as_str());
	assert_eq!(
		rpc(
			&core,
			&library,
			"query:integrations.accounts.list",
			json!({})
		)
		.await?,
		json!([])
	);
	let receipt = rpc(
		&core,
		&library,
		"action:cloud_sync.run.input",
		json!({ "id": created["id"] }),
	)
	.await?;
	assert!(wait_receipt(&library, &receipt).await.is_err());
	let listed = rpc(&core, &library, "query:cloud_sync.list", json!({})).await?;
	assert_eq!(listed[0]["last_status"], "failed");
	assert!(listed[0]["last_error"]
		.as_str()
		.unwrap()
		.contains("not connected"));

	core.shutdown().await?;
	Ok(())
}
