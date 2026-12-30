use super::*;
use axum::body::to_bytes;

#[tokio::test]
async fn malformed_and_overflowing_ranges_return_the_complete_file() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("file.bin");
	tokio::fs::write(&path, b"0123456789").await.unwrap();
	for range in [
		"items=1-2",
		"bytes=0-1,3-4",
		"bytes=-",
		"bytes=abc-5",
		"bytes=0-abc",
		"bytes=18446744073709551616-",
		"bytes=-18446744073709551616",
	] {
		let response = file_response(&path, "test-token", Some(range))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::OK, "{range}");
		assert_eq!(response.headers()[header::CONTENT_LENGTH], "10", "{range}");
		assert!(
			!response.headers().contains_key(header::CONTENT_RANGE),
			"{range}"
		);
		assert_eq!(
			&to_bytes(response.into_body(), 100).await.unwrap()[..],
			b"0123456789",
			"{range}"
		);
	}
}

#[tokio::test]
async fn suffix_and_extreme_ranges_return_only_existing_bytes() {
	let root = tempfile::tempdir().unwrap();
	let path = root.path().join("file.bin");
	tokio::fs::write(&path, b"abc").await.unwrap();
	for (range, expected, content_range) in [
		("bytes=-18446744073709551615", &b"abc"[..], "bytes 0-2/3"),
		("bytes=2-18446744073709551615", &b"c"[..], "bytes 2-2/3"),
	] {
		let response = file_response(&path, "test-token", Some(range))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
		assert_eq!(response.headers()[header::CONTENT_RANGE], content_range);
		assert_eq!(
			&to_bytes(response.into_body(), 100).await.unwrap()[..],
			expected
		);
	}
	for range in ["bytes=-0", "bytes=18446744073709551615-"] {
		let response = file_response(&path, "test-token", Some(range))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
		assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */3");
		assert!(to_bytes(response.into_body(), 100)
			.await
			.unwrap()
			.is_empty());
	}
}

#[tokio::test]
async fn file_stream_rejects_missing_files_directories_and_relative_paths() {
	let root = tempfile::tempdir().unwrap();
	for (path, expected) in [
		(root.path().join("missing"), StatusCode::NOT_FOUND),
		(root.path().to_path_buf(), StatusCode::BAD_REQUEST),
		(PathBuf::from("relative/file"), StatusCode::BAD_REQUEST),
	] {
		assert_eq!(
			file_response(&path, "test-token", None).await.unwrap_err(),
			expected
		);
		assert_eq!(
			file_response(&path, "bad-token", None).await.unwrap_err(),
			StatusCode::FORBIDDEN
		);
	}
}

fn state(data_dir: PathBuf) -> ServerState {
	ServerState {
		data_dir,
		daemon: no_daemon(),
		token: Arc::new("test-token".into()),
		thumb_permits: Arc::new(tokio::sync::Semaphore::new(1)),
	}
}

async fn file_response(
	path: &std::path::Path,
	token: &str,
	range: Option<&str>,
) -> Result<Response<Body>, StatusCode> {
	let mut headers = HeaderMap::new();
	if let Some(range) = range {
		headers.insert(header::RANGE, HeaderValue::from_str(range).unwrap());
	}
	serve_file(
		State(state(path.parent().unwrap().to_path_buf())),
		Query(FileQuery {
			path: path.to_string_lossy().into_owned(),
			token: token.into(),
		}),
		headers,
	)
	.await
}

async fn request(address: &str, target: &str, range: Option<&str>) -> Vec<u8> {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	let mut stream = tokio::net::TcpStream::connect(address.trim_start_matches("http://"))
		.await
		.unwrap();
	let range = range
		.map(|value| format!("Range: {value}\r\n"))
		.unwrap_or_default();
	stream
		.write_all(
			format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n{range}Connection: close\r\n\r\n")
				.as_bytes(),
		)
		.await
		.unwrap();
	let mut response = Vec::new();
	stream.read_to_end(&mut response).await.unwrap();
	response
}

#[tokio::test]
async fn loopback_router_streams_a_range_only_with_the_session_token() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("movie.mp4");
	tokio::fs::write(&path, b"0123456789").await.unwrap();
	let (address, token, shutdown) = start_server(dir.path().to_path_buf(), no_daemon())
		.await
		.unwrap();
	let target = format!("/file?path={}&token=", path.display());
	let denied = request(&address, &format!("{target}invalid"), None).await;
	assert!(denied.starts_with(b"HTTP/1.1 403"));
	let response = request(&address, &format!("{target}{token}"), Some("bytes=2-5")).await;
	assert!(response.starts_with(b"HTTP/1.1 206"));
	assert!(response.ends_with(b"\r\n\r\n2345"));
	shutdown.send(()).await.unwrap();
}

#[tokio::test]
async fn file_stream_enforces_token_and_returns_exact_requested_bytes() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("sample.MP4");
	tokio::fs::write(&path, b"0123456789").await.unwrap();
	assert_eq!(
		file_response(&path, "bad-token", None).await.unwrap_err(),
		StatusCode::FORBIDDEN
	);

	for (range, expected, content_range) in [
		("bytes=2-5", &b"2345"[..], "bytes 2-5/10"),
		("bytes=7-", &b"789"[..], "bytes 7-9/10"),
		("bytes=-3", &b"789"[..], "bytes 7-9/10"),
		("bytes=8-99", &b"89"[..], "bytes 8-9/10"),
	] {
		let response = file_response(&path, "test-token", Some(range))
			.await
			.unwrap();
		assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
		assert_eq!(response.headers()[header::CONTENT_TYPE], "video/mp4");
		assert_eq!(response.headers()[header::CONTENT_RANGE], content_range);
		assert_eq!(
			response.headers()[header::CONTENT_LENGTH].to_str().unwrap(),
			expected.len().to_string()
		);
		assert_eq!(
			&to_bytes(response.into_body(), usize::MAX).await.unwrap()[..],
			expected
		);
	}
	let response = file_response(&path, "test-token", Some("bytes=10-20"))
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
	assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */10");
}

#[tokio::test]
async fn empty_files_and_invalid_ranges_do_not_advertise_nonexistent_bytes() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("empty.mp4");
	tokio::fs::write(&path, []).await.unwrap();
	let response = file_response(&path, "test-token", None).await.unwrap();
	assert_eq!(response.status(), StatusCode::OK);
	assert_eq!(response.headers()[header::CONTENT_LENGTH], "0");
	assert!(to_bytes(response.into_body(), usize::MAX)
		.await
		.unwrap()
		.is_empty());
}

#[tokio::test]
async fn empty_file_rejects_byte_ranges() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("empty.mp4");
	tokio::fs::write(&path, []).await.unwrap();
	let response = file_response(&path, "test-token", Some("bytes=0-"))
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
	assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */0");
}

#[tokio::test]
async fn inverted_range_falls_back_to_complete_response() {
	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("file.mp4");
	tokio::fs::write(&path, b"0123456789").await.unwrap();
	let response = file_response(&path, "test-token", Some("bytes=6-2"))
		.await
		.unwrap();
	assert_eq!(response.status(), StatusCode::OK);
	assert_eq!(
		&to_bytes(response.into_body(), usize::MAX).await.unwrap()[..],
		b"0123456789"
	);
}

#[tokio::test]
async fn sidecar_serving_checks_token_segments_and_library_identity() {
	let dir = tempfile::tempdir().unwrap();
	let library = dir.path().join("libraries/test.winglibrary");
	let uuid = "0cc0b48f-a475-53ec-a580-bc7d47b486a9";
	let thumbs = library
		.join("sidecars/content/0c/c0")
		.join(uuid)
		.join("thumbs");
	tokio::fs::create_dir_all(&thumbs).await.unwrap();
	tokio::fs::write(library.join("library.json"), r#"{"id":"library-id"}"#)
		.await
		.unwrap();
	tokio::fs::write(thumbs.join("grid.webp"), b"fixture")
		.await
		.unwrap();
	let call = |token: &str, id: &str, variant: &str| {
		serve_sidecar(
			State(state(dir.path().to_path_buf())),
			Path((id.into(), uuid.into(), "thumb".into(), variant.into())),
			Query(SidecarQuery {
				token: token.into(),
				v: None,
			}),
			HeaderMap::new(),
		)
	};
	assert_eq!(
		call("bad-token", "library-id", "grid.webp")
			.await
			.unwrap_err(),
		StatusCode::FORBIDDEN
	);
	assert_eq!(
		call("test-token", "library-id", "../../escape")
			.await
			.unwrap_err(),
		StatusCode::BAD_REQUEST
	);
	assert_eq!(
		call("test-token", "missing", "grid.webp")
			.await
			.unwrap_err(),
		StatusCode::NOT_FOUND
	);
	let response = call("test-token", "library-id", "grid.webp").await.unwrap();
	assert_eq!(response.status(), StatusCode::OK);
	assert_eq!(response.headers()[header::CONTENT_TYPE], "image/webp");
	assert_eq!(
		&to_bytes(response.into_body(), usize::MAX).await.unwrap()[..],
		b"fixture"
	);
}

fn sidecar_call(
	data_dir: &std::path::Path,
	library_id: &str,
	kind: &str,
	variant: &str,
) -> impl std::future::Future<Output = Result<Response<Body>, StatusCode>> {
	sidecar_request(data_dir, library_id, kind, variant, None, HeaderMap::new())
}

fn sidecar_request(
	data_dir: &std::path::Path,
	library_id: &str,
	kind: &str,
	variant: &str,
	version: Option<&str>,
	headers: HeaderMap,
) -> impl std::future::Future<Output = Result<Response<Body>, StatusCode>> {
	serve_sidecar(
		State(state(data_dir.to_path_buf())),
		Path((
			library_id.into(),
			SIDECAR_UUID.into(),
			kind.into(),
			variant.into(),
		)),
		Query(SidecarQuery {
			token: "test-token".into(),
			v: version.map(str::to_owned),
		}),
		headers,
	)
}

const SIDECAR_UUID: &str = "0cc0b48f-a475-53ec-a580-bc7d47b486a9";

#[tokio::test]
async fn sidecars_are_found_in_renamed_and_legacy_library_folders() {
	let dir = tempfile::tempdir().unwrap();
	let libraries = dir.path().join("libraries");
	// Folders that are not libraries, or whose metadata is unreadable or
	// belongs to another library, are skipped.
	for (folder, json) in [
		("notes.txt", Some(r#"{"id":"library-id"}"#)),
		("broken.winglibrary", Some("not json")),
		("anonymous.winglibrary", Some(r#"{"name":"x"}"#)),
		("other.winglibrary", Some(r#"{"id":"other"}"#)),
		("empty.winglibrary", None),
	] {
		let folder = libraries.join(folder);
		tokio::fs::create_dir_all(&folder).await.unwrap();
		if let Some(json) = json {
			tokio::fs::write(folder.join("library.json"), json)
				.await
				.unwrap();
		}
	}
	let legacy = libraries.join("Old Name.sdlibrary");
	let content = legacy.join("sidecars/content/0c/c0").join(SIDECAR_UUID);
	tokio::fs::create_dir_all(content.join("transcript"))
		.await
		.unwrap();
	tokio::fs::create_dir_all(content.join("thumbs"))
		.await
		.unwrap();
	tokio::fs::write(legacy.join("library.json"), r#"{"id":"library-id"}"#)
		.await
		.unwrap();
	tokio::fs::write(content.join("transcript/text.vtt"), b"WEBVTT")
		.await
		.unwrap();
	for name in ["a.jpg", "b.jpeg", "c.png", "d.bin"] {
		tokio::fs::write(content.join("thumbs").join(name), name)
			.await
			.unwrap();
	}

	// "transcript" keeps its singular folder name; other kinds are plural.
	let response = sidecar_call(dir.path(), "library-id", "transcript", "text.vtt")
		.await
		.unwrap();
	assert_eq!(
		response.headers()[header::CONTENT_TYPE],
		"application/octet-stream"
	);
	assert_eq!(response.headers()[header::CONTENT_LENGTH], "6");
	for (name, mime) in [
		("a.jpg", "image/jpeg"),
		("b.jpeg", "image/jpeg"),
		("c.png", "image/png"),
		("d.bin", "application/octet-stream"),
	] {
		let response = sidecar_call(dir.path(), "library-id", "thumb", name)
			.await
			.unwrap();
		assert_eq!(response.headers()[header::CONTENT_TYPE], mime, "{name}");
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
	}
	assert_eq!(
		sidecar_call(dir.path(), "library-id", "thumb", "missing.webp")
			.await
			.unwrap_err(),
		StatusCode::NOT_FOUND
	);
	assert_eq!(
		sidecar_call(dir.path(), "other", "thumb", "a.jpg")
			.await
			.unwrap_err(),
		StatusCode::NOT_FOUND
	);
}

/// VSS-007: every preview was `immutable`, and a new recipe wrote another file to the same address.
#[tokio::test]
async fn a_preview_that_was_made_again_is_not_answered_from_a_cache() {
	let dir = tempfile::tempdir().unwrap();
	let library = dir.path().join("libraries").join("one.winglibrary");
	let thumbs = library
		.join("sidecars")
		.join("content")
		.join("0c")
		.join("c0")
		.join(SIDECAR_UUID)
		.join("thumbs");
	tokio::fs::create_dir_all(&thumbs).await.unwrap();
	tokio::fs::write(library.join("library.json"), r#"{"id":"library-id"}"#)
		.await
		.unwrap();
	let preview = thumbs.join("a.webp");
	tokio::fs::write(&preview, "first").await.unwrap();
	let get = |version, headers| {
		sidecar_request(
			dir.path(),
			"library-id",
			"thumb",
			"a.webp",
			version,
			headers,
		)
	};

	let versioned = get(Some("1"), HeaderMap::new()).await.unwrap();
	assert_eq!(
		versioned.headers()[header::CACHE_CONTROL],
		"public, max-age=31536000, immutable"
	);

	// Without a version the client asks again, and gets the file only when it changed.
	let first = get(None, HeaderMap::new()).await.unwrap();
	assert_eq!(first.headers()[header::CACHE_CONTROL], "no-cache");
	let mut known = HeaderMap::new();
	known.insert(header::IF_NONE_MATCH, first.headers()[header::ETAG].clone());
	let same = get(None, known.clone()).await.unwrap();
	assert_eq!(same.status(), StatusCode::NOT_MODIFIED);
	tokio::fs::write(&preview, "the second one").await.unwrap();
	let changed = get(None, known).await.unwrap();
	assert_eq!(changed.status(), StatusCode::OK);
	assert_eq!(
		&to_bytes(changed.into_body(), 100).await.unwrap()[..],
		b"the second one"
	);
}

#[cfg(unix)]
#[tokio::test]
async fn sidecar_errors_distinguish_missing_libraries_and_unreadable_files() {
	let dir = tempfile::tempdir().unwrap();
	// A data folder without libraries is a server error, not a missing file.
	assert_eq!(
		sidecar_call(dir.path(), "library-id", "thumb", "a.webp")
			.await
			.unwrap_err(),
		StatusCode::INTERNAL_SERVER_ERROR
	);

	let library = dir.path().join("libraries/one.winglibrary");
	let thumbs = library
		.join("sidecars/content/0c/c0")
		.join(SIDECAR_UUID)
		.join("thumbs");
	tokio::fs::create_dir_all(&thumbs).await.unwrap();
	tokio::fs::write(library.join("library.json"), r#"{"id":"library-id"}"#)
		.await
		.unwrap();
	// A loop of symbolic links cannot be opened at all.
	std::os::unix::fs::symlink(thumbs.join("loop.webp"), thumbs.join("loop.webp")).unwrap();
	assert_eq!(
		sidecar_call(dir.path(), "library-id", "thumb", "loop.webp")
			.await
			.unwrap_err(),
		StatusCode::INTERNAL_SERVER_ERROR
	);
}

#[cfg(unix)]
#[tokio::test]
async fn unreadable_files_are_forbidden() {
	use std::os::unix::fs::PermissionsExt;

	let dir = tempfile::tempdir().unwrap();
	let path = dir.path().join("secret.mp3");
	tokio::fs::write(&path, b"x").await.unwrap();
	std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
	// Root reads any file, so the check only means something for other users.
	if std::fs::read(&path).is_err() {
		assert_eq!(
			file_response(&path, "test-token", None).await.unwrap_err(),
			StatusCode::FORBIDDEN
		);
	}
	std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
	let response = file_response(&path, "test-token", None).await.unwrap();
	assert_eq!(response.headers()[header::CONTENT_TYPE], "audio/mpeg");
	assert_eq!(response.headers()[header::ACCEPT_RANGES], "bytes");
}

#[test]
fn media_types_cover_the_formats_players_stream() {
	for (name, mime) in [
		("a.MP4", "video/mp4"),
		("a.m4v", "video/mp4"),
		("a.mov", "video/quicktime"),
		("a.webm", "video/webm"),
		("a.mkv", "video/x-matroska"),
		("a.avi", "video/x-msvideo"),
		("a.ogv", "video/ogg"),
		("a.mp3", "audio/mpeg"),
		("a.m4a", "audio/mp4"),
		("a.aac", "audio/aac"),
		("a.flac", "audio/flac"),
		("a.wav", "audio/wav"),
		("a.ogg", "audio/ogg"),
		("a.oga", "audio/ogg"),
		("a.opus", "audio/opus"),
		("a.txt", "application/octet-stream"),
		("noext", "application/octet-stream"),
	] {
		assert_eq!(content_type_for(std::path::Path::new(name)), mime, "{name}");
	}
}

#[test]
fn thumbnails_share_size_buckets_and_know_their_decoder() {
	assert_eq!(
		[0, 128, 129, 256, 257, 4096].map(thumb_bucket),
		[128, 128, 256, 256, 512, 512]
	);
	let kind = |name: &str| thumb_kind(std::path::Path::new(name));
	assert!(matches!(kind("a.JPG"), Some(ThumbKind::Image)));
	assert!(matches!(kind("a.tiff"), Some(ThumbKind::Image)));
	assert!(matches!(kind("a.MKV"), Some(ThumbKind::Video)));
	assert!(matches!(kind("a.3gp"), Some(ThumbKind::Video)));
	assert!(matches!(kind("a.pdf"), Some(ThumbKind::Pdf)));
	assert!(kind("a.txt").is_none());
	assert!(kind("noext").is_none());
}

async fn thumb_response(
	data_dir: &std::path::Path,
	path: &str,
	token: &str,
) -> Result<Response<Body>, StatusCode> {
	serve_thumb(
		State(state(data_dir.to_path_buf())),
		Query(ThumbQuery {
			path: path.into(),
			size: 64,
			token: token.into(),
		}),
	)
	.await
}

#[tokio::test]
async fn thumbnails_reject_what_they_cannot_decode() {
	let dir = tempfile::tempdir().unwrap();
	let root = dir.path();
	let text = |name: &str| root.join(name).to_string_lossy().into_owned();
	tokio::fs::write(root.join("notes.txt"), b"x")
		.await
		.unwrap();
	tokio::fs::write(root.join("broken.png"), b"not a png")
		.await
		.unwrap();
	tokio::fs::create_dir(root.join("folder.png"))
		.await
		.unwrap();

	for (path, token, expected) in [
		(text("notes.txt"), "bad-token", StatusCode::FORBIDDEN),
		(
			"relative.png".to_string(),
			"test-token",
			StatusCode::BAD_REQUEST,
		),
		(
			text("notes.txt"),
			"test-token",
			StatusCode::UNSUPPORTED_MEDIA_TYPE,
		),
		(text("missing.png"), "test-token", StatusCode::NOT_FOUND),
		(text("folder.png"), "test-token", StatusCode::BAD_REQUEST),
		(
			text("broken.png"),
			"test-token",
			StatusCode::UNPROCESSABLE_ENTITY,
		),
	] {
		assert_eq!(
			thumb_response(root, &path, token).await.unwrap_err(),
			expected,
			"{path}"
		);
	}
	// A failed decode is not cached, so a fixed file gets a thumbnail.
	assert!(!root.join("cache/thumbs").exists());
}

#[tokio::test]
async fn cached_thumbnails_are_served_without_decoding_again() {
	let dir = tempfile::tempdir().unwrap();
	let source = dir.path().join("photo.png");
	image::RgbImage::from_pixel(300, 150, image::Rgb([1, 2, 3]))
		.save(&source)
		.unwrap();
	let path = source.to_string_lossy().into_owned();
	let first = thumb_response(dir.path(), &path, "test-token")
		.await
		.unwrap();
	let first = to_bytes(first.into_body(), usize::MAX).await.unwrap();

	// Swap the cached bytes; a second request must return them as they are.
	let cache = dir.path().join("cache/thumbs");
	let entry = std::fs::read_dir(&cache).unwrap().next().unwrap().unwrap();
	std::fs::write(entry.path(), b"cached").unwrap();
	let second = thumb_response(dir.path(), &path, "test-token")
		.await
		.unwrap();
	assert_eq!(second.headers()[header::CONTENT_TYPE], "image/webp");
	assert_eq!(
		second.headers()[header::CACHE_CONTROL],
		"private, max-age=3600"
	);
	assert_eq!(
		&to_bytes(second.into_body(), 100).await.unwrap()[..],
		b"cached"
	);
	assert!(!first.is_empty());
}

#[tokio::test]
async fn host_tools_that_fail_hang_or_print_nothing_are_errors() {
	let sh = |script: &'static str| -> [&'static std::ffi::OsStr; 2] {
		["-c".as_ref(), script.as_ref()]
	};
	let short = std::time::Duration::from_millis(200);
	assert_eq!(
		tool_png_within("sh", &sh("sleep 30"), short)
			.await
			.unwrap_err(),
		"sh timed out"
	);
	// Starting Git's sh on a busy Windows runner can take longer than `short`, so the tools
	// that finish get a budget they cannot miss.
	let ample = std::time::Duration::from_secs(20);
	assert_eq!(
		tool_png_within("sh", &sh("exit 1"), ample)
			.await
			.unwrap_err(),
		"sh produced no image"
	);
	assert_eq!(
		tool_png_within("sh", &sh("true"), ample).await.unwrap_err(),
		"sh produced no image"
	);
	assert_eq!(
		tool_png_within("sh", &sh("printf png"), ample)
			.await
			.unwrap(),
		b"png"
	);
	let error = tool_png("/nonexistent/ffmpeg", &[]).await.unwrap_err();
	assert!(error.starts_with("/nonexistent/ffmpeg: "), "{error}");
}

#[tokio::test]
async fn cors_header_is_added_to_error_responses_too() {
	let dir = tempfile::tempdir().unwrap();
	let (address, _, shutdown) = start_server(dir.path().to_path_buf(), no_daemon())
		.await
		.unwrap();
	let response = request(&address, "/file?path=/x&token=wrong", None).await;
	let response = String::from_utf8_lossy(&response).to_ascii_lowercase();
	assert!(response.starts_with("http/1.1 403"));
	assert!(response.contains("access-control-allow-origin: *"));
	shutdown.send(()).await.unwrap();
}

#[test]
fn parse_range_handles_valid_suffix_open_and_bounded_ranges() {
	assert_eq!(parse_range("bytes=0-4", 10), Some((0, 4)));
	assert_eq!(parse_range("bytes=7-", 10), Some((7, 9)));
	assert_eq!(parse_range("bytes=-3", 10), Some((7, 9)));
	assert_eq!(parse_range("bytes=8-99", 10), Some((8, 9)));
	assert_eq!(parse_range("bytes=0-0", 10), Some((0, 0)));
}

#[test]
fn parse_range_rejects_invalid_or_ambiguous_forms() {
	for range in [
		"items=1-2",
		"bytes=0-1,3-4",
		"bytes=-",
		"bytes=abc-5",
		"bytes=0-abc",
		"bytes=6-2",
		"",
		"bytes=",
	] {
		assert_eq!(parse_range(range, 10), None, "{range}");
	}
}

#[test]
fn content_type_for_known_and_unknown_extensions() {
	for (path, expected) in [
		("clip.mp4", "video/mp4"),
		("clip.M4V", "video/mp4"),
		("clip.mov", "video/quicktime"),
		("clip.webm", "video/webm"),
		("clip.mkv", "video/x-matroska"),
		("track.mp3", "audio/mpeg"),
		("track.flac", "audio/flac"),
		("track.ogg", "audio/ogg"),
		("file.bin", "application/octet-stream"),
		("noext", "application/octet-stream"),
	] {
		let value = content_type_for(std::path::Path::new(path));
		assert_eq!(value, HeaderValue::from_static(expected), "{path}");
	}
}

#[test]
fn thumb_bucket_clamps_requested_sizes() {
	assert_eq!(thumb_bucket(0), 128);
	assert_eq!(thumb_bucket(1), 128);
	assert_eq!(thumb_bucket(128), 128);
	assert_eq!(thumb_bucket(129), 256);
	assert_eq!(thumb_bucket(256), 256);
	assert_eq!(thumb_bucket(257), 512);
	assert_eq!(thumb_bucket(4096), 512);
}

#[test]
fn thumb_kind_detects_supported_media_and_rejects_unknown() {
	assert!(matches!(
		thumb_kind(std::path::Path::new("photo.JPEG")),
		Some(ThumbKind::Image)
	));
	assert!(matches!(
		thumb_kind(std::path::Path::new("clip.mkv")),
		Some(ThumbKind::Video)
	));
	assert!(matches!(
		thumb_kind(std::path::Path::new("doc.PDF")),
		Some(ThumbKind::Pdf)
	));
	assert!(thumb_kind(std::path::Path::new("archive.zip")).is_none());
	assert!(thumb_kind(std::path::Path::new("noext")).is_none());
}

#[tokio::test]
async fn serve_thumb_rejects_bad_token_path_and_unsupported_media() {
	let dir = tempfile::tempdir().unwrap();
	let unsupported = dir.path().join("notes.txt");
	tokio::fs::write(&unsupported, b"hello").await.unwrap();
	let folder = dir.path().join("folder");
	tokio::fs::create_dir(&folder).await.unwrap();
	let image_dir = dir.path().join("looks-like.png");
	tokio::fs::create_dir(&image_dir).await.unwrap();
	let missing = dir.path().join("missing.png");

	let call = |path: &std::path::Path, token: &str| {
		serve_thumb(
			State(state(dir.path().to_path_buf())),
			Query(ThumbQuery {
				path: path.to_string_lossy().into_owned(),
				size: 128,
				token: token.into(),
			}),
		)
	};

	assert_eq!(
		call(&unsupported, "bad-token").await.unwrap_err(),
		StatusCode::FORBIDDEN
	);
	assert_eq!(
		call(std::path::Path::new("relative.png"), "test-token")
			.await
			.unwrap_err(),
		StatusCode::BAD_REQUEST
	);
	assert_eq!(
		call(&unsupported, "test-token").await.unwrap_err(),
		StatusCode::UNSUPPORTED_MEDIA_TYPE
	);
	assert_eq!(
		call(&folder, "test-token").await.unwrap_err(),
		StatusCode::UNSUPPORTED_MEDIA_TYPE
	);
	assert_eq!(
		call(&image_dir, "test-token").await.unwrap_err(),
		StatusCode::BAD_REQUEST
	);
	assert_eq!(
		call(&missing, "test-token").await.unwrap_err(),
		StatusCode::NOT_FOUND
	);
}

/// The app sends the shutdown signal when it exits; the server then stops and
/// frees its port instead of serving files for a gone session.
#[tokio::test]
async fn shutdown_stops_the_server_and_frees_the_port() {
	let dir = tempfile::tempdir().unwrap();
	let (address, _, shutdown) = start_server(dir.path().to_path_buf(), no_daemon())
		.await
		.unwrap();
	let response = request(&address, "/file?path=/x&token=wrong", None).await;
	assert!(response.starts_with(b"HTTP/1.1 403"));

	shutdown.send(()).await.unwrap();
	let host = address.trim_start_matches("http://").to_string();
	tokio::time::timeout(std::time::Duration::from_secs(5), async {
		while tokio::net::TcpStream::connect(&host).await.is_ok() {
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
	})
	.await
	.expect("the server keeps listening after shutdown");
}

/// A daemon that answers every question about protection with `reply`.
async fn protection_daemon(reply: serde_json::Value) -> DaemonLookup {
	use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

	let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
	let address = listener.local_addr().unwrap().to_string();
	tokio::spawn(async move {
		while let Ok((stream, _)) = listener.accept().await {
			let mut reader = BufReader::new(stream);
			let mut line = String::new();
			reader.read_line(&mut line).await.unwrap();
			let request: serde_json::Value = serde_json::from_str(&line).unwrap();
			assert_eq!(request["Query"]["method"], "query:libraries.protection");
			let answer = format!("{}\n", serde_json::json!({ "JsonOk": reply }));
			let _ = reader.into_inner().write_all(answer.as_bytes()).await;
		}
	});
	daemon_at(address)
}

/// The password of a library protects its databases. The previews are plain
/// files, so the server has to refuse them while the library is locked.
#[tokio::test]
async fn previews_of_a_protected_library_need_it_unlocked() {
	let dir = tempfile::tempdir().unwrap();
	let library = dir.path().join("libraries/test.winglibrary");
	let thumbs = library
		.join("sidecars/content/0c/c0")
		.join(SIDECAR_UUID)
		.join("thumbs");
	std::fs::create_dir_all(&thumbs).unwrap();
	std::fs::write(library.join("library.json"), r#"{"id":"library-id"}"#).unwrap();
	std::fs::write(thumbs.join("a.webp"), b"preview").unwrap();
	let ask = |daemon: DaemonLookup| {
		serve_sidecar(
			State(ServerState {
				daemon,
				..state(dir.path().to_path_buf())
			}),
			Path((
				"library-id".into(),
				SIDECAR_UUID.into(),
				"thumb".into(),
				"a.webp".into(),
			)),
			Query(SidecarQuery {
				token: "test-token".into(),
				// Such an address may be kept for good, but not when the library has a password.
				v: Some("1".into()),
			}),
			HeaderMap::new(),
		)
	};

	std::fs::write(library.join("library.db"), b"SQLite format 3\0rest").unwrap();
	let response = ask(no_daemon()).await.unwrap();
	assert_eq!(
		response.headers()[header::CACHE_CONTROL],
		"public, max-age=31536000, immutable"
	);

	std::fs::write(library.join("library.db"), b"salt of 16 bytes, then pages").unwrap();
	let unlocked = protection_daemon(serde_json::json!([{"unlocked": true}])).await;
	let response = ask(unlocked).await.unwrap();
	assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
	assert_eq!(
		&to_bytes(response.into_body(), 100).await.unwrap()[..],
		b"preview"
	);

	for daemon in [
		protection_daemon(serde_json::json!([{"unlocked": false}])).await,
		protection_daemon(serde_json::json!([])).await,
		protection_daemon(serde_json::json!("nonsense")).await,
		no_daemon(),
	] {
		assert_eq!(ask(daemon).await.unwrap_err(), StatusCode::LOCKED);
	}
}

/// The thumbnail route gets paths, so it cannot tell which library they are from.
#[tokio::test]
async fn no_thumbnail_is_stored_while_a_protected_library_is_unlocked() {
	let dir = tempfile::tempdir().unwrap();
	let picture = dir.path().join("picture.png");
	image::RgbImage::new(4, 4).save(&picture).unwrap();
	let ask = |daemon: DaemonLookup| {
		serve_thumb(
			State(ServerState {
				daemon,
				..state(dir.path().to_path_buf())
			}),
			Query(ThumbQuery {
				path: picture.to_string_lossy().into_owned(),
				size: 128,
				token: "test-token".into(),
			}),
		)
	};
	let open = serde_json::json!({"encrypted_at_rest": false, "unlocked": true});
	let locked = serde_json::json!({"encrypted_at_rest": true, "unlocked": false});
	let unlocked = serde_json::json!({"encrypted_at_rest": true, "unlocked": true});
	let cache = dir.path().join("cache/thumbs");

	for reply in [
		serde_json::json!([open, unlocked]),
		// A daemon that cannot say must not be read as "nothing is protected".
		serde_json::json!("nonsense"),
	] {
		let response = ask(protection_daemon(reply).await).await.unwrap();
		assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
		assert!(!cache.exists());
	}
	let response = ask(protection_daemon(serde_json::json!([open, locked])).await)
		.await
		.unwrap();
	assert_eq!(
		response.headers()[header::CACHE_CONTROL],
		"private, max-age=3600"
	);
	assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
}
