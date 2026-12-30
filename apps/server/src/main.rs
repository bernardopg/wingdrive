use axum::{
	body::Body,
	extract::{FromRequestParts, Request, State},
	http::{header, StatusCode, Uri},
	middleware::{self, Next},
	response::{
		sse::{Event as SseEvent, KeepAlive, Sse},
		IntoResponse, Response,
	},
	routing::{get, post},
	Json, Router,
};
use axum_extra::{headers::authorization::Basic, headers::Authorization, TypedHeader};
use clap::Parser;
use futures::stream::{Stream, StreamExt};
use rust_embed::Embed;
use secstr::SecStr;
use std::{
	collections::HashMap,
	convert::Infallible,
	net::SocketAddr,
	path::{Path, PathBuf},
	sync::Arc,
	time::Duration,
};
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	net::TcpStream,
	signal,
	sync::{mpsc, RwLock},
};
use tokio_stream::wrappers::ReceiverStream;
use tracing::{info, warn};
use wing_core::infra::daemon::{
	address::{
		check_instance_name, find_daemon, instance_data_dir, recorded_address, Claim, ClaimError,
		Listen,
	},
	client::DaemonClient,
	types::{DaemonRequest, DaemonResponse},
};

mod event_stream;

/// Embedded web UI assets, built from `apps/web` via `bun run build`.
/// In debug builds, files are read from disk at request time, so editing
/// `apps/web/dist/` after a rebuild of the frontend is picked up live.
/// In release builds, contents are baked into the binary.
#[derive(Embed)]
#[folder = "../web/dist/"]
// Source maps are about 18 MB of the release binary and nothing serves them.
#[exclude = "*.map"]
struct WebAssets;

#[derive(Clone)]
struct AppState {
	auth: HashMap<String, SecStr>,
	socket_addr: String,
	data_dir: PathBuf,
	event_streams: event_stream::EventStreams,
}

/// Basic auth middleware
async fn basic_auth(State(state): State<AppState>, request: Request, next: Next) -> Response {
	let request = if !state.auth.is_empty() {
		let (mut parts, body) = request.into_parts();

		let Ok(TypedHeader(Authorization(hdr))) =
			TypedHeader::<Authorization<Basic>>::from_request_parts(&mut parts, &()).await
		else {
			return Response::builder()
				.status(401)
				.header("WWW-Authenticate", "Basic realm=\"WingDrive\"")
				.body("Unauthorized".into_response().into_body())
				.expect("hardcoded response will be valid");
		};
		let request = Request::from_parts(parts, body);

		if state
			.auth
			.get(hdr.username())
			.map(|pass| *pass == SecStr::from(hdr.password()))
			!= Some(true)
		{
			return Response::builder()
				.status(401)
				.header("WWW-Authenticate", "Basic realm=\"WingDrive\"")
				.body("Unauthorized".into_response().into_body())
				.expect("hardcoded response will be valid");
		}

		request
	} else {
		request
	};

	next.run(request).await
}

/// Health check endpoint
async fn health() -> &'static str {
	"OK"
}

/// The HTTP routes. `/health` stays outside basic auth so container health
/// checks and uptime monitors can reach it without credentials; it reveals
/// nothing but "OK".
fn app_router(state: AppState) -> Router {
	let protected = Router::new()
		.route("/rpc", post(daemon_rpc))
		.route("/events", get(events_sse))
		.route("/events/stream", get(event_stream::open))
		.route("/events/stream/{id}", post(event_stream::subscribe))
		.route(
			"/sidecar/{library_id}/{content_uuid}/{kind}/{*variant}",
			get(serve_sidecar),
		)
		.fallback(serve_web)
		.layer(middleware::from_fn_with_state(state.clone(), basic_auth));

	Router::new()
		.route("/health", get(health))
		.merge(protected)
		.with_state(state)
}

/// Whether the server bound to `host:port` answers `GET /health` with 200.
/// A wildcard bind address is probed on the IPv6 and then the IPv4 loopback.
fn health_check(host: std::net::IpAddr, port: u16) -> bool {
	use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

	let targets: Vec<IpAddr> = if host.is_unspecified() {
		vec![Ipv6Addr::LOCALHOST.into(), Ipv4Addr::LOCALHOST.into()]
	} else {
		vec![host]
	};

	targets
		.into_iter()
		.any(|ip| probe_health(SocketAddr::new(ip, port)).unwrap_or(false))
}

fn probe_health(addr: SocketAddr) -> std::io::Result<bool> {
	use std::io::{Read, Write};

	let timeout = Duration::from_secs(5);
	let mut stream = std::net::TcpStream::connect_timeout(&addr, timeout)?;
	stream.set_read_timeout(Some(timeout))?;
	stream.set_write_timeout(Some(timeout))?;
	stream.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;

	// The status line is all we need: "HTTP/1.1 200 OK".
	let mut head = Vec::new();
	stream.take(32).read_to_end(&mut head)?;
	Ok(head.split(|b| *b == b' ').nth(1) == Some(b"200"))
}

/// Serve the embedded web UI. Looks up the requested path in `WebAssets`;
/// if not found, falls back to `index.html` so client-side routing in the
/// SPA continues to work for deep links like `/explorer/foo/bar`.
async fn serve_web(uri: Uri) -> Response {
	let path = uri.path().trim_start_matches('/');
	// A sidecar address that lacks its last parts does not match the sidecar route.
	// The app's page would answer it with a 200, as if the sidecar existed.
	if path.starts_with("sidecar/") {
		return plain_status(StatusCode::NOT_FOUND, "incomplete sidecar address");
	}
	let lookup = if path.is_empty() { "index.html" } else { path };

	if let Some(asset) = WebAssets::get(lookup) {
		let mime = mime_guess::from_path(lookup).first_or_octet_stream();
		return Response::builder()
			.header(header::CONTENT_TYPE, mime.as_ref())
			.body(Body::from(asset.data.into_owned()))
			.expect("static asset response is well-formed");
	}

	if let Some(index) = WebAssets::get("index.html") {
		return Response::builder()
			.header(header::CONTENT_TYPE, "text/html; charset=utf-8")
			.body(Body::from(index.data.into_owned()))
			.expect("index.html response is well-formed");
	}

	// Web bundle is missing entirely — wing-server was built without `apps/web/dist`.
	Response::builder()
		.status(StatusCode::NOT_FOUND)
		.header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
		.body(Body::from(
			"WingDrive web UI is not bundled in this build. \
			 Run `bun run build` in `apps/web/` and rebuild wing-server.",
		))
		.expect("missing-bundle response is well-formed")
}

/// Locate a library folder by its UUID. Library directory names are
/// user-chosen, so each library.json is read to match the id.
async fn find_library_folder(data_dir: &std::path::Path, library_id: &str) -> Option<PathBuf> {
	let mut entries = tokio::fs::read_dir(data_dir.join("libraries")).await.ok()?;
	while let Ok(Some(entry)) = entries.next_entry().await {
		let path = entry.path();
		if !wing_core::branding::is_library_dir_name(&path) {
			continue;
		}
		let Ok(contents) = tokio::fs::read_to_string(path.join("library.json")).await else {
			continue;
		};
		let Ok(json) = serde_json::from_str::<serde_json::Value>(&contents) else {
			continue;
		};
		if json.get("id").and_then(|v| v.as_str()) == Some(library_id) {
			return Some(path);
		}
	}
	None
}

/// What to do with the previews of a library. They are readable files in its
/// folder, so the password of the library does not protect them by itself.
#[derive(Debug, PartialEq, Eq)]
enum PreviewAccess {
	/// No password: serve them and let the browser keep them.
	Open,
	/// Protected and unlocked: serve them, but nothing may stay in a cache that
	/// outlives the lock.
	Unlocked,
	/// Protected, and the daemon does not say that it is unlocked.
	Locked,
}

async fn preview_access(
	socket_addr: &str,
	folder: &std::path::Path,
	library_id: &str,
) -> PreviewAccess {
	match wing_core::infra::db::is_encrypted(&folder.join("library.db")).await {
		Ok(false) => return PreviewAccess::Open,
		// Nothing is encrypted in a folder without a database.
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return PreviewAccess::Open,
		Ok(true) => {}
		Err(e) => {
			warn!("Could not read the library database header: {}", e);
			return PreviewAccess::Locked;
		}
	}
	let request = DaemonRequest::Query {
		method: "query:libraries.protection".to_string(),
		library_id: None,
		payload: serde_json::json!({ "library_id": library_id }),
	};
	let answer = tokio::time::timeout(
		Duration::from_secs(5),
		DaemonClient::new(socket_addr.to_string()).send(&request),
	)
	.await;
	match answer {
		Ok(Ok(DaemonResponse::JsonOk(libraries))) if libraries[0]["unlocked"] == true => {
			PreviewAccess::Unlocked
		}
		_ => PreviewAccess::Locked,
	}
}

fn plain_status(status: StatusCode, message: &'static str) -> Response {
	Response::builder()
		.status(status)
		.header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
		.body(Body::from(message))
		.expect("static status response is well-formed")
}

#[derive(serde::Deserialize)]
struct SidecarQuery {
	/// Changes each time the file is made again. Clients take it from the sidecar's record.
	v: Option<String>,
}

/// Names the bytes of a sidecar. A sidecar is replaced in one step by a new file, so its time and
/// size change with them.
fn entity_tag(file: &std::fs::Metadata) -> Option<String> {
	let written = file.modified().ok()?;
	let since = written.duration_since(std::time::UNIX_EPOCH).ok()?;
	Some(format!("\"{:x}-{:x}\"", since.as_nanos(), file.len()))
}

/// Serve a sidecar file (thumbnail, thumbstrip, proxy, …) from the library's
/// sidecars tree — the HTTP twin of the desktop app's local sidecar server,
/// built on wing-core's canonical path scheme.
async fn serve_sidecar(
	State(state): State<AppState>,
	axum::extract::Path((library_id, content_uuid, kind, variant_and_ext)): axum::extract::Path<(
		String,
		String,
		String,
		String,
	)>,
	axum::extract::Query(query): axum::extract::Query<SidecarQuery>,
	headers: axum::http::HeaderMap,
) -> Response {
	use wing_core::ops::sidecar::{SidecarFormat, SidecarKind, SidecarPathBuilder, SidecarVariant};

	let Ok(content_uuid) = content_uuid.parse::<uuid::Uuid>() else {
		return plain_status(StatusCode::BAD_REQUEST, "invalid content uuid");
	};
	let Ok(kind) = SidecarKind::try_from(kind.as_str()) else {
		return plain_status(StatusCode::BAD_REQUEST, "invalid sidecar kind");
	};
	let Some((variant, ext)) = variant_and_ext.rsplit_once('.') else {
		return plain_status(StatusCode::BAD_REQUEST, "variant must carry an extension");
	};
	let Ok(variant) = SidecarVariant::parse(variant) else {
		return plain_status(StatusCode::BAD_REQUEST, "invalid variant");
	};
	let Ok(format) = SidecarFormat::try_from(ext) else {
		return plain_status(StatusCode::BAD_REQUEST, "invalid sidecar format");
	};
	let Some(library_folder) = find_library_folder(&state.data_dir, &library_id).await else {
		return plain_status(StatusCode::NOT_FOUND, "unknown library");
	};
	let access = preview_access(&state.socket_addr, &library_folder, &library_id).await;
	if access == PreviewAccess::Locked {
		return plain_status(StatusCode::LOCKED, "library is locked");
	}

	let path = SidecarPathBuilder::new(&library_folder)
		.build(&content_uuid, &kind, &variant, &format)
		.absolute_path;

	let Ok(file) = tokio::fs::File::open(&path).await else {
		return plain_status(StatusCode::NOT_FOUND, "sidecar not found");
	};
	let metadata = file.metadata().await.ok();
	let content_length = metadata.as_ref().map(|m| m.len());
	let etag = metadata.as_ref().and_then(entity_tag);

	let content_type = match format {
		SidecarFormat::Webp => "image/webp",
		SidecarFormat::Mp4 => "video/mp4",
		SidecarFormat::Json => "application/json",
		SidecarFormat::Text => "text/plain; charset=utf-8",
		SidecarFormat::MessagePack | SidecarFormat::Ply => "application/octet-stream",
	};

	// The path stays the same when a sidecar is made again. Only an address with a version
	// changes with the file, so only that one may be kept without asking. `private`, because
	// `public` lets a shared proxy keep the answer to one signed-in request and give it to
	// anyone. A protected library asks again each time, or the cache would answer after the
	// library is locked.
	let cache_control = match access {
		PreviewAccess::Open if query.v.is_some() => "private, max-age=31536000, immutable",
		PreviewAccess::Open => "private, no-cache",
		_ => "no-store",
	};
	let mut builder = Response::builder()
		.header(header::CACHE_CONTROL, cache_control)
		.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
	if let Some(etag) = etag.filter(|_| access == PreviewAccess::Open) {
		let known = headers.get(header::IF_NONE_MATCH);
		let is_known = known.is_some_and(|known| known.as_bytes() == etag.as_bytes());
		builder = builder.header(header::ETAG, etag);
		if is_known {
			return builder
				.status(StatusCode::NOT_MODIFIED)
				.body(Body::empty())
				.expect("sidecar response is well-formed");
		}
	}
	builder = builder
		.status(StatusCode::OK)
		.header(header::CONTENT_TYPE, content_type);
	if let Some(len) = content_length {
		builder = builder.header(header::CONTENT_LENGTH, len);
	}
	builder
		.body(Body::from_stream(tokio_util::io::ReaderStream::new(file)))
		.expect("sidecar response is well-formed")
}

/// The messages of `receiver` as an SSE response.
fn sse(receiver: mpsc::Receiver<String>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
	let messages = ReceiverStream::new(receiver)
		.map(|line| Ok::<SseEvent, Infallible>(SseEvent::default().data(line)));
	Sse::new(messages).keep_alive(
		KeepAlive::new()
			.interval(Duration::from_secs(15))
			.text("keep-alive"),
	)
}

/// Bridge every event of the daemon to an SSE connection, for scripts and monitors.
/// The web UI follows filters on [`event_stream`] instead.
///
/// Opens a dedicated TCP connection to the daemon, sends a Subscribe request
/// covering the full set of broadcast events, and forwards each Event /
/// LogMessage line as an SSE message. The browser receives a continuous
/// stream of typed JSON payloads as long as the connection is held open.
///
/// When the SSE client disconnects, the spawned task's send fails and the
/// task exits, dropping the daemon TCP connection.
async fn events_sse(
	State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
	let (tx, rx) = mpsc::channel::<String>(64);
	let socket_addr = state.socket_addr.clone();

	tokio::spawn(async move {
		if let Err(e) = bridge_daemon_events(socket_addr, tx).await {
			tracing::warn!("event bridge ended: {}", e);
		}
	});

	sse(rx)
}

/// Connect to the daemon socket, subscribe to its event stream, and forward
/// each Event/LogMessage line into the channel. Returns Err on transport
/// failure or when the receiver is dropped.
async fn bridge_daemon_events(
	socket_addr: String,
	tx: mpsc::Sender<String>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let stream = TcpStream::connect(&socket_addr).await?;
	let (reader, mut writer) = stream.into_split();

	// Subscribe with empty event_types meaning "all", and no filter.
	let subscribe = serde_json::json!({
		"Subscribe": {
			"event_types": [],
			"filter": null,
		}
	});
	let line = serde_json::to_string(&subscribe)?;
	writer.write_all(line.as_bytes()).await?;
	writer.write_all(b"\n").await?;

	let mut reader = BufReader::new(reader);
	let mut buf = String::new();

	loop {
		buf.clear();
		let n = reader.read_line(&mut buf).await?;
		if n == 0 {
			// Daemon closed the connection.
			return Ok(());
		}
		let trimmed = buf.trim();
		if trimmed.is_empty() {
			continue;
		}

		// Forward only Event/LogMessage lines; skip Subscribed/Unsubscribed
		// acks and anything else the daemon might emit.
		match serde_json::from_str::<serde_json::Value>(trimmed) {
			Ok(value) => {
				let is_payload = value.get("Event").is_some() || value.get("LogMessage").is_some();
				if !is_payload {
					continue;
				}
				if tx.send(trimmed.to_string()).await.is_err() {
					// Receiver dropped — client disconnected.
					return Ok(());
				}
			}
			Err(e) => {
				tracing::debug!("daemon emitted non-JSON line: {}", e);
				continue;
			}
		}
	}
}

/// Proxy RPC requests to the daemon via TCP
async fn daemon_rpc(
	State(state): State<AppState>,
	Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
	// Connect to daemon
	let mut stream = TcpStream::connect(&state.socket_addr).await.map_err(|e| {
		(
			StatusCode::SERVICE_UNAVAILABLE,
			format!("Daemon not available: {}", e),
		)
	})?;

	// Send request
	let request_line = serde_json::to_string(&payload)
		.map_err(|e| (StatusCode::BAD_REQUEST, format!("Invalid JSON: {}", e)))?;

	stream
		.write_all(format!("{}\n", request_line).as_bytes())
		.await
		.map_err(|e| {
			(
				StatusCode::INTERNAL_SERVER_ERROR,
				format!("Write failed: {}", e),
			)
		})?;

	// Read response
	let mut reader = BufReader::new(stream);
	let mut response_line = String::new();

	reader.read_line(&mut response_line).await.map_err(|e| {
		(
			StatusCode::INTERNAL_SERVER_ERROR,
			format!("Read failed: {}", e),
		)
	})?;

	// Parse and return
	let response: serde_json::Value = serde_json::from_str(&response_line).map_err(|e| {
		(
			StatusCode::INTERNAL_SERVER_ERROR,
			format!("Invalid response: {}", e),
		)
	})?;

	Ok(Json(response))
}

#[derive(Parser, Debug)]
#[command(name = "wing-server", version, about = "WingDrive HTTP server")]
struct Args {
	/// Path to the WingDrive data directory
	#[arg(long, env = "DATA_DIR")]
	data_dir: Option<PathBuf>,

	/// Address to bind HTTP server. The wildcard default suits containers;
	/// bind a specific address (e.g. 127.0.0.1) when a reverse proxy such as
	/// `tailscale serve` owns the same port on other interfaces.
	#[arg(long, env = "WING_HOST", default_value = "::")]
	host: std::net::IpAddr,

	/// Port to bind HTTP server (default: 8080)
	#[arg(long, env = "PORT", default_value = "8080")]
	port: u16,

	/// Authentication credentials (format: "username:password,username2:password2")
	/// Set to "disabled" to disable auth (not recommended in production)
	#[arg(long, env = "WING_AUTH")]
	auth: Option<String>,

	/// Daemon instance name (for running multiple instances)
	#[arg(long)]
	instance: Option<String>,

	/// Loopback port of the embedded daemon's RPC socket when no `--instance`
	/// is given. A server sharing the host network with a desktop daemon,
	/// which owns 6969, needs another one: otherwise it finds that daemon
	/// running and serves the desktop's libraries instead of its own.
	#[arg(long, env = "WING_DAEMON_PORT", default_value = "6969")]
	daemon_port: u16,

	/// Enable P2P networking
	#[arg(long, env = "WING_P2P", default_value = "true")]
	p2p: bool,

	/// Ask the server already running on `--host`/`--port` whether `/health`
	/// answers, then exit with 0 (healthy) or 1. The container image runs this
	/// as its `HEALTHCHECK`, so the check needs no `curl` in the image.
	#[arg(long)]
	health_check: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
	// Initialize logging
	tracing_subscriber::fmt()
		.with_env_filter(
			tracing_subscriber::EnvFilter::try_from_default_env()
				.unwrap_or_else(|_| "info,wing_core=debug,wing_server=debug".into()),
		)
		.init();

	let args = Args::parse();

	if args.health_check {
		let healthy =
			tokio::task::spawn_blocking(move || health_check(args.host, args.port)).await?;
		std::process::exit(if healthy { 0 } else { 1 });
	}

	let server = build_server(args).await?;

	// Setup graceful shutdown
	let shutdown_signal = shutdown_signal(server.daemon_handle);

	// Start server
	let listener = tokio::net::TcpListener::bind(server.addr).await?;
	serve(listener, server.app, shutdown_signal).await?;

	Ok(())
}

/// The embedded daemon task, when this process started one.
type DaemonHandle = Arc<RwLock<tokio::task::JoinHandle<()>>>;

/// What `main` needs to serve: the routes, the bind address and the daemon
/// task this process started, if any.
struct Server {
	app: Router,
	addr: SocketAddr,
	daemon_handle: Option<DaemonHandle>,
}

/// Resolve the data directory and credentials from `args`, make sure a
/// daemon answers on the RPC socket (starting one if needed) and build the
/// routes.
async fn build_server(args: Args) -> Result<Server, Box<dyn std::error::Error>> {
	if let Some(instance) = &args.instance {
		check_instance_name(instance)?;
	}
	let base_data_dir = resolve_base_data_dir(args.data_dir);

	let data_dir = instance_data_dir(&base_data_dir, args.instance.as_deref());
	info!("Data directory: {:?}", data_dir);

	// Parse authentication
	let (auth, _disabled) = parse_auth(args.auth.as_deref());

	// Require credentials in production builds (unless explicitly disabled)
	#[cfg(not(debug_assertions))]
	if auth.is_empty() && !_disabled {
		warn!("The 'WING_AUTH' environment variable is not set!");
		warn!("If you want to disable auth set 'WING_AUTH=disabled', or");
		warn!("Provide your credentials in the following format 'WING_AUTH=username:password,username2:password2'");
		std::process::exit(1);
	}

	// Start the daemon if not already running
	let listen = match args.instance {
		Some(instance) => Listen::Instance(instance),
		None => Listen::At(format!("127.0.0.1:{}", args.daemon_port)),
	};
	let (socket_addr, daemon_handle) = start_daemon_if_needed(listen, &data_dir, args.p2p).await?;
	info!("Socket address: {}", socket_addr);

	// Build HTTP router
	let state = AppState {
		auth,
		socket_addr,
		data_dir,
		event_streams: Default::default(),
	};

	Ok(Server {
		app: app_router(state),
		addr: SocketAddr::new(args.host, args.port),
		daemon_handle,
	})
}

/// The data directory given on the command line, or the default one.
fn resolve_base_data_dir(data_dir: Option<PathBuf>) -> PathBuf {
	data_dir.unwrap_or_else(|| {
		#[cfg(not(debug_assertions))]
		{
			std::env::var("DATA_DIR")
				.expect("DATA_DIR must be set in production")
				.into()
		}
		#[cfg(debug_assertions)]
		{
			// Use the WingDrive resolver in dev so existing installations are adopted,
			// so `just dev-server` and `just dev-desktop` share libraries and
			// data persists between runs. Falls back to a tempdir only if the
			// home directory can't be resolved.
			std::env::var("DATA_DIR")
				.map(PathBuf::from)
				.or_else(|_| wing_core::config::default_data_dir().map_err(|_| ()))
				.unwrap_or_else(|_| {
					warn!("Could not resolve home directory; falling back to tempdir");
					let temp = tempfile::tempdir().expect("Failed to create temp dir");
					temp.path().to_path_buf()
				})
		}
	})
}

/// Serve `app` on `listener` until `shutdown` completes.
async fn serve(
	listener: tokio::net::TcpListener,
	app: Router,
	shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
	info!(
		"WingDrive Server listening on http://{}",
		listener.local_addr()?
	);
	info!("Web UI available at /");
	info!("RPC endpoint available at /rpc");
	axum::serve(listener, app)
		.with_graceful_shutdown(shutdown)
		.await
}

/// Parse authentication credentials from env var
fn parse_auth(auth_str: Option<&str>) -> (HashMap<String, SecStr>, bool) {
	let Some(input) = auth_str else {
		return (HashMap::new(), false);
	};

	if input == "disabled" {
		return (HashMap::new(), true);
	}

	let credentials = input
		.split(',')
		.enumerate()
		.filter_map(|(i, s)| {
			if s.is_empty() {
				return None;
			}

			let mut parts = s.split(':');
			let result = parts.next().and_then(|user| {
				parts
					.next()
					.map(|pass| (user.to_string(), SecStr::from(pass)))
			});

			if result.is_none() {
				warn!("Found invalid credential {i}. Skipping...");
			}
			result
		})
		.collect();

	(credentials, false)
}

/// Start the daemon if it's not already running. Returns its address, and its task when this
/// process runs it.
async fn start_daemon_if_needed(
	listen: Listen,
	data_dir: &Path,
	enable_p2p: bool,
) -> Result<(String, Option<DaemonHandle>), Box<dyn std::error::Error>> {
	// The daemon of this folder can be on another port than the one asked for here.
	let expected = match &listen {
		Listen::At(address) => recorded_address(data_dir).or_else(|| Some(address.clone())),
		Listen::Instance(name) => find_daemon(data_dir, Some(name)).await?,
	};
	if let Some(address) = expected {
		if is_daemon_running(&address).await {
			info!("✓ Daemon already running");
			return Ok((address, None));
		}
	}

	let (socket_addr, handle) = match Claim::take(data_dir, listen).await {
		Ok(claim) => {
			info!("Starting embedded daemon...");
			let socket_addr = claim.address().to_string();
			let data_dir = data_dir.to_path_buf();
			let handle = tokio::spawn(async move {
				if let Err(e) = wing_core::infra::daemon::bootstrap::serve_claimed(
					claim,
					data_dir,
					enable_p2p,
					std::future::pending(),
				)
				.await
				{
					tracing::error!("Daemon failed: {}", e);
				}
			});
			(socket_addr, Some(handle))
		}
		Err(error) => match (&error, recorded_address(data_dir)) {
			(ClaimError::DataDirInUse { .. }, Some(address)) => {
				info!("{error}; waiting for it");
				(address, None)
			}
			_ => return Err(error.to_string().into()),
		},
	};

	// Wait for daemon to be ready. Networking init (Iroh + relays) can take a
	// while when relays are unreachable, so we give it a generous window before
	// failing — better to wait than to spuriously crash on a flaky relay.
	for i in 0..300 {
		tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
		if TcpStream::connect(&socket_addr).await.is_ok() {
			info!("✓ Daemon started successfully");
			let handle = handle.map(|handle| Arc::new(RwLock::new(handle)));
			return Ok((socket_addr, handle));
		}
		if i == 30 {
			warn!("Daemon taking longer than expected to start...");
		}
	}

	Err("Daemon failed to start (connection not available after 30 seconds)".into())
}

/// Check if daemon is running by sending a ping
async fn is_daemon_running(socket_addr: &str) -> bool {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

	let mut stream = match TcpStream::connect(socket_addr).await {
		Ok(s) => s,
		Err(_) => return false,
	};

	let ping_request = serde_json::json!({"Ping": null});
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

	let (reader, _writer) = stream.into_split();
	let mut buf_reader = BufReader::new(reader);
	let mut response_line = String::new();

	matches!(
		tokio::time::timeout(
			tokio::time::Duration::from_millis(500),
			buf_reader.read_line(&mut response_line),
		)
		.await,
		Ok(Ok(_)) if !response_line.is_empty()
	)
}

/// Graceful shutdown handler.
///
/// On first signal: logs, aborts the daemon task (if we started it), and arms
/// a background force-exit that fires on either a second Ctrl+C or a 5-second
/// timeout. This returns immediately so axum can begin its graceful shutdown,
/// but long-held connections (e.g. the `/events` SSE stream held open by a
/// browser) can't block the process indefinitely.
async fn shutdown_signal(daemon_handle: Option<DaemonHandle>) {
	let ctrl_c = async {
		signal::ctrl_c()
			.await
			.expect("failed to install Ctrl+C handler");
	};

	#[cfg(unix)]
	let terminate = async {
		signal::unix::signal(signal::unix::SignalKind::terminate())
			.expect("failed to install signal handler")
			.recv()
			.await;
	};

	#[cfg(not(unix))]
	let terminate = std::future::pending::<()>();

	tokio::select! {
		() = ctrl_c => {
			info!("Received Ctrl+C, shutting down gracefully (5s timeout)...");
		}
		() = terminate => {
			info!("Received SIGTERM, shutting down gracefully (5s timeout)...");
		}
	}

	// Abort daemon task if we started it
	if let Some(handle) = daemon_handle {
		handle.write().await.abort();
	}

	// Force-exit fallback: if graceful shutdown doesn't finish (e.g. a browser
	// is holding an SSE connection open), exit on the next Ctrl+C or after 5s.
	tokio::spawn(async {
		tokio::select! {
			_ = signal::ctrl_c() => {
				warn!("Second signal received, forcing exit");
			}
			_ = tokio::time::sleep(Duration::from_secs(5)) => {
				warn!("Graceful shutdown timed out after 5s, forcing exit");
			}
		}
		std::process::exit(0);
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use axum::{
		body::{to_bytes, Body},
		http::{header, Request, StatusCode},
		middleware,
		routing::get,
		Router,
	};
	use serde_json::json;
	use std::{collections::HashMap, net::SocketAddr, path::Path};
	use tokio::{
		io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
		net::TcpListener,
	};
	use tower::ServiceExt;

	fn test_state(
		auth: HashMap<String, SecStr>,
		data_dir: PathBuf,
		socket_addr: String,
	) -> AppState {
		AppState {
			auth,
			socket_addr,
			data_dir,
			event_streams: Default::default(),
		}
	}

	async fn response_body_string(response: Response) -> String {
		let bytes = to_bytes(response.into_body(), usize::MAX)
			.await
			.expect("body should be readable");
		String::from_utf8(bytes.to_vec()).expect("body should be utf-8")
	}

	async fn spawn_mock_daemon<F, Fut>(handler: F) -> SocketAddr
	where
		F: FnOnce(tokio::net::TcpStream) -> Fut + Send + 'static,
		Fut: std::future::Future<Output = ()> + Send + 'static,
	{
		let listener = TcpListener::bind("127.0.0.1:0")
			.await
			.expect("bind mock daemon");
		let addr = listener.local_addr().expect("local addr");
		tokio::spawn(async move {
			if let Ok((stream, _)) = listener.accept().await {
				handler(stream).await;
			}
		});
		addr
	}

	#[test]
	fn source_maps_are_not_embedded() {
		assert!(WebAssets::iter().all(|path| !path.ends_with(".map")));
	}

	#[test]
	fn parse_auth_none_returns_empty() {
		let (auth, disabled) = parse_auth(None);
		assert!(auth.is_empty());
		assert!(!disabled);
	}

	#[test]
	fn parse_auth_disabled() {
		let (auth, disabled) = parse_auth(Some("disabled"));
		assert!(auth.is_empty());
		assert!(disabled);
	}

	#[test]
	fn parse_auth_single_credential() {
		let (auth, disabled) = parse_auth(Some("alice:secret"));
		assert!(!disabled);
		assert_eq!(auth.len(), 1);
		assert_eq!(auth.get("alice"), Some(&SecStr::from("secret")));
	}

	#[test]
	fn parse_auth_multiple_credentials_and_skips_invalid() {
		let (auth, disabled) = parse_auth(Some("alice:secret,,bob:pass2,invalid"));
		assert!(!disabled);
		assert_eq!(auth.len(), 2);
		assert_eq!(auth.get("alice"), Some(&SecStr::from("secret")));
		assert_eq!(auth.get("bob"), Some(&SecStr::from("pass2")));
	}

	#[test]
	fn parse_auth_password_with_colon_keeps_first_separator_behavior() {
		let (auth, disabled) = parse_auth(Some("user:pass:extra"));
		assert!(!disabled);
		assert_eq!(auth.get("user"), Some(&SecStr::from("pass")));
	}

	#[test]
	fn parse_auth_empty_username_or_password_is_accepted_as_written() {
		let (auth, disabled) = parse_auth(Some(":emptyuser,emptypass:"));
		assert!(!disabled);
		assert_eq!(auth.get(""), Some(&SecStr::from("emptyuser")));
		assert_eq!(auth.get("emptypass"), Some(&SecStr::from("")));
	}

	#[tokio::test]
	async fn health_returns_ok() {
		assert_eq!(health().await, "OK");
	}

	#[tokio::test]
	async fn health_needs_no_credentials_but_other_routes_do() {
		let mut auth = HashMap::new();
		auth.insert("alice".to_string(), SecStr::from("secret"));
		let app = app_router(test_state(
			auth,
			PathBuf::from("/tmp"),
			"127.0.0.1:1".to_string(),
		));

		let health = app
			.clone()
			.oneshot(Request::get("/health").body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(health.status(), StatusCode::OK);

		let rpc = app
			.oneshot(Request::post("/rpc").body(Body::empty()).unwrap())
			.await
			.unwrap();
		assert_eq!(rpc.status(), StatusCode::UNAUTHORIZED);
	}

	#[tokio::test]
	async fn health_check_reports_a_running_server_and_a_closed_port() {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let port = listener.local_addr().unwrap().port();
		let app = app_router(test_state(
			HashMap::new(),
			PathBuf::from("/tmp"),
			"127.0.0.1:1".to_string(),
		));
		tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

		let loopback = std::net::IpAddr::from([127, 0, 0, 1]);
		assert!(
			tokio::task::spawn_blocking(move || health_check(loopback, port))
				.await
				.unwrap()
		);

		// Nothing listens on the port once the probe's own listener is dropped.
		let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
		let closed_port = closed.local_addr().unwrap().port();
		drop(closed);
		assert!(
			!tokio::task::spawn_blocking(move || health_check(loopback, closed_port))
				.await
				.unwrap()
		);
	}

	#[tokio::test]
	async fn plain_status_sets_status_content_type_and_body() {
		let response = plain_status(StatusCode::BAD_REQUEST, "bad input");
		assert_eq!(response.status(), StatusCode::BAD_REQUEST);
		assert_eq!(
			response.headers().get(header::CONTENT_TYPE).unwrap(),
			"text/plain; charset=utf-8"
		);
		assert_eq!(response_body_string(response).await, "bad input");
	}

	#[tokio::test]
	async fn serve_web_falls_back_to_index_html_for_unknown_path() {
		let response = serve_web(Uri::from_static("/missing/path")).await;
		assert_eq!(response.status(), StatusCode::OK);
		let content_type = response
			.headers()
			.get(header::CONTENT_TYPE)
			.unwrap()
			.to_str()
			.unwrap();
		assert!(
			content_type.starts_with("text/html"),
			"unexpected content-type: {content_type}"
		);
		let body = response_body_string(response).await;
		// The built page opens with `<html lang="en">`, so match only the tag start.
		assert!(body.contains("<html"), "not an HTML page: {body}");
	}

	#[tokio::test]
	async fn serve_web_serves_index_html_for_root() {
		let response = serve_web(Uri::from_static("/")).await;
		assert_eq!(response.status(), StatusCode::OK);
		let content_type = response
			.headers()
			.get(header::CONTENT_TYPE)
			.unwrap()
			.to_str()
			.unwrap();
		assert!(
			content_type.starts_with("text/html"),
			"unexpected content-type: {content_type}"
		);
		let body = response_body_string(response).await;
		// The built page opens with `<html lang="en">`, so match only the tag start.
		assert!(body.contains("<html"), "not an HTML page: {body}");
	}

	fn basic_auth_app(state: AppState) -> Router {
		Router::new()
			.route("/protected", get(|| async { "ok" }))
			.layer(middleware::from_fn_with_state(state.clone(), basic_auth))
			.with_state(state)
	}

	#[tokio::test]
	async fn basic_auth_rejects_missing_header_when_auth_configured() {
		let mut auth = HashMap::new();
		auth.insert("alice".to_string(), SecStr::from("secret"));
		let app = basic_auth_app(test_state(
			auth,
			PathBuf::from("/tmp"),
			"127.0.0.1:1".into(),
		));

		let response = app
			.oneshot(
				Request::builder()
					.uri("/protected")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();

		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
		assert_eq!(
			response.headers().get(header::WWW_AUTHENTICATE).unwrap(),
			"Basic realm=\"WingDrive\""
		);
	}

	#[tokio::test]
	async fn basic_auth_rejects_wrong_credentials() {
		let mut auth = HashMap::new();
		auth.insert("alice".to_string(), SecStr::from("secret"));
		let app = basic_auth_app(test_state(
			auth,
			PathBuf::from("/tmp"),
			"127.0.0.1:1".into(),
		));

		let response = app
			.oneshot(
				Request::builder()
					.uri("/protected")
					.header(header::AUTHORIZATION, "Basic YWxpY2U6d3Jvbmc=") // alice:wrong
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();

		assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
	}

	#[tokio::test]
	async fn basic_auth_accepts_valid_credentials() {
		let mut auth = HashMap::new();
		auth.insert("alice".to_string(), SecStr::from("secret"));
		let app = basic_auth_app(test_state(
			auth,
			PathBuf::from("/tmp"),
			"127.0.0.1:1".into(),
		));

		let response = app
			.oneshot(
				Request::builder()
					.uri("/protected")
					.header(header::AUTHORIZATION, "Basic YWxpY2U6c2VjcmV0") // alice:secret
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();

		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(response_body_string(response).await, "ok");
	}

	#[tokio::test]
	async fn basic_auth_passes_through_when_auth_disabled() {
		let app = basic_auth_app(test_state(
			HashMap::new(),
			PathBuf::from("/tmp"),
			"127.0.0.1:1".into(),
		));

		let response = app
			.oneshot(
				Request::builder()
					.uri("/protected")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();

		assert_eq!(response.status(), StatusCode::OK);
	}

	async fn write_library(data_dir: &Path, folder_name: &str, library_id: &str) {
		let lib_dir = data_dir.join("libraries").join(folder_name);
		tokio::fs::create_dir_all(&lib_dir)
			.await
			.expect("create library dir");
		tokio::fs::write(
			lib_dir.join("library.json"),
			format!("{{\"id\":\"{}\",\"name\":\"Test\"}}", library_id),
		)
		.await
		.expect("write library.json");
	}

	#[tokio::test]
	async fn find_library_folder_returns_matching_library() {
		let tmp = tempfile::tempdir().expect("tempdir");
		write_library(tmp.path(), "My Library.winglibrary", "lib-123").await;
		write_library(tmp.path(), "Other.winglibrary", "lib-other").await;

		let found = find_library_folder(tmp.path(), "lib-123").await;
		assert_eq!(
			found,
			Some(tmp.path().join("libraries").join("My Library.winglibrary"))
		);
	}

	#[tokio::test]
	async fn find_library_folder_ignores_non_library_dirs_and_bad_json() {
		let tmp = tempfile::tempdir().expect("tempdir");
		let libraries = tmp.path().join("libraries");
		tokio::fs::create_dir_all(libraries.join("not-a-library"))
			.await
			.unwrap();
		tokio::fs::write(
			libraries.join("not-a-library/library.json"),
			"{\"id\":\"bad\"}",
		)
		.await
		.unwrap();
		tokio::fs::create_dir_all(libraries.join("Broken.winglibrary"))
			.await
			.unwrap();
		tokio::fs::write(
			libraries.join("Broken.winglibrary/library.json"),
			"not json",
		)
		.await
		.unwrap();

		let found = find_library_folder(tmp.path(), "bad").await;
		assert!(found.is_none());
	}

	#[tokio::test]
	async fn serve_sidecar_rejects_invalid_inputs() {
		let tmp = tempfile::tempdir().expect("tempdir");
		let state = test_state(
			HashMap::new(),
			tmp.path().to_path_buf(),
			"127.0.0.1:1".into(),
		);
		let app = Router::new()
			.route(
				"/sidecar/{library_id}/{content_uuid}/{kind}/{*variant}",
				get(serve_sidecar),
			)
			.with_state(state);

		let cases = [
			(
				"/sidecar/lib/not-a-uuid/thumb/default.webp",
				StatusCode::BAD_REQUEST,
				"invalid content uuid",
			),
			(
				"/sidecar/lib/00000000-0000-0000-0000-000000000001/nope/default.webp",
				StatusCode::BAD_REQUEST,
				"invalid sidecar kind",
			),
			(
				"/sidecar/lib/00000000-0000-0000-0000-000000000001/thumb/default",
				StatusCode::BAD_REQUEST,
				"variant must carry an extension",
			),
			(
				"/sidecar/lib/00000000-0000-0000-0000-000000000001/thumb/bad..name.webp",
				StatusCode::BAD_REQUEST,
				"invalid variant",
			),
			(
				"/sidecar/lib/00000000-0000-0000-0000-000000000001/thumb/default.exe",
				StatusCode::BAD_REQUEST,
				"invalid sidecar format",
			),
		];

		for (uri, status, msg) in cases {
			let response = app
				.clone()
				.oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
				.await
				.unwrap();
			assert_eq!(response.status(), status, "uri {uri}");
			let body = response_body_string(response).await;
			assert_eq!(body, msg, "uri {uri}");
		}
	}

	#[tokio::test]
	async fn serve_sidecar_returns_not_found_for_unknown_library_or_missing_file() {
		let tmp = tempfile::tempdir().expect("tempdir");
		let state = test_state(
			HashMap::new(),
			tmp.path().to_path_buf(),
			"127.0.0.1:1".into(),
		);
		let app = Router::new()
			.route(
				"/sidecar/{library_id}/{content_uuid}/{kind}/{*variant}",
				get(serve_sidecar),
			)
			.with_state(state);
		let uuid = "00000000-0000-0000-0000-000000000001";

		let response = app
			.clone()
			.oneshot(
				Request::builder()
					.uri(format!("/sidecar/missing/{uuid}/thumb/default.webp"))
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::NOT_FOUND);
		assert_eq!(response_body_string(response).await, "unknown library");

		write_library(tmp.path(), "Lib.winglibrary", "lib-1").await;
		let response = app
			.oneshot(
				Request::builder()
					.uri(format!("/sidecar/lib-1/{uuid}/thumb/default.webp"))
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::NOT_FOUND);
		assert_eq!(response_body_string(response).await, "sidecar not found");
	}

	/// Answers every `libraries.protection` query with `reply`, like a daemon that
	/// knows one library.
	async fn spawn_protection_daemon(reply: serde_json::Value) -> SocketAddr {
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let addr = listener.local_addr().unwrap();
		tokio::spawn(async move {
			while let Ok((stream, _)) = listener.accept().await {
				let mut reader = BufReader::new(stream);
				let mut line = String::new();
				reader.read_line(&mut line).await.unwrap();
				let request: serde_json::Value = serde_json::from_str(&line).unwrap();
				assert_eq!(request["Query"]["method"], "query:libraries.protection");
				assert_eq!(request["Query"]["payload"]["library_id"], "lib-1");
				let answer = serde_json::json!({ "JsonOk": reply });
				let mut stream = reader.into_inner();
				stream
					.write_all(answer.to_string().as_bytes())
					.await
					.unwrap();
			}
		});
		addr
	}

	#[tokio::test]
	async fn previews_of_a_protected_library_need_it_unlocked() {
		let tmp = tempfile::tempdir().unwrap();
		write_library(tmp.path(), "Lib.winglibrary", "lib-1").await;
		let folder = tmp.path().join("libraries/Lib.winglibrary");
		let id = "00000000-0000-0000-0000-000000000001";
		let previews = folder.join(format!("sidecars/content/00/00/{id}/thumbs"));
		tokio::fs::create_dir_all(&previews).await.unwrap();
		tokio::fs::write(previews.join("a.webp"), b"preview")
			.await
			.unwrap();
		let ask = |daemon: String| {
			let state = test_state(HashMap::new(), tmp.path().to_path_buf(), daemon);
			let uri = format!("/sidecar/lib-1/{id}/thumb/a.webp");
			async move {
				app_router(state)
					.oneshot(get_request(&uri, None))
					.await
					.unwrap()
			}
		};
		let nobody = || "127.0.0.1:1".to_string();

		// A readable database: no daemon is asked and the browser may keep a copy.
		tokio::fs::write(folder.join("library.db"), b"SQLite format 3\0rest")
			.await
			.unwrap();
		let response = ask(nobody()).await;
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(
			response.headers()[header::CACHE_CONTROL],
			"private, no-cache"
		);

		tokio::fs::write(folder.join("library.db"), b"salt of 16 bytes, then pages")
			.await
			.unwrap();
		let unlocked = spawn_protection_daemon(serde_json::json!([{ "unlocked": true }])).await;
		let response = ask(unlocked.to_string()).await;
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
		assert!(!response.headers().contains_key(header::ETAG));
		assert_eq!(response_body_string(response).await, "preview");

		let locked = spawn_protection_daemon(serde_json::json!([{ "unlocked": false }])).await;
		let confused = spawn_protection_daemon(serde_json::json!({})).await;
		for daemon in [locked.to_string(), confused.to_string(), nobody()] {
			let response = ask(daemon).await;
			assert_eq!(response.status(), StatusCode::LOCKED);
			assert_eq!(response_body_string(response).await, "library is locked");
		}
	}

	/// A sidecar is made again at the same path, for example after its recipe changed.
	#[tokio::test]
	async fn a_preview_that_was_made_again_is_not_answered_from_a_cache() {
		let tmp = tempfile::tempdir().unwrap();
		write_library(tmp.path(), "Lib.winglibrary", "lib-1").await;
		let id = "00000000-0000-0000-0000-000000000001";
		let previews = tmp.path().join(format!(
			"libraries/Lib.winglibrary/sidecars/content/00/00/{id}/thumbs"
		));
		tokio::fs::create_dir_all(&previews).await.unwrap();
		let file = previews.join("a.webp");
		tokio::fs::write(&file, b"first").await.unwrap();
		let state = test_state(
			HashMap::new(),
			tmp.path().to_path_buf(),
			"127.0.0.1:1".into(),
		);
		let app = app_router(state);
		let ask = |query: &str, known: Option<&str>| {
			let mut request =
				get_request(&format!("/sidecar/lib-1/{id}/thumb/a.webp{query}"), None);
			if let Some(known) = known {
				let headers = request.headers_mut();
				headers.insert(header::IF_NONE_MATCH, known.parse().unwrap());
			}
			app.clone().oneshot(request)
		};
		let header =
			|response: &Response, name| response.headers()[name].to_str().unwrap().to_owned();

		// An address with a version belongs to one file, so it is never asked for again.
		let versioned = ask("?v=1", None).await.unwrap();
		assert_eq!(
			header(&versioned, header::CACHE_CONTROL),
			"private, max-age=31536000, immutable"
		);
		assert_eq!(response_body_string(versioned).await, "first");

		// Any other one is asked for each time, and costs no transfer while the file is the same.
		let plain = ask("", None).await.unwrap();
		assert_eq!(header(&plain, header::CACHE_CONTROL), "private, no-cache");
		let etag = header(&plain, header::ETAG);
		let same = ask("", Some(&etag)).await.unwrap();
		assert_eq!(same.status(), StatusCode::NOT_MODIFIED);
		assert_eq!(header(&same, header::ETAG), etag);
		assert_eq!(response_body_string(same).await, "");

		let scratch = previews.join("new");
		tokio::fs::write(&scratch, b"again").await.unwrap();
		tokio::fs::rename(&scratch, &file).await.unwrap();
		let changed = ask("", Some(&etag)).await.unwrap();
		assert_eq!(changed.status(), StatusCode::OK);
		assert_ne!(header(&changed, header::ETAG), etag);
		assert_eq!(response_body_string(changed).await, "again");
	}

	#[tokio::test]
	async fn serve_sidecar_serves_existing_file_with_headers() {
		use wing_core::ops::sidecar::{
			SidecarFormat, SidecarKind, SidecarPathBuilder, SidecarVariant,
		};

		let tmp = tempfile::tempdir().expect("tempdir");
		let library_id = "lib-1";
		let library_folder = tmp.path().join("libraries").join("Lib.winglibrary");
		write_library(tmp.path(), "Lib.winglibrary", library_id).await;

		let content_uuid = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
		let path = SidecarPathBuilder::new(&library_folder)
			.build(
				&content_uuid,
				&SidecarKind::Thumb,
				&SidecarVariant::from("default"),
				&SidecarFormat::Webp,
			)
			.absolute_path;
		tokio::fs::create_dir_all(path.parent().unwrap())
			.await
			.unwrap();
		tokio::fs::write(&path, b"fake-webp").await.unwrap();

		let state = test_state(
			HashMap::new(),
			tmp.path().to_path_buf(),
			"127.0.0.1:1".into(),
		);
		let app = Router::new()
			.route(
				"/sidecar/{library_id}/{content_uuid}/{kind}/{*variant}",
				get(serve_sidecar),
			)
			.with_state(state);

		let response = app
			.oneshot(
				Request::builder()
					.uri("/sidecar/lib-1/00000000-0000-0000-0000-000000000001/thumb/default.webp")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();

		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(
			response.headers().get(header::CONTENT_TYPE).unwrap(),
			"image/webp"
		);
		assert_eq!(
			response.headers().get(header::CACHE_CONTROL).unwrap(),
			"private, no-cache"
		);
		assert_eq!(
			response
				.headers()
				.get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
				.unwrap(),
			"*"
		);
		assert_eq!(response.headers().get(header::CONTENT_LENGTH).unwrap(), "9");
		assert_eq!(response_body_string(response).await, "fake-webp");
	}

	#[tokio::test]
	async fn is_daemon_running_false_when_unreachable() {
		assert!(!is_daemon_running("127.0.0.1:1").await);
	}

	#[tokio::test]
	async fn is_daemon_running_true_when_ping_gets_response() {
		let addr = spawn_mock_daemon(|stream| async move {
			let (reader, mut writer) = stream.into_split();
			let mut reader = BufReader::new(reader);
			let mut line = String::new();
			if reader.read_line(&mut line).await.is_ok() {
				let _ = writer.write_all(b"{\"Pong\":null}\n").await;
			}
		})
		.await;

		assert!(is_daemon_running(&addr.to_string()).await);
	}

	#[tokio::test]
	async fn daemon_rpc_proxies_request_and_returns_response() {
		let addr = spawn_mock_daemon(|stream| async move {
			let (reader, mut writer) = stream.into_split();
			let mut reader = BufReader::new(reader);
			let mut line = String::new();
			if reader.read_line(&mut line).await.is_ok() {
				let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
				let resp = json!({"ok": true, "echo": req["method"]});
				let _ = writer
					.write_all(format!("{}\n", serde_json::to_string(&resp).unwrap()).as_bytes())
					.await;
			}
		})
		.await;

		let state = test_state(HashMap::new(), PathBuf::from("/tmp"), addr.to_string());
		let payload = json!({"jsonrpc":"2.0","method":"ping","id":1});
		let Json(response) = daemon_rpc(State(state), Json(payload))
			.await
			.expect("rpc should succeed");
		assert_eq!(response["ok"], true);
		assert_eq!(response["echo"], "ping");
	}

	#[tokio::test]
	async fn daemon_rpc_returns_service_unavailable_when_daemon_missing() {
		let state = test_state(
			HashMap::new(),
			PathBuf::from("/tmp"),
			"127.0.0.1:1".to_string(),
		);
		let err = daemon_rpc(State(state), Json(json!({"ping":true})))
			.await
			.expect_err("should fail");
		assert_eq!(err.0, StatusCode::SERVICE_UNAVAILABLE);
		assert!(err.1.contains("Daemon not available"));
	}

	#[tokio::test]
	async fn daemon_rpc_returns_internal_error_on_invalid_daemon_response() {
		let addr = spawn_mock_daemon(|stream| async move {
			let (reader, mut writer) = stream.into_split();
			let mut reader = BufReader::new(reader);
			let mut line = String::new();
			if reader.read_line(&mut line).await.is_ok() {
				let _ = writer.write_all(b"not-json\n").await;
			}
		})
		.await;

		let state = test_state(HashMap::new(), PathBuf::from("/tmp"), addr.to_string());
		let err = daemon_rpc(State(state), Json(json!({"ping":true})))
			.await
			.expect_err("should fail");
		assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
		assert!(err.1.contains("Invalid response"));
	}

	#[tokio::test]
	async fn bridge_daemon_events_forwards_event_and_log_lines_only() {
		let addr = spawn_mock_daemon(|stream| async move {
			let (reader, mut writer) = stream.into_split();
			let mut reader = BufReader::new(reader);
			let mut subscribe_line = String::new();
			if reader.read_line(&mut subscribe_line).await.is_ok() {
				let subscribe: serde_json::Value =
					serde_json::from_str(subscribe_line.trim()).unwrap();
				assert!(subscribe.get("Subscribe").is_some());
				let lines = [
					"{\"Subscribed\":true}\n",
					"{\"Event\":{\"kind\":\"test\"}}\n",
					"not-json\n",
					"{\"LogMessage\":{\"msg\":\"hello\"}}\n",
				];
				for line in lines {
					let _ = writer.write_all(line.as_bytes()).await;
				}
			}
		})
		.await;

		let (tx, mut rx) = mpsc::channel::<String>(8);
		bridge_daemon_events(addr.to_string(), tx)
			.await
			.expect("bridge should complete");

		let mut received = Vec::new();
		while let Ok(line) = rx.try_recv() {
			received.push(line);
		}
		assert_eq!(received.len(), 2);
		assert!(received[0].contains("\"Event\""));
		assert!(received[1].contains("\"LogMessage\""));
	}

	/// A mock daemon that answers every connection: a `Ping` gets `Pong`, any
	/// other request is echoed back inside `JsonOk`.
	async fn spawn_echo_daemon() -> SocketAddr {
		let listener = TcpListener::bind("127.0.0.1:0")
			.await
			.expect("bind mock daemon");
		let addr = listener.local_addr().expect("local addr");
		tokio::spawn(async move {
			while let Ok((stream, _)) = listener.accept().await {
				tokio::spawn(async move {
					let (reader, mut writer) = stream.into_split();
					let mut reader = BufReader::new(reader);
					let mut line = String::new();
					if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
						return;
					}
					let request: serde_json::Value =
						serde_json::from_str(line.trim()).unwrap_or_default();
					let reply = if request.get("Ping").is_some() {
						json!("Pong")
					} else {
						json!({ "JsonOk": request })
					};
					let _ = writer.write_all(format!("{reply}\n").as_bytes()).await;
				});
			}
		});
		addr
	}

	fn server_args(data_dir: &Path, daemon_port: u16, extra: &[&str]) -> Args {
		let port = daemon_port.to_string();
		let mut argv = vec![
			"wing-server",
			"--data-dir",
			data_dir.to_str().expect("utf-8 temp path"),
			"--host",
			"127.0.0.1",
			"--port",
			"0",
			"--daemon-port",
			&port,
		];
		argv.extend_from_slice(extra);
		Args::try_parse_from(argv).expect("arguments should parse")
	}

	#[test]
	fn args_parse_flags_and_reject_bad_values() {
		let args = Args::try_parse_from([
			"wing-server",
			"--data-dir",
			"/data",
			"--host",
			"127.0.0.1",
			"--port",
			"9000",
			"--auth",
			"alice:secret",
			"--instance",
			"dev",
			"--daemon-port",
			"7000",
			"--health-check",
		])
		.expect("arguments should parse");
		assert_eq!(args.data_dir, Some(PathBuf::from("/data")));
		assert_eq!(args.host.to_string(), "127.0.0.1");
		assert_eq!(args.port, 9000);
		assert_eq!(args.auth.as_deref(), Some("alice:secret"));
		assert_eq!(args.instance.as_deref(), Some("dev"));
		assert_eq!(args.daemon_port, 7000);
		assert!(args.health_check);

		assert!(Args::try_parse_from(["wing-server", "--host", "not-an-ip"]).is_err());
		assert!(Args::try_parse_from(["wing-server", "--port", "70000"]).is_err());
	}

	#[test]
	fn resolve_base_data_dir_keeps_an_explicit_folder() {
		let dir = PathBuf::from("/srv/wingdrive");
		assert_eq!(resolve_base_data_dir(Some(dir.clone())), dir);
	}

	#[tokio::test]
	async fn build_server_reuses_a_running_daemon_and_serves_its_routes() {
		let tmp = tempfile::tempdir().expect("tempdir");
		let daemon = spawn_echo_daemon().await;
		let args = server_args(tmp.path(), daemon.port(), &["--auth", "alice:secret"]);

		let server = build_server(args).await.expect("server should build");
		assert!(
			server.daemon_handle.is_none(),
			"a daemon already answers, so none is started"
		);
		assert_eq!(server.addr.to_string(), "127.0.0.1:0");

		let health = server
			.app
			.clone()
			.oneshot(
				Request::builder()
					.uri("/health")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(health.status(), StatusCode::OK);

		let unauthorized = server
			.app
			.clone()
			.oneshot(
				Request::builder()
					.method("POST")
					.uri("/rpc")
					.header(header::CONTENT_TYPE, "application/json")
					.body(Body::from("{\"Query\":{}}"))
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

		let rpc = server
			.app
			.oneshot(
				Request::builder()
					.method("POST")
					.uri("/rpc")
					.header(header::CONTENT_TYPE, "application/json")
					.header(header::AUTHORIZATION, "Basic YWxpY2U6c2VjcmV0") // alice:secret
					.body(Body::from("{\"Query\":{\"method\":\"query:x\"}}"))
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(rpc.status(), StatusCode::OK);
		let body: serde_json::Value =
			serde_json::from_str(&response_body_string(rpc).await).unwrap();
		assert_eq!(body["JsonOk"]["Query"]["method"], "query:x");
	}

	#[tokio::test]
	async fn serve_answers_until_shutdown_completes() {
		let tmp = tempfile::tempdir().expect("tempdir");
		let state = test_state(
			HashMap::new(),
			tmp.path().to_path_buf(),
			"127.0.0.1:1".into(),
		);
		let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
		let port = listener.local_addr().unwrap().port();
		let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
		let server = tokio::spawn(serve(listener, app_router(state), async move {
			let _ = stop_rx.await;
		}));

		let loopback = "127.0.0.1".parse().unwrap();
		let healthy = tokio::task::spawn_blocking(move || health_check(loopback, port))
			.await
			.unwrap();
		assert!(healthy);

		stop_tx.send(()).unwrap();
		tokio::time::timeout(Duration::from_secs(10), server)
			.await
			.expect("server should stop after the shutdown signal")
			.unwrap()
			.expect("server should exit cleanly");
	}

	#[tokio::test]
	async fn health_check_on_a_wildcard_address_probes_the_loopback() {
		let tmp = tempfile::tempdir().expect("tempdir");
		let state = test_state(
			HashMap::new(),
			tmp.path().to_path_buf(),
			"127.0.0.1:1".into(),
		);
		let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
		let port = listener.local_addr().unwrap().port();
		let server = tokio::spawn(async move {
			axum::serve(listener, app_router(state)).await.unwrap();
		});

		let wildcard = "0.0.0.0".parse().unwrap();
		let healthy = tokio::task::spawn_blocking(move || health_check(wildcard, port))
			.await
			.unwrap();
		server.abort();
		assert!(healthy);
	}

	#[tokio::test]
	async fn events_route_streams_daemon_events_as_sse() {
		let addr = spawn_mock_daemon(|stream| async move {
			let (reader, mut writer) = stream.into_split();
			let mut reader = BufReader::new(reader);
			let mut subscribe_line = String::new();
			if reader.read_line(&mut subscribe_line).await.is_ok() {
				let _ = writer
					.write_all(b"{\"Subscribed\":true}\n\n{\"Event\":{\"kind\":\"test\"}}\n")
					.await;
			}
		})
		.await;

		let tmp = tempfile::tempdir().expect("tempdir");
		let state = test_state(HashMap::new(), tmp.path().to_path_buf(), addr.to_string());
		let response = app_router(state)
			.oneshot(
				Request::builder()
					.uri("/events")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		assert_eq!(
			response.headers().get(header::CONTENT_TYPE).unwrap(),
			"text/event-stream"
		);

		// The daemon closes after one event, which ends the stream.
		let body = tokio::time::timeout(Duration::from_secs(10), response_body_string(response))
			.await
			.expect("stream should end when the daemon closes");
		assert_eq!(body, "data: {\"Event\":{\"kind\":\"test\"}}\n\n");
	}

	#[tokio::test]
	async fn events_route_ends_when_the_daemon_is_unreachable() {
		let tmp = tempfile::tempdir().expect("tempdir");
		let state = test_state(
			HashMap::new(),
			tmp.path().to_path_buf(),
			"127.0.0.1:1".into(),
		);
		let response = app_router(state)
			.oneshot(
				Request::builder()
					.uri("/events")
					.body(Body::empty())
					.unwrap(),
			)
			.await
			.unwrap();
		let body = tokio::time::timeout(Duration::from_secs(10), response_body_string(response))
			.await
			.expect("stream should end when the bridge fails");
		assert_eq!(body, "");
	}

	#[tokio::test]
	async fn bridge_daemon_events_stops_when_the_client_is_gone() {
		let addr = spawn_mock_daemon(|stream| async move {
			let (reader, mut writer) = stream.into_split();
			let mut reader = BufReader::new(reader);
			let mut subscribe_line = String::new();
			if reader.read_line(&mut subscribe_line).await.is_ok() {
				let _ = writer.write_all(b"{\"Event\":{\"kind\":\"test\"}}\n").await;
				// Keep the connection open: the bridge must stop on its own.
				tokio::time::sleep(Duration::from_secs(30)).await;
			}
		})
		.await;

		let (tx, rx) = mpsc::channel::<String>(8);
		drop(rx);
		tokio::time::timeout(
			Duration::from_secs(10),
			bridge_daemon_events(addr.to_string(), tx),
		)
		.await
		.expect("bridge should stop once the receiver is dropped")
		.expect("a closed client is not an error");
	}

	#[tokio::test]
	async fn daemon_rpc_reports_a_reply_that_is_not_utf8() {
		let addr = spawn_mock_daemon(|stream| async move {
			let (reader, mut writer) = stream.into_split();
			let mut reader = BufReader::new(reader);
			let mut line = String::new();
			if reader.read_line(&mut line).await.is_ok() {
				let _ = writer.write_all(b"\xff\xfe\n").await;
			}
		})
		.await;

		let state = test_state(HashMap::new(), PathBuf::from("/tmp"), addr.to_string());
		let err = daemon_rpc(State(state), Json(json!({"ping":true})))
			.await
			.expect_err("should fail");
		assert_eq!(err.0, StatusCode::INTERNAL_SERVER_ERROR);
		assert!(err.1.contains("Read failed"), "{}", err.1);
	}

	#[tokio::test]
	async fn is_daemon_running_false_when_the_daemon_closes_without_reply() {
		let addr = spawn_mock_daemon(|stream| async move {
			drop(stream);
		})
		.await;
		assert!(!is_daemon_running(&addr.to_string()).await);
	}

	#[tokio::test]
	async fn find_library_folder_skips_a_library_without_library_json() {
		let tmp = tempfile::tempdir().expect("tempdir");
		tokio::fs::create_dir_all(tmp.path().join("libraries").join("Empty.winglibrary"))
			.await
			.unwrap();
		write_library(tmp.path(), "Real.winglibrary", "lib-real").await;

		let found = find_library_folder(tmp.path(), "lib-real").await;
		assert_eq!(
			found,
			Some(tmp.path().join("libraries").join("Real.winglibrary"))
		);
	}

	#[tokio::test]
	async fn serve_sidecar_sets_the_content_type_of_each_format() {
		use wing_core::ops::sidecar::{
			SidecarFormat, SidecarKind, SidecarPathBuilder, SidecarVariant,
		};

		let tmp = tempfile::tempdir().expect("tempdir");
		let library_folder = tmp.path().join("libraries").join("Lib.winglibrary");
		write_library(tmp.path(), "Lib.winglibrary", "lib-1").await;
		let content_uuid = uuid::Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap();

		let app = Router::new()
			.route(
				"/sidecar/{library_id}/{content_uuid}/{kind}/{*variant}",
				get(serve_sidecar),
			)
			.with_state(test_state(
				HashMap::new(),
				tmp.path().to_path_buf(),
				"127.0.0.1:1".into(),
			));

		let cases = [
			(
				SidecarKind::Proxy,
				"proxy",
				SidecarFormat::Mp4,
				"mp4",
				"video/mp4",
			),
			(
				SidecarKind::Transcript,
				"transcript",
				SidecarFormat::Json,
				"json",
				"application/json",
			),
			(
				SidecarKind::Ocr,
				"ocr",
				SidecarFormat::Text,
				"txt",
				"text/plain; charset=utf-8",
			),
			(
				SidecarKind::Embeddings,
				"embeddings",
				SidecarFormat::MessagePack,
				"msgpack",
				"application/octet-stream",
			),
			(
				SidecarKind::GaussianSplat,
				"gaussian_splat",
				SidecarFormat::Ply,
				"ply",
				"application/octet-stream",
			),
		];
		for (kind, kind_str, format, ext, mime) in cases {
			let path = SidecarPathBuilder::new(&library_folder)
				.build(
					&content_uuid,
					&kind,
					&SidecarVariant::from("default"),
					&format,
				)
				.absolute_path;
			tokio::fs::create_dir_all(path.parent().unwrap())
				.await
				.unwrap();
			tokio::fs::write(&path, b"payload").await.unwrap();

			let response = app
				.clone()
				.oneshot(
					Request::builder()
						.uri(format!(
							"/sidecar/lib-1/{content_uuid}/{kind_str}/default.{ext}"
						))
						.body(Body::empty())
						.unwrap(),
				)
				.await
				.unwrap();
			assert_eq!(response.status(), StatusCode::OK, "{kind_str}.{ext}");
			assert_eq!(
				response.headers().get(header::CONTENT_TYPE).unwrap(),
				mime,
				"{kind_str}.{ext}"
			);
			assert_eq!(response_body_string(response).await, "payload");
		}
	}

	/// Addresses shared with the core, the desktop host and the TypeScript client.
	fn sidecar_fixture() -> serde_json::Value {
		serde_json::from_str(include_str!(
			"../../../packages/ts-client/src/__fixtures__/sidecar-addresses.json"
		))
		.unwrap()
	}

	fn get_request(uri: &str, login: Option<&str>) -> Request<Body> {
		let mut request = Request::builder().uri(uri);
		if let Some(login) = login {
			request = request.header(header::AUTHORIZATION, login);
		}
		request.body(Body::empty()).unwrap()
	}

	// "sam:secret"
	const LOGIN: &str = "Basic c2FtOnNlY3JldA==";

	fn locked_app(data_dir: &Path) -> Router {
		app_router(test_state(
			HashMap::from([("sam".to_string(), SecStr::from("secret"))]),
			data_dir.to_path_buf(),
			"127.0.0.1:1".into(),
		))
	}

	#[tokio::test]
	async fn shared_sidecar_addresses_need_a_login_and_their_own_library() {
		let tmp = tempfile::tempdir().unwrap();
		write_library(tmp.path(), "One.winglibrary", "lib-1").await;
		write_library(tmp.path(), "Two.winglibrary", "lib-2").await;
		let app = locked_app(tmp.path());

		for entry in sidecar_fixture()["accepted"].as_array().unwrap() {
			let route = entry["route"].as_str().unwrap();
			let file = tmp
				.path()
				.join("libraries/One.winglibrary")
				.join(entry["file"].as_str().unwrap());
			let uri = format!("/sidecar/lib-1/{route}");

			// Still pending: the answer can be retried and is not cached.
			let response = app
				.clone()
				.oneshot(get_request(&uri, Some(LOGIN)))
				.await
				.unwrap();
			assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
			assert!(response.headers().get(header::CACHE_CONTROL).is_none());
			assert_eq!(response_body_string(response).await, "sidecar not found");

			tokio::fs::create_dir_all(file.parent().unwrap())
				.await
				.unwrap();
			tokio::fs::write(&file, route).await.unwrap();

			for login in [None, Some("Basic c2FtOndyb25n"), Some("Bearer x")] {
				let response = app.clone().oneshot(get_request(&uri, login)).await.unwrap();
				assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
				assert_eq!(response_body_string(response).await, "Unauthorized");
			}

			let response = app
				.clone()
				.oneshot(get_request(&uri, Some(LOGIN)))
				.await
				.unwrap();
			assert_eq!(response.status(), StatusCode::OK, "{uri}");
			assert_eq!(
				response.headers()[header::CACHE_CONTROL],
				"private, no-cache"
			);
			assert_eq!(response_body_string(response).await, route);

			// The content belongs to the first library only.
			let response = app
				.clone()
				.oneshot(get_request(&format!("/sidecar/lib-2/{route}"), Some(LOGIN)))
				.await
				.unwrap();
			assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
		}
	}

	#[tokio::test]
	async fn incomplete_and_escaping_sidecar_addresses_are_refused_without_a_path() {
		let tmp = tempfile::tempdir().unwrap();
		write_library(tmp.path(), "One.winglibrary", "lib-1").await;
		let app = locked_app(tmp.path());
		let id = "550e8400-e29b-41d4-a716-446655440000";

		let mut cases = vec![
			(
				format!("/sidecar//{id}/thumb/a.webp"),
				StatusCode::NOT_FOUND,
			),
			(
				"/sidecar/lib-1//thumb/a.webp".into(),
				StatusCode::BAD_REQUEST,
			),
			(
				format!("/sidecar/lib-1/{id}//a.webp"),
				StatusCode::BAD_REQUEST,
			),
			(format!("/sidecar/lib-1/{id}/thumb/"), StatusCode::NOT_FOUND),
			(format!("/sidecar/lib-1/{id}"), StatusCode::NOT_FOUND),
		];
		for variant in sidecar_fixture()["rejected_variants"].as_array().unwrap() {
			// Escape every byte, as a client that hides separators would.
			let escaped: String = variant
				.as_str()
				.unwrap()
				.bytes()
				.map(|byte| format!("%{byte:02X}"))
				.collect();
			cases.push((
				format!("/sidecar/lib-1/{id}/thumb/{escaped}.webp"),
				StatusCode::BAD_REQUEST,
			));
		}
		for (uri, status) in cases {
			let response = app
				.clone()
				.oneshot(get_request(&uri, Some(LOGIN)))
				.await
				.unwrap();
			assert_eq!(response.status(), status, "{uri}");
			let body = response_body_string(response).await;
			assert!(!body.contains(tmp.path().to_str().unwrap()), "{body}");
			assert!(!body.contains("<html"), "{uri}: {body}");
		}
	}

	/// A client that closes the page mid-download must not leave the file open.
	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn dropping_a_sidecar_download_closes_the_file() {
		let tmp = tempfile::tempdir().unwrap();
		write_library(tmp.path(), "One.winglibrary", "lib-1").await;
		let fixture = sidecar_fixture();
		let entry = &fixture["accepted"][0];
		let file = tmp
			.path()
			.join("libraries/One.winglibrary")
			.join(entry["file"].as_str().unwrap());
		tokio::fs::create_dir_all(file.parent().unwrap())
			.await
			.unwrap();
		tokio::fs::write(&file, vec![7u8; 4 * 1024 * 1024])
			.await
			.unwrap();
		let file = file.canonicalize().unwrap();
		let is_open = || {
			std::fs::read_dir("/proc/self/fd")
				.unwrap()
				.flatten()
				.any(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target == file))
		};

		let uri = format!("/sidecar/lib-1/{}", entry["route"].as_str().unwrap());
		let response = locked_app(tmp.path())
			.oneshot(get_request(&uri, Some(LOGIN)))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK);
		let mut body = response.into_body().into_data_stream();
		assert!(!body.next().await.unwrap().unwrap().is_empty());
		assert!(is_open());

		drop(body);
		// A read already handed to the blocking pool finishes first.
		tokio::time::timeout(Duration::from_secs(10), async {
			while is_open() {
				tokio::time::sleep(Duration::from_millis(5)).await;
			}
		})
		.await
		.expect("the cancelled download still holds the file");
	}
}
