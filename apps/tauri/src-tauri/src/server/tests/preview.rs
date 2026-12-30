use super::*;

#[tokio::test]
async fn file_preview_serves_full_and_partial_media() {
	let directory = tempfile::tempdir().unwrap();
	let source = directory.path().join("voice sample.MP3");
	tokio::fs::write(&source, b"0123456789").await.unwrap();
	let (url, token, shutdown) = start_server(directory.path().to_path_buf(), no_daemon())
		.await
		.unwrap();
	let target = file_target(&source, &token);

	for (range, status, content_range, body) in [
		("", "200 OK", None, &b"0123456789"[..]),
		(
			"bytes=2-4",
			"206 Partial Content",
			Some("bytes 2-4/10"),
			&b"234"[..],
		),
		(
			"bytes=7-",
			"206 Partial Content",
			Some("bytes 7-9/10"),
			&b"789"[..],
		),
		(
			"bytes=-3",
			"206 Partial Content",
			Some("bytes 7-9/10"),
			&b"789"[..],
		),
		(
			"bytes=8-99",
			"206 Partial Content",
			Some("bytes 8-9/10"),
			&b"89"[..],
		),
		(
			"bytes=10-",
			"416 Range Not Satisfiable",
			Some("bytes */10"),
			&b""[..],
		),
		("bytes=9-1", "200 OK", None, &b"0123456789"[..]),
		("bytes=0-1,3-4", "200 OK", None, &b"0123456789"[..]),
	] {
		let headers = format!("Range: {range}\r\n");
		let response = get_with_headers(&url, &target, &headers).await;
		let (head, result) = split_response(&response);
		assert!(head.starts_with(&format!("HTTP/1.1 {status}")), "{range}");
		assert!(head.contains("access-control-allow-origin: *"));
		if status != "416 Range Not Satisfiable" {
			assert!(head.contains("content-type: audio/mpeg"));
			assert!(head.contains("accept-ranges: bytes"));
		}
		match content_range {
			Some(value) => assert!(head.contains(&format!("content-range: {value}"))),
			None => assert!(!head.contains("content-range:")),
		}
		assert_eq!(result, body, "{range}");
	}
	shutdown.send(()).await.unwrap();
}

#[tokio::test]
async fn file_preview_rejects_non_files_and_handles_empty_files() {
	let directory = tempfile::tempdir().unwrap();
	let empty = directory.path().join("empty.wav");
	tokio::fs::write(&empty, []).await.unwrap();
	let (url, token, shutdown) = start_server(directory.path().to_path_buf(), no_daemon())
		.await
		.unwrap();

	for (path, status) in [
		(std::path::Path::new("relative.wav"), "400"),
		(directory.path(), "400"),
		(directory.path().join("missing.wav").as_path(), "404"),
	] {
		let response = get(&url, &file_target(path, &token)).await;
		assert!(response.starts_with(format!("HTTP/1.1 {status}").as_bytes()));
	}

	let target = file_target(&empty, &token);
	let response = get(&url, &target).await;
	let (head, body) = split_response(&response);
	assert!(head.starts_with("HTTP/1.1 200"));
	assert!(head.contains("content-length: 0"));
	assert!(body.is_empty());

	let response = get_with_headers(&url, &target, "Range: bytes=0-\r\n").await;
	let (head, body) = split_response(&response);
	assert!(head.starts_with("HTTP/1.1 416"));
	assert!(head.contains("content-range: bytes */0"));
	assert!(body.is_empty());
	shutdown.send(()).await.unwrap();
}

#[tokio::test]
async fn sidecar_preview_resolves_library_and_serves_variant_types() {
	let directory = tempfile::tempdir().unwrap();
	let folder = directory.path().join("libraries/Test.winglibrary");
	let content_uuid = "0cc0b48f-a475-53ec-a580-bc7d47b486a9";
	let content = folder.join("sidecars/content/0c/c0").join(content_uuid);
	let library_id = "6dd13bc8-ba21-4c13-9bc0-a9c1b2f98df1";
	let (url, token, shutdown) = start_server(directory.path().to_path_buf(), no_daemon())
		.await
		.unwrap();

	let route = format!("/sidecar/{library_id}/{content_uuid}");
	let missing_libraries = get(&url, &format!("{route}/thumb/detail.webp?token={token}")).await;
	assert!(missing_libraries.starts_with(b"HTTP/1.1 500"));

	for (kind, variant, content_type) in [
		("thumb", "detail.webp", "image/webp"),
		("thumb", "detail.jpeg", "image/jpeg"),
		("thumb", "detail.png", "image/png"),
		("transcript", "original.txt", "application/octet-stream"),
	] {
		let category = if kind == "transcript" {
			"transcript"
		} else {
			"thumbs"
		};
		let output = content.join(category);
		tokio::fs::create_dir_all(&output).await.unwrap();
		tokio::fs::write(output.join(variant), variant.as_bytes())
			.await
			.unwrap();
		tokio::fs::write(
			folder.join("library.json"),
			serde_json::json!({"id": library_id}).to_string(),
		)
		.await
		.unwrap();
		let response = get(&url, &format!("{route}/{kind}/{variant}?token={token}")).await;
		let (head, body) = split_response(&response);
		assert!(head.starts_with("HTTP/1.1 200"));
		assert!(head.contains(&format!("content-type: {content_type}")));
		assert!(head.contains("cache-control: no-cache"));
		let versioned = format!("{route}/{kind}/{variant}?v=1&token={token}");
		let response = get(&url, &versioned).await;
		let (head, _) = split_response(&response);
		assert!(head.contains("cache-control: public, max-age=31536000, immutable"));

		// The same file is not sent twice, and one that was made again is.
		let etag = head.lines().find_map(|line| line.strip_prefix("etag: "));
		let known = format!("If-None-Match: {}\r\n", etag.unwrap());
		let target = format!("{route}/{kind}/{variant}?token={token}");
		let response = get_with_headers(&url, &target, &known).await;
		assert!(response.starts_with(b"HTTP/1.1 304"));
		tokio::fs::write(output.join(variant), b"made again")
			.await
			.unwrap();
		let response = get_with_headers(&url, &target, &known).await;
		let (head, changed) = split_response(&response);
		assert!(head.starts_with("HTTP/1.1 200"));
		assert_eq!(changed, b"made again");
		assert_eq!(body, variant.as_bytes());
	}

	let missing_variant = get(&url, &format!("{route}/thumb/missing.webp?token={token}")).await;
	assert!(missing_variant.starts_with(b"HTTP/1.1 404"));
	let missing_library = get(
		&url,
		&format!("/sidecar/missing/{content_uuid}/thumb/detail.webp?token={token}"),
	)
	.await;
	assert!(missing_library.starts_with(b"HTTP/1.1 404"));
	let denied = get(&url, &format!("{route}/thumb/detail.webp?token=wrong")).await;
	assert!(denied.starts_with(b"HTTP/1.1 403"));
	shutdown.send(()).await.unwrap();
}

/// Addresses shared with the core, wing-server and the TypeScript client.
fn sidecar_fixture() -> serde_json::Value {
	serde_json::from_str(include_str!(
		"../../../../../../packages/ts-client/src/__fixtures__/sidecar-addresses.json"
	))
	.unwrap()
}

/// One library, `lib-1`, in `<data dir>/libraries/One.winglibrary`.
async fn one_library(data_dir: &std::path::Path) -> std::path::PathBuf {
	let library = data_dir.join("libraries/One.winglibrary");
	tokio::fs::create_dir_all(&library).await.unwrap();
	tokio::fs::write(library.join("library.json"), r#"{"id":"lib-1"}"#)
		.await
		.unwrap();
	library
}

#[tokio::test]
async fn shared_sidecar_addresses_need_the_session_token() {
	let directory = tempfile::tempdir().unwrap();
	let library = one_library(directory.path()).await;
	let (url, token, shutdown) = start_server(directory.path().to_path_buf(), no_daemon())
		.await
		.unwrap();

	for entry in sidecar_fixture()["accepted"].as_array().unwrap() {
		let relative = entry["file"].as_str().unwrap();
		let route = format!("/sidecar/lib-1/{}", entry["route"].as_str().unwrap());
		let target = format!("{route}?token={token}");

		let pending = get(&url, &target).await;
		let (head, _) = split_response(&pending);
		assert!(head.starts_with("HTTP/1.1 404"), "{route}: {head}");
		assert!(!head.contains("cache-control"), "{head}");

		let file = library.join(relative);
		tokio::fs::create_dir_all(file.parent().unwrap())
			.await
			.unwrap();
		tokio::fs::write(&file, relative).await.unwrap();
		let ready = get(&url, &target).await;
		let (head, body) = split_response(&ready);
		assert!(head.starts_with("HTTP/1.1 200"), "{route}: {head}");
		assert_eq!(body, relative.as_bytes());

		for (refused, status) in [
			(route.clone(), "HTTP/1.1 400"),
			(format!("{route}?token="), "HTTP/1.1 403"),
			(format!("{route}?token=wrong"), "HTTP/1.1 403"),
		] {
			let response = get(&url, &refused).await;
			let text = String::from_utf8_lossy(&response);
			assert!(text.starts_with(status), "{refused}: {text}");
			assert!(!text.contains(directory.path().to_str().unwrap()), "{text}");
			assert!(!text.contains(relative), "{text}");
		}
	}
	shutdown.send(()).await.unwrap();
}

#[test]
fn sidecar_paths_match_the_core_layout_and_refuse_bad_parts() {
	let id = "550e8400-e29b-41d4-a716-446655440000";
	let fixture = sidecar_fixture();
	for entry in fixture["accepted"].as_array().unwrap() {
		let address = &entry["address"]["Sidecar"];
		let name = format!(
			"{}.{}",
			address["variant"].as_str().unwrap(),
			address["format"].as_str().unwrap()
		);
		// Folders use the canonical UUID, however the client writes it.
		for id in [id.to_string(), id.to_uppercase(), id.replace('-', "")] {
			assert_eq!(
				sidecar_relative_path(&id, address["kind"].as_str().unwrap(), &name),
				Some(entry["file"].as_str().unwrap().into())
			);
		}
	}
	for variant in fixture["rejected_variants"].as_array().unwrap() {
		let name = format!("{}.webp", variant.as_str().unwrap());
		assert_eq!(sidecar_relative_path(id, "thumb", &name), None, "{name:?}");
	}
	for (id, kind, name) in [
		("", "thumb", "grid.webp"),
		("../x", "thumb", "grid.webp"),
		(id, "", "grid.webp"),
		(id, "thumbs", "grid.webp"),
		(id, "..", "grid.webp"),
		(id, "thumb", "grid"),
		(id, "thumb", "grid."),
		(id, "thumb", "grid.a/b"),
	] {
		assert_eq!(
			sidecar_relative_path(id, kind, name),
			None,
			"{id}/{kind}/{name}"
		);
	}
}

/// A webview that navigates away mid-download must not leave the file open.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn closing_the_connection_mid_download_closes_the_sidecar() {
	use tokio::io::AsyncReadExt;

	let directory = tempfile::tempdir().unwrap();
	let library = one_library(directory.path()).await;
	let fixture = sidecar_fixture();
	let entry = &fixture["accepted"][0];
	let file = library.join(entry["file"].as_str().unwrap());
	tokio::fs::create_dir_all(file.parent().unwrap())
		.await
		.unwrap();
	// More than the socket buffers hold, so the server is still sending.
	tokio::fs::write(&file, vec![7u8; 32 * 1024 * 1024])
		.await
		.unwrap();
	let file = file.canonicalize().unwrap();
	let is_open = || {
		std::fs::read_dir("/proc/self/fd")
			.unwrap()
			.flatten()
			.any(|fd| std::fs::read_link(fd.path()).is_ok_and(|target| target == file))
	};
	let (url, token, shutdown) = start_server(directory.path().to_path_buf(), no_daemon())
		.await
		.unwrap();

	let mut connection = tokio::net::TcpStream::connect(url.trim_start_matches("http://"))
		.await
		.unwrap();
	let route = entry["route"].as_str().unwrap();
	connection
		.write_all(
			format!("GET /sidecar/lib-1/{route}?token={token} HTTP/1.1\r\nHost: localhost\r\n\r\n")
				.as_bytes(),
		)
		.await
		.unwrap();
	let mut first = [0u8; 1024];
	connection.read_exact(&mut first).await.unwrap();
	assert!(first.starts_with(b"HTTP/1.1 200"));
	assert!(is_open());

	drop(connection);
	tokio::time::timeout(std::time::Duration::from_secs(10), async {
		while is_open() {
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
	})
	.await
	.expect("the closed connection still holds the sidecar open");
	shutdown.send(()).await.unwrap();
}

fn file_target(path: &std::path::Path, token: &str) -> String {
	let mut url = tauri::Url::parse("http://localhost/file").unwrap();
	url.query_pairs_mut()
		.append_pair("path", &path.to_string_lossy())
		.append_pair("token", token);
	format!("/file?{}", url.query().unwrap())
}

fn split_response(response: &[u8]) -> (&str, &[u8]) {
	let split = response
		.windows(4)
		.position(|part| part == b"\r\n\r\n")
		.unwrap();
	(
		std::str::from_utf8(&response[..split]).unwrap(),
		&response[split + 4..],
	)
}
