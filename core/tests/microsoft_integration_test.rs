//! End-to-end test of the Microsoft integration against a local fake of the
//! Microsoft identity platform and the Graph endpoints WingDrive calls itself
//! (`/me`, `/me/drive`, folder listings and upload sessions). The other file
//! operations go through OpenDAL to the real Graph and are not exercised here.
//!
//! The test runs the product flow through `Core`: sign-in with WingDrive's
//! app registration, OneDrive mounted as a volume with a sidebar location,
//! the rotated refresh token written back to the library, the custom mode
//! with the user's own app registration, and removing the account.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use tempfile::TempDir;
use wing_core::ops::indexing::state::EntryKind;
use wing_core::service::integrations::microsoft::{
	MicrosoftClient, MicrosoftEndpoints, MicrosoftTokenSource, OneDriveBackend,
};
use wing_core::service::integrations::store::IntegrationStore;
use wing_core::service::integrations::{
	ConnectStatus, ConnectionMode, IntegrationError, IntegrationProvider,
};
use wing_core::volume::{VolumeBackend, VolumeError, VolumeFingerprint};
use wing_core::Core;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

const APP_CLIENT: &str = "11111111-1111-1111-1111-111111111111";
const OWN_CLIENT: &str = "22222222-2222-2222-2222-222222222222";

/// Held by tests that point `Core` at their fake through environment variables,
/// which every test in this process shares.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
struct FakeState {
	/// Valid refresh token and how many times it was rotated.
	refresh_token: String,
	rotations: u32,
	access_tokens: Vec<String>,
	/// Every token request carried a client secret, which public clients must not send.
	secrets_sent: u32,
	client_ids: Vec<String>,
	/// Base URL of the fake, for `@odata.nextLink`.
	base_url: String,
	/// Folders created through the fake, as `parent children URL path -> name`.
	created: Vec<(String, String)>,
	/// Item URL paths deleted through the fake.
	deleted: Vec<String>,
	/// Open upload sessions by id: item URL path, total size and bytes stored.
	sessions: HashMap<String, (String, u64, Vec<u8>)>,
	/// Files completed through upload sessions, by item URL path.
	uploaded: HashMap<String, Vec<u8>>,
	/// The next this many range uploads store half of their bytes and then drop
	/// the connection, like a network that goes away mid-request.
	drop_ranges: u32,
	/// Range uploads received, status queries received, and requests to a
	/// session URL that carried an access token (Graph rejects those).
	ranges: u32,
	status_queries: u32,
	session_auth: u32,
	/// Refuse a range once a session has a first one, or leave it without an answer.
	refuse_second_range: bool,
	hold_second_range: bool,
	/// Ranges without an answer, and sessions that the client closed.
	held: u32,
	closed: u32,
}

type Shared = Arc<Mutex<FakeState>>;

fn form(body: &[u8]) -> HashMap<String, String> {
	url::form_urlencoded::parse(body).into_owned().collect()
}

async fn token(State(state): State<Shared>, body: Bytes) -> Response {
	let form = form(&body);
	let mut s = state.lock().unwrap();
	if form.contains_key("client_secret") {
		s.secrets_sent += 1;
	}
	s.client_ids
		.push(form.get("client_id").cloned().unwrap_or_default());
	match form.get("grant_type").map(String::as_str) {
		Some("authorization_code")
			if form.get("code").map(String::as_str) == Some("code-carla") =>
		{
			if form.get("code_verifier").is_none_or(|v| v.len() < 43) {
				return (
					StatusCode::BAD_REQUEST,
					Json(json!({"error": "invalid_request"})),
				)
					.into_response();
			}
			s.refresh_token = "rt-0".to_string();
			s.access_tokens.push("at-0".to_string());
			// Expires at once, so the next request refreshes and rotates.
			Json(json!({"access_token": "at-0", "expires_in": 1, "refresh_token": "rt-0", "token_type": "Bearer"}))
				.into_response()
		}
		Some("refresh_token") if form.get("refresh_token") == Some(&s.refresh_token) => {
			s.rotations += 1;
			let access = format!("at-{}", s.rotations);
			let refresh = format!("rt-{}", s.rotations);
			s.refresh_token = refresh.clone();
			s.access_tokens.push(access.clone());
			Json(json!({"access_token": access, "expires_in": 3600, "refresh_token": refresh, "token_type": "Bearer"}))
				.into_response()
		}
		_ => (
			StatusCode::BAD_REQUEST,
			Json(json!({"error": "invalid_grant", "error_description": "AADSTS70000"})),
		)
			.into_response(),
	}
}

fn authorized(state: &Shared, headers: &HeaderMap) -> bool {
	let token = headers
		.get("authorization")
		.and_then(|v| v.to_str().ok())
		.and_then(|v| v.strip_prefix("Bearer "))
		.unwrap_or_default();
	state
		.lock()
		.unwrap()
		.access_tokens
		.iter()
		.any(|t| t == token)
}

async fn me(State(state): State<Shared>, headers: HeaderMap) -> Response {
	if !authorized(&state, &headers) {
		return StatusCode::UNAUTHORIZED.into_response();
	}
	// Personal accounts often have no `mail`; the sign-in name stands in.
	Json(json!({"id": "ms-carla", "displayName": "Carla", "mail": null, "userPrincipalName": "Carla@Outlook.com"}))
		.into_response()
}

async fn drive(State(state): State<Shared>, headers: HeaderMap) -> Response {
	if !authorized(&state, &headers) {
		return StatusCode::UNAUTHORIZED.into_response();
	}
	Json(json!({"quota": {"total": 5368709120u64, "remaining": 4294967296u64}})).into_response()
}

/// Upload session ranges and status queries, at `/upload/<id>` like Graph's
/// pre-authorized session URLs.
fn upload_session(
	state: &Shared,
	method: &axum::http::Method,
	headers: &HeaderMap,
	id: &str,
	body: &[u8],
) -> Response {
	let mut guard = state.lock().unwrap();
	let s = &mut *guard;
	if headers.contains_key("authorization") {
		s.session_auth += 1;
	}
	if !s.sessions.contains_key(id) {
		return StatusCode::NOT_FOUND.into_response();
	}
	if *method == axum::http::Method::DELETE {
		s.sessions.remove(id);
		s.closed += 1;
		return StatusCode::NO_CONTENT.into_response();
	}
	if s.refuse_second_range && !s.sessions[id].2.is_empty() {
		return StatusCode::FORBIDDEN.into_response();
	}
	if *method != axum::http::Method::PUT {
		s.status_queries += 1;
		let (_, total, data) = &s.sessions[id];
		return Json(json!({"nextExpectedRanges": [format!("{}-{}", data.len(), total - 1)]}))
			.into_response();
	}
	let range = headers
		.get("content-range")
		.and_then(|v| v.to_str().ok())
		.unwrap_or_default();
	let (start, end, size) = range
		.strip_prefix("bytes ")
		.and_then(|r| r.split_once('/'))
		.and_then(|(span, size)| {
			let (a, b) = span.split_once('-')?;
			Some((
				a.parse::<u64>().ok()?,
				b.parse::<u64>().ok()?,
				size.parse::<u64>().ok()?,
			))
		})
		.expect("Content-Range bytes a-b/total");
	assert_eq!(end - start + 1, body.len() as u64);
	// Like Graph: every range but the last is a multiple of 320 KiB.
	if end + 1 < size {
		assert_eq!(body.len() % (320 * 1024), 0);
	}
	let dropping = s.drop_ranges > 0;
	if dropping {
		s.drop_ranges -= 1;
	}
	let (item, total, data) = s.sessions.get_mut(id).unwrap();
	// The size arrives with the first range.
	if *total == 0 {
		*total = size;
	}
	assert_eq!(*total, size);
	if start != data.len() as u64 {
		return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
	}
	if dropping {
		data.extend_from_slice(&body[..body.len() / 2]);
		drop(guard);
		// Closes the connection without an answer.
		panic!("fake network drop");
	}
	data.extend_from_slice(body);
	let next = data.len() as u64;
	let item = item.clone();
	s.ranges += 1;
	if next == size {
		let (_, _, data) = s.sessions.remove(id).unwrap();
		s.uploaded.insert(item, data);
		return (
			StatusCode::CREATED,
			Json(json!({"name": "done", "size": size, "file": {}})),
		)
			.into_response();
	}
	(
		StatusCode::ACCEPTED,
		Json(json!({"nextExpectedRanges": [format!("{next}-")]})),
	)
		.into_response()
}

/// Folder listings and folder creation, addressed by item path the way Graph does it.
async fn children(
	State(state): State<Shared>,
	method: axum::http::Method,
	headers: HeaderMap,
	uri: Uri,
	body: Bytes,
) -> Response {
	if let Some(id) = uri.path().strip_prefix("/upload/") {
		let holds = {
			let mut s = state.lock().unwrap();
			let began = s.sessions.get(id).is_some_and(|it| !it.2.is_empty());
			let holds = s.hold_second_range && began && method == axum::http::Method::PUT;
			s.held += u32::from(holds);
			holds
		};
		if holds {
			return std::future::pending().await;
		}
		return upload_session(&state, &method, &headers, id, &body);
	}
	if !authorized(&state, &headers) {
		return StatusCode::UNAUTHORIZED.into_response();
	}
	if method == axum::http::Method::DELETE {
		let path = uri.path().to_string();
		if path.starts_with("/v1.0/me/drive/root:/Sumiu") {
			return StatusCode::NOT_FOUND.into_response();
		}
		state.lock().unwrap().deleted.push(path);
		return StatusCode::NO_CONTENT.into_response();
	}
	if method == axum::http::Method::POST {
		if let Some(item) = uri.path().strip_suffix(":/createUploadSession") {
			let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
			assert_eq!(body["item"]["@microsoft.graph.conflictBehavior"], "replace");
			let mut s = state.lock().unwrap();
			let id = format!("s{}", s.sessions.len() + s.uploaded.len() + 1);
			// The size arrives with the first range; record it then.
			s.sessions
				.insert(id.clone(), (item.to_string(), 0, Vec::new()));
			let url = format!("{}/upload/{id}", s.base_url);
			return Json(json!({"uploadUrl": url, "expirationDateTime": "2030-01-01T00:00:00Z"}))
				.into_response();
		}
		let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
		assert_eq!(body["@microsoft.graph.conflictBehavior"], "fail");
		assert!(body["folder"].is_object());
		let name = body["name"].as_str().unwrap_or_default().to_string();
		let parent = uri.path().to_string();
		// The parent must be a folder Graph knows, and names are unique in it.
		let known = parent == "/v1.0/me/drive/root/children"
			|| state
				.lock()
				.unwrap()
				.created
				.iter()
				.any(|(p, n)| parent == child_url(p, n));
		if !known {
			return StatusCode::NOT_FOUND.into_response();
		}
		let mut s = state.lock().unwrap();
		if s.created
			.iter()
			.any(|c| *c == (parent.clone(), name.clone()))
		{
			return (
				StatusCode::CONFLICT,
				Json(json!({"error": {"code": "nameAlreadyExists"}})),
			)
				.into_response();
		}
		s.created.push((parent, name.clone()));
		return (
			StatusCode::CREATED,
			Json(json!({"name": name, "folder": {}})),
		)
			.into_response();
	}
	let base_url = state.lock().unwrap().base_url.clone();
	let page = match (uri.path(), uri.query()) {
		// A personal OneDrive root: a folder, a file, the Personal Vault (only a
		// `remoteItem` facet) and a OneNote notebook (`package`), over two pages.
		("/v1.0/me/drive/root/children", None) => json!({
			"value": [
				{"name": "Documentos", "size": 4096, "folder": {"childCount": 1},
				 "eTag": "\"{D0C},1\"", "lastModifiedDateTime": "2026-12-01T10:00:00Z"},
				{"name": "Cofre Pessoal", "remoteItem": {"id": "vault"}},
				{"name": "Notas", "package": {"type": "oneNote"}},
			],
			"@odata.nextLink": format!("{base_url}/v1.0/me/drive/root/children?$skiptoken=2"),
		}),
		("/v1.0/me/drive/root/children", Some("$skiptoken=2")) => json!({
			"value": [
				{"name": "nota.txt", "size": 12, "file": {"mimeType": "text/plain"},
				 "eTag": "\"{F1},3\"", "lastModifiedDateTime": "2026-12-02T10:00:00Z",
				 "createdDateTime": "2026-12-01T09:00:00Z"},
			],
		}),
		("/v1.0/me/drive/root:/Documentos/Relat%C3%B3rio%20%231:/children", None) => json!({
			"value": [{"name": "dados.csv", "size": 30, "file": {}}],
		}),
		_ => {
			return (
				StatusCode::NOT_FOUND,
				Json(json!({"error": {"code": "itemNotFound"}})),
			)
				.into_response()
		}
	};
	Json(page).into_response()
}

/// The children URL of folder `name` inside the folder whose children URL is `parent`.
fn child_url(parent: &str, name: &str) -> String {
	let name = url::form_urlencoded::byte_serialize(name.as_bytes())
		.collect::<String>()
		.replace('+', "%20");
	match parent.strip_suffix("/root/children") {
		Some(drive) => format!("{drive}/root:/{name}:/children"),
		None => parent.replace(":/children", &format!("/{name}:/children")),
	}
}

async fn start_fake() -> (Shared, String) {
	let state: Shared = Arc::default();
	let app = Router::new()
		.route("/common/oauth2/v2.0/token", post(token))
		.route("/v1.0/me", get(me))
		.route("/v1.0/me/drive", get(drive))
		.fallback(children)
		// Upload ranges are 10 MiB, above axum's 2 MiB default.
		.layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
		.with_state(state.clone());
	let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
		.await
		.unwrap();
	let base_url = format!("http://{}", listener.local_addr().unwrap());
	state.lock().unwrap().base_url = base_url.clone();
	tokio::spawn(async move {
		axum::serve(listener, app).await.unwrap();
	});
	(state, base_url)
}

async fn wait_for(
	core: &Core,
	library_id: uuid::Uuid,
	session_id: uuid::Uuid,
) -> Result<ConnectStatus, Box<dyn std::error::Error + Send + Sync>> {
	for _ in 0..100 {
		let status = core
			.context
			.integrations
			.connect_status(library_id, session_id)
			.await
			.unwrap();
		if status != ConnectStatus::Pending {
			return Ok(status);
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	Err("sign-in did not finish".into())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn onedrive_sign_in_rotation_custom_client_and_removal() -> TestResult {
	// The service logs why a mount has no location and carries on. A scheduled run failed
	// on that location once and its output did not say why, so a failure prints the logs.
	let _ = tracing_subscriber::fmt()
		.with_max_level(tracing::Level::WARN)
		.with_test_writer()
		.try_init();
	let _env = ENV_LOCK.lock().await;
	let (fake, base_url) = start_fake().await;
	// Set before Core starts: the integration service reads the endpoints once.
	std::env::set_var("WINGDRIVE_MICROSOFT_ENDPOINTS_BASE", &base_url);
	std::env::set_var("WINGDRIVE_MICROSOFT_CLIENT_ID", APP_CLIENT);

	let temp = TempDir::new()?;
	let core = Core::new(temp.path().join("data")).await?;
	let library = core
		.libraries
		.create_library("Microsoft", None, core.context.clone())
		.await?;
	let integrations = core.context.integrations.clone();
	let store = IntegrationStore::for_library(&library);

	let clients = integrations.microsoft_clients(&store).await?;
	assert_eq!(
		clients.app.map(|a| a.client_id).as_deref(),
		Some(APP_CLIENT)
	);
	assert_eq!(clients.custom_client_id, None);

	// Sign in with WingDrive's app registration.
	let (session_id, auth_url) = integrations
		.start_microsoft_connect(library.clone(), ConnectionMode::App, None)
		.await?;
	let url = url::Url::parse(&auth_url)?;
	let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
	assert_eq!(query["client_id"], APP_CLIENT);
	assert_eq!(query["code_challenge_method"], "S256");
	assert!(query["redirect_uri"].starts_with("http://localhost:"));
	assert!(query["redirect_uri"].ends_with("/oauth/callback"));
	let callback = query["redirect_uri"].replace("localhost", "127.0.0.1");
	let page = reqwest::get(format!(
		"{callback}?code=code-carla&state={}",
		query["state"]
	))
	.await?
	.text()
	.await?;
	assert!(page.contains("Microsoft"));

	let ConnectStatus::Completed { account } = wait_for(&core, library.id(), session_id).await?
	else {
		panic!("sign-in failed");
	};
	assert_eq!(account.provider, IntegrationProvider::Microsoft);
	assert_eq!(account.email, "carla@outlook.com");
	assert_eq!(account.name.as_deref(), Some("Carla"));
	assert_eq!(account.mode, ConnectionMode::App);
	let drive = account
		.drive
		.clone()
		.expect("OneDrive is mounted on connect");
	assert!(drive.mounted);
	assert_eq!(drive.identifier, "carla@outlook.com");

	// The volume and its sidebar location point at onedrive://.
	let volume = core
		.context
		.volume_manager
		.get_volume(&VolumeFingerprint(drive.fingerprint.clone()))
		.await
		.expect("volume registered");
	assert_eq!(
		volume.mount_point.to_string_lossy(),
		"onedrive://carla@outlook.com"
	);
	assert_eq!(volume.total_capacity, 5368709120);
	let locations = wing_core::location::LocationManager::new(core.context.events.as_ref().clone())
		.list_locations(&library)
		.await?;
	assert!(locations
		.iter()
		.any(|l| l.path.to_string_lossy() == "onedrive://carla@outlook.com/"));

	// Reading the quota refreshed the expired token; the rotated refresh token is stored.
	let mut stored = String::new();
	for _ in 0..100 {
		stored = store
			.microsoft_account("ms-carla")
			.await?
			.expect("account saved")
			.refresh_token;
		if stored != "rt-0" {
			break;
		}
		tokio::time::sleep(Duration::from_millis(50)).await;
	}
	assert_eq!(stored, fake.lock().unwrap().refresh_token);
	assert!(fake.lock().unwrap().rotations >= 1);
	assert_eq!(
		fake.lock().unwrap().secrets_sent,
		0,
		"public clients send no secret"
	);

	// The custom mode needs the user's own app registration.
	assert!(matches!(
		integrations
			.start_microsoft_connect(library.clone(), ConnectionMode::Custom, None)
			.await,
		Err(IntegrationError::CustomClientMissing(_))
	));
	store
		.set_microsoft_client(Some(&MicrosoftClient {
			client_id: OWN_CLIENT.into(),
		}))
		.await?;
	let (custom_session, custom_url) = integrations
		.start_microsoft_connect(
			library.clone(),
			ConnectionMode::Custom,
			Some("carla@outlook.com".into()),
		)
		.await?;
	let custom_query: HashMap<_, _> = url::Url::parse(&custom_url)?
		.query_pairs()
		.into_owned()
		.collect();
	assert_eq!(custom_query["client_id"], OWN_CLIENT);
	assert_eq!(custom_query["login_hint"], "carla@outlook.com");
	assert!(
		integrations
			.cancel_connect(library.id(), custom_session)
			.await
	);

	// Removing the account unmounts OneDrive and forgets the grant.
	integrations
		.remove_account(&library, "ms-carla", true)
		.await?;
	assert!(integrations.list_accounts(&library).await?.is_empty());
	assert!(core
		.context
		.volume_manager
		.get_volume(&VolumeFingerprint(drive.fingerprint))
		.await
		.is_none());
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

/// The Microsoft operations the desktop app calls, through the daemon's RPC entry point.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn microsoft_operations_through_rpc() -> TestResult {
	let _env = ENV_LOCK.lock().await;
	let (_fake, base_url) = start_fake().await;
	std::env::set_var("WINGDRIVE_MICROSOFT_ENDPOINTS_BASE", &base_url);
	std::env::set_var("WINGDRIVE_MICROSOFT_CLIENT_ID", APP_CLIENT);

	let temp = TempDir::new()?;
	let core = Arc::new(Core::new(temp.path().join("data")).await?);
	let library = core
		.libraries
		.create_library("Microsoft RPC", None, core.context.clone())
		.await?;

	let clients = rpc(
		&core,
		&library,
		"query:integrations.microsoft.client",
		json!({}),
	)
	.await?;
	assert_eq!(clients["app"]["client_id"], APP_CLIENT);
	assert!(clients["custom_client_id"].is_null());
	let error = rpc(
		&core,
		&library,
		"action:integrations.microsoft.set_client.input",
		json!({ "client_id": "not-a-guid" }),
	)
	.await
	.unwrap_err();
	assert!(error.contains("00000000-0000"), "{error}");
	let saved = rpc(
		&core,
		&library,
		"action:integrations.microsoft.set_client.input",
		json!({ "client_id": OWN_CLIENT.to_uppercase() }),
	)
	.await?;
	assert_eq!(
		saved["custom_client_id"], OWN_CLIENT,
		"the ID is stored lowercase"
	);
	let cleared = rpc(
		&core,
		&library,
		"action:integrations.microsoft.set_client.input",
		json!({ "client_id": null }),
	)
	.await?;
	assert!(cleared["custom_client_id"].is_null());

	let started = rpc(
		&core,
		&library,
		"action:integrations.microsoft.connect.input",
		json!({ "mode": "app", "login_hint": null }),
	)
	.await?;
	let url = url::Url::parse(started["auth_url"].as_str().unwrap())?;
	let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
	assert_eq!(query["client_id"], APP_CLIENT);
	let callback = query["redirect_uri"].replace("localhost", "127.0.0.1");
	reqwest::get(format!(
		"{callback}?code=code-carla&state={}",
		query["state"]
	))
	.await?;
	let session_id: uuid::Uuid = serde_json::from_value(started["session_id"].clone())?;
	let ConnectStatus::Completed { account } = wait_for(&core, library.id(), session_id).await?
	else {
		panic!("sign-in failed");
	};

	let unmounted = rpc(
		&core,
		&library,
		"action:integrations.onedrive.mount.input",
		json!({ "account_id": account.id, "mounted": false }),
	)
	.await?;
	assert!(unmounted["drive"].is_null());
	let fingerprint = account.drive.clone().expect("drive").fingerprint;
	assert!(core
		.context
		.volume_manager
		.get_volume(&VolumeFingerprint(fingerprint.clone()))
		.await
		.is_none());
	let mounted = rpc(
		&core,
		&library,
		"action:integrations.onedrive.mount.input",
		json!({ "account_id": account.id, "mounted": true }),
	)
	.await?;
	assert_eq!(mounted["drive"]["mounted"], true);
	assert_eq!(mounted["drive"]["identifier"], "carla@outlook.com");
	assert!(core
		.context
		.volume_manager
		.get_volume(&VolumeFingerprint(fingerprint))
		.await
		.is_some());
	let error = rpc(
		&core,
		&library,
		"action:integrations.onedrive.mount.input",
		json!({ "account_id": "ms-nobody", "mounted": true }),
	)
	.await
	.unwrap_err();
	assert!(error.contains("ms-nobody"), "{error}");

	core.shutdown().await?;
	Ok(())
}

/// Listing goes to Graph directly: it skips the Personal Vault and OneNote
/// notebooks, which OpenDAL cannot parse, follows `@odata.nextLink`, and
/// percent-encodes each name in a path.
#[tokio::test]
async fn onedrive_listing_skips_unsupported_items_and_follows_pages() -> TestResult {
	let (fake, base_url) = start_fake().await;
	fake.lock().unwrap().access_tokens.push("at-list".into());
	let endpoints = MicrosoftEndpoints::for_base_url(&base_url);
	let tokens = Arc::new(MicrosoftTokenSource::new(
		reqwest::Client::new(),
		endpoints.clone(),
		MicrosoftClient {
			client_id: APP_CLIENT.into(),
		},
		"rt-unused".into(),
		None,
	));
	tokens.seed("at-list".into(), 3600).await;
	let backend = OneDriveBackend::new(reqwest::Client::new(), endpoints, tokens);

	let mut root = backend.read_dir(Path::new("/")).await?;
	root.sort_by(|a, b| a.name.cmp(&b.name));
	let names: Vec<_> = root.iter().map(|e| e.name.as_str()).collect();
	assert_eq!(names, ["Documentos", "nota.txt"]);
	assert_eq!(root[0].kind, EntryKind::Directory);
	assert_eq!(root[0].size, 0);
	assert_eq!(root[1].kind, EntryKind::File);
	assert_eq!(root[1].size, 12);
	assert_eq!(root[1].revision.as_deref(), Some("\"{F1},3\""));
	assert!(root[1].modified.is_some() && root[1].created.is_some());

	let nested = backend
		.read_dir(Path::new("Documentos/Relatório #1"))
		.await?;
	assert_eq!(nested.len(), 1);
	assert_eq!(nested[0].name, "dados.csv");

	assert!(matches!(
		backend.read_dir(Path::new("/Sumiu")).await,
		Err(VolumeError::NotFound(_))
	));

	// A folder in the drive root, then a nested path with every parent created.
	backend
		.create_directory(Path::new("/WingDrive-Test"), false)
		.await?;
	backend
		.create_directory(Path::new("/WingDrive-Test/a b/ção"), true)
		.await?;
	// Creating a folder that exists is not an error.
	backend
		.create_directory(Path::new("WingDrive-Test"), false)
		.await?;
	let created = fake.lock().unwrap().created.clone();
	assert_eq!(
		created,
		[
			(
				"/v1.0/me/drive/root/children".to_string(),
				"WingDrive-Test".to_string()
			),
			(
				"/v1.0/me/drive/root:/WingDrive-Test:/children".to_string(),
				"a b".to_string()
			),
			(
				"/v1.0/me/drive/root:/WingDrive-Test/a%20b:/children".to_string(),
				"ção".to_string()
			),
		]
	);
	// Deleting sends one request per item, a folder included.
	backend.delete(Path::new("/WingDrive-Test/a b")).await?;
	backend.trash(Path::new("Documentos/Relatório #1")).await?;
	assert_eq!(
		fake.lock().unwrap().deleted,
		[
			"/v1.0/me/drive/root:/WingDrive-Test/a%20b".to_string(),
			"/v1.0/me/drive/root:/Documentos/Relat%C3%B3rio%20%231".to_string(),
		]
	);
	assert!(matches!(
		backend.delete(Path::new("/Sumiu")).await,
		Err(VolumeError::NotFound(_))
	));
	assert!(backend.delete(Path::new("/")).await.is_err());
	// Without `recursive`, a missing parent is an error.
	assert!(matches!(
		backend
			.create_directory(Path::new("/Falta/filha"), false)
			.await,
		Err(VolumeError::NotFound(_))
	));
	Ok(())
}

/// Uploads from a file go through an upload session in 320 KiB-aligned ranges
/// and continue from the byte Graph reports after the connection drops in the
/// middle of a range, instead of sending the file again.
#[tokio::test]
async fn onedrive_upload_resumes_after_dropped_connections() -> TestResult {
	let (fake, base_url) = start_fake().await;
	fake.lock().unwrap().access_tokens.push("at-up".into());
	let endpoints = MicrosoftEndpoints::for_base_url(&base_url);
	let tokens = Arc::new(MicrosoftTokenSource::new(
		reqwest::Client::new(),
		endpoints.clone(),
		MicrosoftClient {
			client_id: APP_CLIENT.into(),
		},
		"rt-unused".into(),
		None,
	));
	tokens.seed("at-up".into(), 3600).await;
	let backend = OneDriveBackend::new(reqwest::Client::new(), endpoints, tokens);

	let temp = TempDir::new()?;
	// Two full ranges and a short last one.
	let big: Vec<u8> = (0..25 * 1024 * 1024u32)
		.map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
		.collect();
	let local = temp.path().join("big.bin");
	std::fs::write(&local, &big)?;

	fake.lock().unwrap().drop_ranges = 3;
	let reports = std::sync::Mutex::new(Vec::new());
	let written = backend
		.write_from_file_reporting(Path::new("/Backups/big file.bin"), &local, &|bytes| {
			reports.lock().unwrap().push(bytes)
		})
		.await?;
	assert_eq!(written, big.len() as u64);
	// Progress follows what Graph confirmed after each drop, never restarts at 0.
	const MIB: u64 = 1024 * 1024;
	assert_eq!(
		reports.into_inner().unwrap(),
		[0, 5 * MIB, 10 * MIB, 15 * MIB, 25 * MIB]
	);

	let s = fake.lock().unwrap();
	assert_eq!(s.drop_ranges, 0);
	assert_eq!(
		s.session_auth, 0,
		"session URLs must not get the access token"
	);
	assert!(s.sessions.is_empty());
	// Each drop kept half of a 10 MiB range and was followed by one status
	// query, so the upload went on from 5, 10 and 15 MiB, and one last whole
	// range finished the 25 MiB.
	assert_eq!(s.status_queries, 3);
	assert_eq!(s.ranges, 1);
	let stored = &s.uploaded["/v1.0/me/drive/root:/Backups/big%20file.bin"];
	assert!(stored == &big, "the uploaded bytes differ from the file");
	Ok(())
}

/// Graph keeps the bytes of an open session for days. One goes with an upload that fails, and
/// with one that is dropped, as a cancel does.
#[tokio::test]
async fn onedrive_closes_the_session_of_an_upload_that_ends_early() -> TestResult {
	let (fake, base_url) = start_fake().await;
	fake.lock().unwrap().access_tokens.push("at-up".into());
	let endpoints = MicrosoftEndpoints::for_base_url(&base_url);
	let tokens = Arc::new(MicrosoftTokenSource::new(
		reqwest::Client::new(),
		endpoints.clone(),
		MicrosoftClient {
			client_id: APP_CLIENT.into(),
		},
		"rt-unused".into(),
		None,
	));
	tokens.seed("at-up".into(), 3600).await;
	let backend = OneDriveBackend::new(reqwest::Client::new(), endpoints, tokens);
	let temp = TempDir::new()?;
	let local = temp.path().join("big.bin");
	std::fs::write(&local, vec![7; 25 * 1024 * 1024])?;
	let closed = async |count: u32| {
		tokio::time::timeout(Duration::from_secs(20), async {
			while fake.lock().unwrap().closed < count {
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		})
		.await
	};

	fake.lock().unwrap().refuse_second_range = true;
	let upload = backend.write_from_file(Path::new("/a.bin"), &local);
	assert!(upload.await.is_err());
	closed(1).await?;

	{
		let mut fake = fake.lock().unwrap();
		fake.refuse_second_range = false;
		fake.hold_second_range = true;
	}
	let is_held = async {
		while fake.lock().unwrap().held == 0 {
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
	};
	tokio::select! {
		done = backend.write_from_file(Path::new("/a.bin"), &local) => panic!("{done:?}"),
		held = tokio::time::timeout(Duration::from_secs(20), is_held) => held?,
	}
	closed(2).await?;
	let fake = fake.lock().unwrap();
	assert!(fake.sessions.is_empty());
	assert!(fake.uploaded.is_empty());
	Ok(())
}
