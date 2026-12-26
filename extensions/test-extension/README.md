# Test Extension

A small extension that uses every part of the SDK that works. The core tests run it
(`core/tests/wasm_job_execution_test.rs` and `core/tests/wasm_bridge_test.rs`).

| Job | Parameters | What it does |
| --- | --- | --- |
| `test-extension:counter` | `target`, optional `fail_at` and `panic_at` | Counts, reports progress, saves checkpoints and stops for a pause or a cancel |
| `test-extension:count_words` | `path` | Reads a file and reports the number of its words |
| `test-extension:list_folder` | `path` | Reports the names in a folder |

The last two need access to the path, see `PluginManager::grant_access`.

`test_extension.wasm` is the committed build. Run `scripts/build-test-extension.sh` from the repository root after a
change here, in `crates/sdk` or in `crates/sdk-macros`, and commit the file.
