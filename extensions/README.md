# WingDrive Extensions

Extensions are Rust crates that compile to WebAssembly and run inside the daemon.

| Folder | What it is |
| --- | --- |
| `test-extension/` | Small working extension: a counter that pauses and resumes, and jobs that read files and folders |
| `photos/` | Design study of a large extension. It compiles, but most of the calls it makes panic in the SDK |

The SDK is `crates/sdk` and its macros are `crates/sdk-macros`. Start with `crates/sdk/README.md`. The host side, with
permissions and limits, is described in `core/src/infra/extension/README.md`.

Extensions are not members of the root workspace. Build one from its folder:

```bash
rustup target add wasm32-unknown-unknown
cd extensions/test-extension
cargo build --target wasm32-unknown-unknown --release
```

CI compiles both folders. The core tests run the committed `test-extension/test_extension.wasm`, so rebuild and commit it
with `scripts/build-test-extension.sh` after a change to the SDK, the macros or that extension.
