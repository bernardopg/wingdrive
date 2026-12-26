# WingDrive Extension SDK

Rust API for WingDrive extensions, which are WebAssembly modules that the daemon runs in a sandbox. The macros generate
the exports, and this crate wraps the calls to the host.

An extension can run jobs, log, and read the files and folders that the user gave it. The other types here (agents,
actions, queries, models, tags, AI) exist so that `extensions/photos` compiles. Their methods panic, which fails the job.
`core/src/infra/extension/README.md` describes the host side: permissions, limits and the raw interface.

## Example

```rust
use wingdrive_sdk::prelude::*;
use wingdrive_sdk::{extension, job};

#[extension(id = "word-count", name = "Word Count", version = "0.1.0", jobs = [count_words])]
struct WordCount;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Paths {
    pub paths: Vec<String>,
    pub done: usize,
    pub words: usize,
}

#[job(name = "count")]
fn count_words(ctx: &JobContext, state: &mut Paths) -> Result<()> {
    while let Some(path) = state.paths.get(state.done) {
        if ctx.check_interrupt_sync() {
            return Err(Error::Interrupted);
        }
        let content = ctx.vdfs().read_file(path)?;
        state.words += String::from_utf8_lossy(&content).split_whitespace().count();
        state.done += 1;
        ctx.checkpoint(state)?;
        ctx.report_progress(
            state.done as f32 / state.paths.len() as f32,
            &format!("{} words", state.words),
        );
    }
    Ok(())
}
```

`extensions/test-extension` is a complete extension with its manifest and build files.

## Jobs

`#[job]` turns a function with the signature `(ctx: &JobContext, state: &mut State) -> Result<()>` into a job. `State`
implements `Serialize`, `Deserialize` and `Default`. The function can be `async`, but nothing in a guest ever has to
wait, so a future that is not ready at once fails the job.

- The state starts from the parameters of the job. Add `#[serde(default)]` to it, and callers can leave fields out.
- `ctx.checkpoint(state)` saves the state. The host writes the newest one every 250 ms.
- Return `Error::Interrupted` when `ctx.check_interrupt_sync()` is true. The state is saved then, and a paused job
  continues from it. A job that does not stop is stopped by the host and continues from its last checkpoint.
- Any other error, and a panic, fails the job with its message.
- Keep the state small, because every checkpoint writes all of it.

## Files

```rust
let content = ctx.vdfs().read_file("/home/sam/Receipts/may.txt")?;   // the whole file

let file = ctx.vdfs().open("/home/sam/Receipts/may.pdf")?;           // or in parts
let mut header = [0; 1024];
let read = file.read_at(0, &mut header)?;

for entry in ctx.vdfs().list_directory("/home/sam/Receipts")? {      // the first 1000 entries
    ctx.log(&entry.name);
}
```

Paths are absolute. A path outside the granted folders gives `Error::PermissionDenied`, also when it gets there through
`..` or a link. An open file belongs to one run of the job. After a pause, or when the access was taken back, it gives
`Error::ExpiredHandle`. Keep the path in the state and open the file again.

## Manifest

```json
{
	"id": "word-count",
	"name": "Word Count",
	"version": "0.1.0",
	"description": "Counts words",
	"author": "Sam",
	"wasm_file": "word_count.wasm",
	"permissions": {
		"methods": ["vdfs.read", "query:files.directory_listing"],
		"libraries": ["*"],
		"max_memory_mb": 64
	}
}
```

`read_file` and `open` need `vdfs.read`, and `list_directory` needs `query:files.directory_listing`. The manifest only
asks. The user decides which folders the extension can read.

## Build

```bash
rustup target add wasm32-unknown-unknown
cargo build --target wasm32-unknown-unknown --release
```

Put the `.wasm` file next to `manifest.json` in `<data dir>/extensions/<id>/`.
