//! Loading and unloading WASM extensions.

use serde_json::json;
use tempfile::TempDir;
use wing_core::infra::extension::PluginError;

#[path = "helpers/wasm_guest.rs"]
mod wasm_guest;

use wasm_guest::{guest, manifest, run, Host};

async fn load_error(host: &Host, id: &str) -> PluginError {
	host.plugins()
		.read()
		.await
		.load_plugin(id)
		.await
		.expect_err("the extension must not load")
}

#[test]
fn an_extension_loads_unloads_and_loads_again() {
	run(async {
		let data = TempDir::new().unwrap();
		let host = Host::start(data.path()).await;
		host.install_test_extension();
		host.load("test-extension").await;

		{
			let plugins = host.plugins().read().await;
			assert_eq!(plugins.list_plugins().await, ["test-extension"]);
			let manifest = plugins.get_manifest("test-extension").await.unwrap();
			assert_eq!(manifest.name, "Test Extension");
			assert!(plugins.job_registry().has_job("test-extension:counter"));
			assert!(matches!(
				plugins.load_plugin("test-extension").await,
				Err(PluginError::AlreadyLoaded(_))
			));

			plugins.reload_plugin("test-extension").await.unwrap();
			assert!(plugins.job_registry().has_job("test-extension:counter"));

			plugins.unload_plugin("test-extension").await.unwrap();
			assert!(plugins.list_plugins().await.is_empty());
			assert!(!plugins.job_registry().has_job("test-extension:counter"));
			assert!(matches!(
				plugins.unload_plugin("test-extension").await,
				Err(PluginError::NotFound(_))
			));
		}
		host.stop().await;
	});
}

#[test]
fn an_extension_that_does_not_load_leaves_nothing_behind() {
	run(async {
		let data = TempDir::new().unwrap();
		let host = Host::start(data.path()).await;
		let none = json!({ "methods": [] });
		let good = guest("", "(i32.const 0)");

		// The id decides about jobs and access, so another folder cannot claim it.
		host.install("folder", &manifest("other", none.clone()), good.as_bytes());
		let error = load_error(&host, "folder").await;
		assert!(error.to_string().contains("'other'"), "{error}");

		for id in ["../folder", "..", "", "a:b"] {
			let error = load_error(&host, id).await;
			assert!(error.to_string().contains("not an extension id"), "{error}");
		}

		let mut outside = manifest("outside", none.clone());
		host.install("outside", &outside, good.as_bytes());
		outside["wasm_file"] = json!("../folder/guest.wasm");
		host.install("outside", &outside, good.as_bytes());
		let error = load_error(&host, "outside").await;
		assert!(
			error.to_string().contains("next to the manifest"),
			"{error}"
		);

		let failing = good.replace(
		"(i32.const 16) (i32.const 3) (i32.const 16) (i32.const 3) (i32.const 1)))",
		"(i32.const 16) (i32.const 3) (i32.const 16) (i32.const 3) (i32.const 1))\n(drop) (i32.const 7))",
	);
		for (id, wasm, expected) in [
			("garbage", "not wasm", "compile"),
			("empty", "(module)", "no memory"),
			(
				"no-init",
				r#"(module (memory (export "memory") 1))"#,
				"no plugin_init",
			),
			(
				"unknown-import",
				r#"(module (import "wingdrive" "format_disk" (func)))"#,
				"format_disk",
			),
			("failing", failing.as_str(), "plugin_init returned 7"),
		] {
			host.install(id, &manifest(id, none.clone()), wasm.as_bytes());
			let error = load_error(&host, id).await;
			assert!(error.to_string().contains(expected), "{id}: {error}");
		}

		let plugins = host.plugins().read().await;
		assert!(plugins.list_plugins().await.is_empty());
		// `failing` had registered its job before it failed.
		assert!(plugins.job_registry().list_all_jobs().is_empty());
		drop(plugins);
		host.stop().await;
	});
}
