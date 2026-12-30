//! HTTP server for serving files and sidecars
//!
//! Tauri's custom URI protocols can't be async, so we use an Axum HTTP server
//! similar to the V1 implementation. The server is bound to localhost on a random
//! port and requires an auth token injected into the webview for security.

use axum::{
	body::Body,
	extract::{Path, Query, State},
	http::{header, HeaderMap, HeaderValue, Request, Response, StatusCode},
	middleware::{self, Next},
	routing::get,
	Router,
};
use serde::Deserialize;
use std::{future::Future, net::Ipv4Addr, path::PathBuf, pin::Pin, sync::Arc};
use tokio::{
	fs::File,
	io::{self, AsyncReadExt, AsyncSeekExt},
	net::TcpListener,
};
use tracing::{error, info};

#[cfg(test)]
#[path = "server/tests/mod.rs"]
mod contract_tests;

/// Tells where the daemon listens now; the address can change while the app runs.
pub type DaemonLookup = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = String> + Send>> + Send + Sync>;

#[derive(Clone)]
pub struct ServerState {
	/// Path to the WingDrive data directory
	data_dir: PathBuf,
	/// Asked whether protected libraries are unlocked
	daemon: DaemonLookup,
	/// Random per-session token required by the file endpoint
	token: Arc<String>,
	/// Bounds concurrent thumbnail decodes so a full grid cannot starve the CPU
	thumb_permits: Arc<tokio::sync::Semaphore>,
}

/// Find library folder by UUID (reads library.json files to match ID)
async fn find_library_folder(
	data_dir: &std::path::Path,
	library_id: &str,
) -> Result<PathBuf, StatusCode> {
	let libraries_dir = data_dir.join("libraries");

	// Read all library folders
	let mut entries = tokio::fs::read_dir(&libraries_dir)
		.await
		.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

	while let Some(entry) = entries
		.next_entry()
		.await
		.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
	{
		let path = entry.path();
		// "sdlibrary" is the extension libraries had before the fork
		if matches!(
			path.extension().and_then(|s| s.to_str()),
			Some("winglibrary" | "sdlibrary")
		) {
			// Try to read library.json
			let library_json_path = path.join("library.json");
			if let Ok(contents) = tokio::fs::read_to_string(&library_json_path).await {
				if let Ok(json) = serde_json::from_str::<serde_json::Value>(&contents) {
					if let Some(id) = json.get("id").and_then(|v| v.as_str()) {
						if id == library_id {
							return Ok(path);
						}
					}
				}
			}
		}
	}

	Err(StatusCode::NOT_FOUND)
}

/// Whether the databases of a library need a password.
///
/// SQLCipher replaces the header that every readable SQLite file starts with.
/// A database that cannot be read counts as protected.
async fn is_encrypted(library_folder: &std::path::Path) -> bool {
	let mut header = [0; 16];
	match File::open(library_folder.join("library.db")).await {
		Ok(mut file) => {
			file.read_exact(&mut header).await.is_ok() && &header != b"SQLite format 3\0"
		}
		Err(e) => e.kind() != io::ErrorKind::NotFound,
	}
}

/// Asks the daemon what protects one library, or every library.
async fn library_protection(
	socket_addr: &str,
	library_id: Option<&str>,
) -> io::Result<Vec<serde_json::Value>> {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

	let request = serde_json::json!({
		"Query": {
			"method": "query:libraries.protection",
			"library_id": null,
			"payload": { "library_id": library_id },
		}
	});
	let answer = async {
		let mut stream = tokio::net::TcpStream::connect(socket_addr).await?;
		stream.write_all(format!("{request}\n").as_bytes()).await?;
		let mut line = String::new();
		BufReader::new(stream).read_line(&mut line).await?;
		let mut answer: serde_json::Value = serde_json::from_str(&line)?;
		match answer["JsonOk"].take() {
			serde_json::Value::Array(libraries) => Ok(libraries),
			_ => Err(io::Error::other("The daemon did not answer")),
		}
	};
	tokio::time::timeout(std::time::Duration::from_secs(5), answer).await?
}

/// Whether readable copies must stay out of every cache now.
///
/// The thumbnail route gets a path and not a library, so one unlocked protected
/// library decides for all paths. Without a daemon no library is unlocked.
async fn keep_out_of_caches(state: &ServerState) -> bool {
	match library_protection(&(state.daemon)().await, None).await {
		Ok(libraries) => libraries
			.iter()
			.any(|library| library["encrypted_at_rest"] == true && library["unlocked"] == true),
		Err(e) => e.kind() != io::ErrorKind::ConnectionRefused,
	}
}

#[derive(Deserialize)]
pub struct SidecarQuery {
	token: String,
	/// Changes each time the file is made again. Clients take it from the sidecar's record.
	v: Option<String>,
}

/// Names the bytes of a sidecar. A sidecar is replaced in one step by a new file, so its time and
/// size change with them.
fn entity_tag(file: &std::fs::Metadata) -> Option<HeaderValue> {
	let written = file.modified().ok()?;
	let since = written.duration_since(std::time::UNIX_EPOCH).ok()?;
	HeaderValue::from_str(&format!("\"{:x}-{:x}\"", since.as_nanos(), file.len())).ok()
}

/// Path of a sidecar inside its library folder, or `None` for an invalid address.
///
/// The desktop shell does not link the core, so this repeats the layout of
/// `SidecarPathBuilder`; `sidecar-addresses.json` keeps the two in agreement. The
/// parts become path components, so anything that could leave the content folder
/// is refused before joining.
pub(crate) fn sidecar_relative_path(
	content_uuid: &str,
	kind: &str,
	variant_and_ext: &str,
) -> Option<PathBuf> {
	// Hyphenated and lowercase, as the folders are named.
	let content_uuid = uuid::Uuid::parse_str(content_uuid)
		.ok()?
		.hyphenated()
		.to_string();
	let kind_dir = match kind {
		"thumb" => "thumbs",
		"thumbstrip" => "thumbstrips",
		"proxy" => "proxies",
		"embeddings" => "embeddings",
		"ocr" => "ocr",
		"transcript" => "transcript",
		"gaussian_splat" => "gaussian_splats",
		_ => return None,
	};
	let (variant, format) = variant_and_ext.rsplit_once('.')?;
	if variant.is_empty()
		|| format.is_empty()
		|| variant_and_ext.contains("..")
		|| variant_and_ext.contains(['/', '\\', ':'])
		|| variant_and_ext.contains(char::is_control)
	{
		return None;
	}
	// Records and addresses name the format; the file carries its extension.
	let extension = match format {
		"text" => "txt",
		"message_pack" | "messagepack" => "msgpack",
		other => other,
	};
	Some(
		PathBuf::from("sidecars")
			.join("content")
			.join(&content_uuid[0..2])
			.join(&content_uuid[2..4])
			.join(&content_uuid)
			.join(kind_dir)
			.join(format!("{variant}.{extension}")),
	)
}

/// Serve a sidecar file (e.g., thumbnail)
async fn serve_sidecar(
	State(state): State<ServerState>,
	Path((library_id, content_uuid, kind, variant_and_ext)): Path<(String, String, String, String)>,
	Query(query): Query<SidecarQuery>,
	headers: HeaderMap,
) -> Result<Response<Body>, StatusCode> {
	if query.token != *state.token {
		return Err(StatusCode::FORBIDDEN);
	}
	let relative_path = sidecar_relative_path(&content_uuid, &kind, &variant_and_ext)
		.ok_or(StatusCode::BAD_REQUEST)?;

	// Find the actual library folder (might be named differently than the ID)
	let library_folder = find_library_folder(&state.data_dir, &library_id).await?;

	// The previews of a protected library are readable files. Its password only
	// protects them when they are refused while it is locked.
	let protected = is_encrypted(&library_folder).await;
	if protected {
		let unlocked = library_protection(&(state.daemon)().await, Some(&library_id))
			.await
			.is_ok_and(|libraries| libraries.iter().any(|library| library["unlocked"] == true));
		if !unlocked {
			return Err(StatusCode::LOCKED);
		}
	}

	let sidecar_path = library_folder.join(relative_path);

	// Security: prevent directory traversal
	let sidecars_root = state.data_dir.join("libraries");
	if !sidecar_path.starts_with(&sidecars_root) {
		error!(
			"Directory traversal attempt: {:?} not under {:?}",
			sidecar_path, sidecars_root
		);
		return Err(StatusCode::FORBIDDEN);
	}

	// Open the file
	let file = File::open(&sidecar_path).await.map_err(|e| {
		if e.kind() == io::ErrorKind::NotFound {
			error!("Sidecar file not found: {:?}", sidecar_path);
			StatusCode::NOT_FOUND
		} else {
			error!("Error opening sidecar {:?}: {}", sidecar_path, e);
			StatusCode::INTERNAL_SERVER_ERROR
		}
	})?;

	let metadata = file.metadata().await.map_err(|e| {
		error!("Error reading metadata for {:?}: {}", sidecar_path, e);
		StatusCode::INTERNAL_SERVER_ERROR
	})?;

	// Determine content type from extension
	let content_type = variant_and_ext
		.rsplit('.')
		.next()
		.and_then(|ext| match ext {
			"webp" => Some("image/webp"),
			"jpg" | "jpeg" => Some("image/jpeg"),
			"png" => Some("image/png"),
			_ => None,
		})
		.unwrap_or("application/octet-stream");

	// The path stays the same when a sidecar is made again. Only an address with a version
	// changes with the file, so only that one may be kept without asking.
	let mut response = Response::builder().header(
		header::CACHE_CONTROL,
		HeaderValue::from_static(if protected {
			"no-store"
		} else if query.v.is_some() {
			"public, max-age=31536000, immutable"
		} else {
			"no-cache"
		}),
	);
	let mut is_known = false;
	if let Some(etag) = entity_tag(&metadata).filter(|_| !protected) {
		is_known = headers.get(header::IF_NONE_MATCH) == Some(&etag);
		response = response.header(header::ETAG, etag);
	}
	let body = if is_known {
		response = response.status(StatusCode::NOT_MODIFIED);
		Body::empty()
	} else {
		response = response
			.status(StatusCode::OK)
			.header(header::CONTENT_TYPE, HeaderValue::from_static(content_type))
			.header(header::CONTENT_LENGTH, metadata.len());
		Body::from_stream(tokio_util::io::ReaderStream::new(file))
	};

	response
		.header(
			header::ACCESS_CONTROL_ALLOW_ORIGIN,
			HeaderValue::from_static("*"),
		)
		.body(body)
		.map_err(|e| {
			error!("Error building response: {}", e);
			StatusCode::INTERNAL_SERVER_ERROR
		})
}

#[derive(Deserialize)]
pub struct FileQuery {
	path: String,
	token: String,
}

/// Streams an arbitrary local file with HTTP range support.
///
/// Media elements on Linux are decoded by GStreamer, which fetches the URI
/// itself instead of going through the webview's custom scheme handler, so
/// `asset:`/`http://asset.localhost` URLs never load audio or video there.
/// Serving media over the loopback HTTP server sidesteps that and gives
/// seeking for free, since range requests are handled here.
///
/// The endpoint would otherwise let any local process read the user's files,
/// so it requires the per-session token that only the webview receives.
async fn serve_file(
	State(state): State<ServerState>,
	Query(query): Query<FileQuery>,
	headers: HeaderMap,
) -> Result<Response<Body>, StatusCode> {
	if query.token != *state.token {
		return Err(StatusCode::FORBIDDEN);
	}

	let path = PathBuf::from(&query.path);
	if !path.is_absolute() {
		return Err(StatusCode::BAD_REQUEST);
	}

	let mut file = File::open(&path).await.map_err(|e| {
		if e.kind() == io::ErrorKind::NotFound {
			StatusCode::NOT_FOUND
		} else if path.is_dir() {
			// Windows refuses to open a folder as a file; Unix opens it and
			// the check below answers the same.
			StatusCode::BAD_REQUEST
		} else {
			error!("Error opening {:?}: {}", path, e);
			StatusCode::FORBIDDEN
		}
	})?;

	let metadata = file
		.metadata()
		.await
		.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

	if metadata.is_dir() {
		return Err(StatusCode::BAD_REQUEST);
	}

	let total = metadata.len();
	let content_type = content_type_for(&path);
	let range = headers
		.get(header::RANGE)
		.and_then(|v| v.to_str().ok())
		.and_then(|v| parse_range(v, total));

	let (status, start, end) = match range {
		Some((start, end)) => (StatusCode::PARTIAL_CONTENT, start, end),
		None => (StatusCode::OK, 0, total.saturating_sub(1)),
	};

	if status == StatusCode::PARTIAL_CONTENT && (total == 0 || start >= total) {
		return Response::builder()
			.status(StatusCode::RANGE_NOT_SATISFIABLE)
			.header(header::CONTENT_RANGE, format!("bytes */{}", total))
			.body(Body::empty())
			.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
	}

	file.seek(io::SeekFrom::Start(start))
		.await
		.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

	let length = if total == 0 { 0 } else { end - start + 1 };
	let body = Body::from_stream(tokio_util::io::ReaderStream::new(file.take(length)));

	let mut builder = Response::builder()
		.status(status)
		.header(header::CONTENT_TYPE, content_type)
		.header(header::CONTENT_LENGTH, length)
		.header(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"))
		.header(
			header::ACCESS_CONTROL_ALLOW_ORIGIN,
			HeaderValue::from_static("*"),
		);

	if status == StatusCode::PARTIAL_CONTENT {
		builder = builder.header(
			header::CONTENT_RANGE,
			format!("bytes {}-{}/{}", start, end, total),
		);
	}

	builder.body(body).map_err(|e| {
		error!("Error building file response: {}", e);
		StatusCode::INTERNAL_SERVER_ERROR
	})
}

#[derive(Deserialize)]
pub struct ThumbQuery {
	path: String,
	size: u32,
	token: String,
}

/// Bucket a requested edge so grid zoom levels share cached thumbnails.
fn thumb_bucket(size: u32) -> u32 {
	match size {
		0..=128 => 128,
		129..=256 => 256,
		_ => 512,
	}
}

#[derive(Clone, Copy)]
enum ThumbKind {
	/// Decoded in-process by the `image` crate
	Image,
	/// First representative frame, rendered by the host's `ffmpeg`
	Video,
	/// First page, rendered by the host's `pdftoppm` (poppler)
	Pdf,
}

fn thumb_kind(path: &std::path::Path) -> Option<ThumbKind> {
	let ext = path.extension()?.to_str()?.to_ascii_lowercase();
	match ext.as_str() {
		"jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "tga" => {
			Some(ThumbKind::Image)
		}
		"mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "ts"
		| "3gp" | "ogv" => Some(ThumbKind::Video),
		"pdf" => Some(ThumbKind::Pdf),
		_ => None,
	}
}

/// Shrink a decoded image into WebP bytes.
fn encode_thumb(img: image::DynamicImage, edge: u32) -> Vec<u8> {
	let rgba = img.thumbnail(edge, edge).to_rgba8();
	webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height())
		.encode(75.0)
		.to_vec()
}

/// Decode and orient a local image.
fn decode_image(path: &std::path::Path) -> Result<image::DynamicImage, String> {
	use image::{DynamicImage, ImageDecoder, ImageReader};

	let mut decoder = ImageReader::open(path)
		.map_err(|e| e.to_string())?
		.with_guessed_format()
		.map_err(|e| e.to_string())?
		.into_decoder()
		.map_err(|e| e.to_string())?;
	let orientation = decoder.orientation().map_err(|e| e.to_string())?;
	let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
	img.apply_orientation(orientation);
	Ok(img)
}

/// A slow or hung decoder must not hold a permit forever.
const TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Run a host tool that writes one PNG to stdout.
async fn tool_png(program: &str, args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
	tool_png_within(program, args, TOOL_TIMEOUT).await
}

async fn tool_png_within(
	program: &str,
	args: &[&std::ffi::OsStr],
	timeout: std::time::Duration,
) -> Result<Vec<u8>, String> {
	let child = tokio::process::Command::new(program)
		.args(args)
		.stdin(std::process::Stdio::null())
		.stdout(std::process::Stdio::piped())
		.stderr(std::process::Stdio::null())
		.kill_on_drop(true)
		.spawn()
		.map_err(|e| format!("{program}: {e}"))?;
	let output = tokio::time::timeout(timeout, child.wait_with_output())
		.await
		.map_err(|_| format!("{program} timed out"))?
		.map_err(|e| e.to_string())?;
	if !output.status.success() || output.stdout.is_empty() {
		return Err(format!("{program} produced no image"));
	}
	Ok(output.stdout)
}

/// Render a thumbnail of any supported kind into WebP bytes.
async fn render_thumb(path: PathBuf, kind: ThumbKind, edge: u32) -> Result<Vec<u8>, String> {
	let png = match kind {
		ThumbKind::Image => None,
		ThumbKind::Video => {
			// `thumbnail` picks a representative frame among the first 50,
			// which skips black openers without seeking past short clips.
			let filter =
				format!("thumbnail=50,scale={edge}:{edge}:force_original_aspect_ratio=decrease");
			Some(
				tool_png(
					"ffmpeg",
					&[
						"-v".as_ref(),
						"error".as_ref(),
						"-nostdin".as_ref(),
						"-i".as_ref(),
						path.as_os_str(),
						"-frames:v".as_ref(),
						"1".as_ref(),
						"-vf".as_ref(),
						filter.as_ref(),
						"-f".as_ref(),
						"image2pipe".as_ref(),
						"-c:v".as_ref(),
						"png".as_ref(),
						"-".as_ref(),
					],
				)
				.await?,
			)
		}
		ThumbKind::Pdf => {
			let edge = edge.to_string();
			Some(
				tool_png(
					"pdftoppm",
					&[
						"-png".as_ref(),
						"-f".as_ref(),
						"1".as_ref(),
						"-l".as_ref(),
						"1".as_ref(),
						"-singlefile".as_ref(),
						"-scale-to".as_ref(),
						edge.as_ref(),
						path.as_os_str(),
					],
				)
				.await?,
			)
		}
	};
	tokio::task::spawn_blocking(move || {
		let img = match png {
			Some(bytes) => image::load_from_memory(&bytes).map_err(|e| e.to_string())?,
			None => decode_image(&path)?,
		};
		Ok(encode_thumb(img, edge))
	})
	.await
	.map_err(|e| e.to_string())?
}

/// Serves a small WebP preview of a local image, video or PDF that has no
/// indexed sidecar.
///
/// Browsing a folder that is not a location never produces content sidecars,
/// so without this the grid shows only a generic icon. Videos and PDFs use the
/// host's `ffmpeg` and `pdftoppm`; without them the request fails and the
/// client keeps its icon. Results are cached by
/// path, modification time, length and size bucket, so an edited file gets a
/// fresh thumbnail and an unchanged one is decoded once.
async fn serve_thumb(
	State(state): State<ServerState>,
	Query(query): Query<ThumbQuery>,
) -> Result<Response<Body>, StatusCode> {
	if query.token != *state.token {
		return Err(StatusCode::FORBIDDEN);
	}

	let path = PathBuf::from(&query.path);
	if !path.is_absolute() {
		return Err(StatusCode::BAD_REQUEST);
	}
	let Some(kind) = thumb_kind(&path) else {
		return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
	};

	let metadata = tokio::fs::metadata(&path).await.map_err(|e| {
		if e.kind() == io::ErrorKind::NotFound {
			StatusCode::NOT_FOUND
		} else {
			StatusCode::FORBIDDEN
		}
	})?;
	if !metadata.is_file() {
		return Err(StatusCode::BAD_REQUEST);
	}

	let edge = thumb_bucket(query.size);
	let modified = metadata
		.modified()
		.ok()
		.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
		.map_or(0, |d| d.as_nanos());
	let mut hasher = blake3::Hasher::new();
	hasher.update(query.path.as_bytes());
	hasher.update(&modified.to_le_bytes());
	hasher.update(&metadata.len().to_le_bytes());
	hasher.update(&edge.to_le_bytes());
	let cache_dir = state.data_dir.join("cache").join("thumbs");
	let cache_path = cache_dir.join(format!("{}.webp", hasher.finalize().to_hex()));

	let private = keep_out_of_caches(&state).await;
	let bytes = match tokio::fs::read(&cache_path).await {
		Ok(bytes) => bytes,
		Err(_) => {
			let _permit = state
				.thumb_permits
				.acquire()
				.await
				.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
			let bytes = render_thumb(path.clone(), kind, edge).await.map_err(|e| {
				error!("Thumbnail failed for {:?}: {}", path, e);
				StatusCode::UNPROCESSABLE_ENTITY
			})?;

			// A failed cache write only costs a re-decode next time.
			let tmp = cache_path.with_extension("tmp");
			if !private
				&& tokio::fs::create_dir_all(&cache_dir).await.is_ok()
				&& tokio::fs::write(&tmp, &bytes).await.is_ok()
			{
				let _ = tokio::fs::rename(&tmp, &cache_path).await;
			}
			bytes
		}
	};

	Response::builder()
		.status(StatusCode::OK)
		.header(header::CONTENT_TYPE, HeaderValue::from_static("image/webp"))
		.header(header::CONTENT_LENGTH, bytes.len())
		.header(
			header::CACHE_CONTROL,
			HeaderValue::from_static(if private {
				"no-store"
			} else {
				"private, max-age=3600"
			}),
		)
		.body(Body::from(bytes))
		.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// Parses a single-range `bytes=` header. Multi-range requests are ignored so
/// the caller falls back to a full response, which players handle fine.
fn parse_range(value: &str, total: u64) -> Option<(u64, u64)> {
	let spec = value.strip_prefix("bytes=")?;
	if spec.contains(',') {
		return None;
	}

	let (start, end) = spec.split_once('-')?;
	let last = total.saturating_sub(1);

	match (start.trim(), end.trim()) {
		("", "") => None,
		// Suffix range: last N bytes.
		("", n) => {
			let n: u64 = n.parse().ok()?;
			Some((total.saturating_sub(n), last))
		}
		(s, "") => Some((s.parse().ok()?, last)),
		(s, e) => {
			let start: u64 = s.parse().ok()?;
			let end: u64 = e.parse().ok()?;
			if start > end {
				return None;
			}
			Some((start, end.min(last)))
		}
	}
}

fn content_type_for(path: &std::path::Path) -> HeaderValue {
	let ext = path
		.extension()
		.and_then(|e| e.to_str())
		.unwrap_or_default()
		.to_ascii_lowercase();

	let mime = match ext.as_str() {
		"mp4" | "m4v" => "video/mp4",
		"mov" => "video/quicktime",
		"webm" => "video/webm",
		"mkv" => "video/x-matroska",
		"avi" => "video/x-msvideo",
		"ogv" => "video/ogg",
		"mp3" => "audio/mpeg",
		"m4a" => "audio/mp4",
		"aac" => "audio/aac",
		"flac" => "audio/flac",
		"wav" => "audio/wav",
		"ogg" | "oga" => "audio/ogg",
		"opus" => "audio/opus",
		_ => "application/octet-stream",
	};

	HeaderValue::from_static(mime)
}

/// CORS middleware to add headers to all responses (including errors)
async fn add_cors_headers(request: Request<Body>, next: Next) -> Response<Body> {
	let mut response = next.run(request).await;
	response.headers_mut().insert(
		header::ACCESS_CONTROL_ALLOW_ORIGIN,
		HeaderValue::from_static("*"),
	);
	response
}

/// Create the HTTP router
fn create_router(data_dir: PathBuf, daemon: DaemonLookup, token: Arc<String>) -> Router {
	let parallelism = std::thread::available_parallelism().map_or(2, |n| n.get());
	let state = ServerState {
		data_dir,
		daemon,
		token,
		// Leave cores for the UI and daemon while a grid fills.
		thumb_permits: Arc::new(tokio::sync::Semaphore::new((parallelism / 2).max(1))),
	};

	Router::new()
		.route(
			"/sidecar/{library_id}/{content_uuid}/{kind}/{*variant}",
			get(serve_sidecar),
		)
		.route("/file", get(serve_file))
		.route("/thumb", get(serve_thumb))
		.layer(middleware::from_fn(add_cors_headers))
		.with_state(state)
}

/// Start the HTTP server on a random port
///
/// Returns the server address and a channel to trigger shutdown
pub async fn start_server(
	data_dir: PathBuf,
	daemon: DaemonLookup,
) -> Result<(String, String, tokio::sync::mpsc::Sender<()>), String> {
	// Bind to localhost on random port
	let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
		.await
		.map_err(|e| e.to_string())?;
	let addr = listener.local_addr().map_err(|e| e.to_string())?;
	let listen_url = format!("http://{}", addr);
	let token = uuid::Uuid::new_v4().to_string();

	info!("Starting sidecar HTTP server on {}", listen_url);

	let app = create_router(data_dir, daemon, Arc::new(token.clone()));
	let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);

	// Spawn server task
	tokio::spawn(async move {
		axum::serve(listener, app)
			.with_graceful_shutdown(async move {
				shutdown_rx.recv().await;
				info!("Shutting down sidecar HTTP server");
			})
			.await
			.expect("HTTP server error");
	});

	Ok((listen_url, token, shutdown_tx))
}

/// An address nobody listens on: without a daemon no library is unlocked.
#[cfg(test)]
fn no_daemon() -> DaemonLookup {
	daemon_at("127.0.0.1:1".to_string())
}

#[cfg(test)]
fn daemon_at(address: String) -> DaemonLookup {
	Arc::new(move || {
		let address = address.clone();
		Box::pin(async move { address })
	})
}

#[cfg(test)]
mod tests {
	mod preview;

	use super::*;
	use tokio::io::AsyncWriteExt;

	#[tokio::test]
	async fn server_starts_and_rejects_unauthenticated_files() {
		let directory = tempfile::tempdir().unwrap();
		let (url, _, shutdown) = start_server(directory.path().to_path_buf(), no_daemon())
			.await
			.unwrap();
		let mut connection = tokio::net::TcpStream::connect(url.trim_start_matches("http://"))
			.await
			.unwrap();
		connection
			.write_all(b"GET /file?path=/test&token=wrong HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
			.await
			.unwrap();
		let mut response = String::new();
		connection.read_to_string(&mut response).await.unwrap();
		// No `{response}` in the message: CodeQL treats panics as log sinks for network data.
		assert!(response.starts_with("HTTP/1.1 403"));
		shutdown.send(()).await.unwrap();
	}

	async fn get(url: &str, target: &str) -> Vec<u8> {
		get_with_headers(url, target, "").await
	}

	async fn get_with_headers(url: &str, target: &str, headers: &str) -> Vec<u8> {
		let mut connection = tokio::net::TcpStream::connect(url.trim_start_matches("http://"))
			.await
			.unwrap();
		connection
			.write_all(
				format!("GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}\r\n")
					.as_bytes(),
			)
			.await
			.unwrap();
		let mut response = Vec::new();
		connection.read_to_end(&mut response).await.unwrap();
		response
	}

	#[tokio::test]
	async fn thumb_shrinks_local_image_and_caches_it() {
		let directory = tempfile::tempdir().unwrap();
		let source = directory.path().join("photo.png");
		image::RgbImage::from_pixel(1200, 600, image::Rgb([200, 30, 30]))
			.save(&source)
			.unwrap();
		let (url, token, shutdown) = start_server(directory.path().to_path_buf(), no_daemon())
			.await
			.unwrap();
		let target = format!("/thumb?path={}&size=200&token=", source.display());

		let denied = get(&url, &format!("{target}wrong")).await;
		assert!(denied.starts_with(b"HTTP/1.1 403"));

		let response = get(&url, &format!("{target}{token}")).await;
		assert!(response.starts_with(b"HTTP/1.1 200"));
		let body_start = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
		let thumb = image::load_from_memory(&response[body_start..]).unwrap();
		assert_eq!((thumb.width(), thumb.height()), (256, 128));

		let cached = std::fs::read_dir(directory.path().join("cache/thumbs"))
			.unwrap()
			.count();
		assert_eq!(cached, 1);
		shutdown.send(()).await.unwrap();
	}

	fn has_tool(program: &str) -> bool {
		std::process::Command::new(program)
			.arg("-v")
			.stdout(std::process::Stdio::null())
			.stderr(std::process::Stdio::null())
			.status()
			.is_ok()
	}

	#[tokio::test]
	async fn renders_video_frame_and_pdf_page_with_host_tools() {
		let directory = tempfile::tempdir().unwrap();
		if has_tool("ffmpeg") {
			let video = directory.path().join("clip.mp4");
			let made = std::process::Command::new("ffmpeg")
				.args([
					"-v",
					"error",
					"-f",
					"lavfi",
					"-i",
					"testsrc=duration=1:size=640x360:rate=10",
				])
				.arg(&video)
				.status()
				.unwrap();
			assert!(made.success());
			let webp = render_thumb(video, ThumbKind::Video, 128).await.unwrap();
			let thumb = image::load_from_memory(&webp).unwrap();
			assert_eq!((thumb.width(), thumb.height()), (128, 72));
		}
		if has_tool("pdftoppm") {
			// A one-page, 200x100 pt PDF with no content.
			let pdf = directory.path().join("doc.pdf");
			std::fs::write(&pdf, MINIMAL_PDF).unwrap();
			let webp = render_thumb(pdf, ThumbKind::Pdf, 128).await.unwrap();
			let thumb = image::load_from_memory(&webp).unwrap();
			assert_eq!(thumb.width(), 128);
		}
		let missing = render_thumb(directory.path().join("x.pdf"), ThumbKind::Pdf, 128).await;
		assert!(missing.is_err());
	}

	const MINIMAL_PDF: &[u8] = b"%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
trailer<</Root 1 0 R>>
%%EOF
";
}
