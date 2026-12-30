# WingDrive Core v2 Development Guide

## Quick Start

### Development Workflow

1. Start daemon: `cargo run --bin wing-daemon`
2. Make code changes
3. Run tests: `cargo test`
4. Rebuild and restart: `cargo run --bin wing -- restart`
5. Test via CLI: `cargo run --bin wing -- <command>`

### Common Commands

```bash
cargo build                              # Build the project
cargo test                               # Run all tests
cargo test <test_name>                   # Run specific test
cargo clippy                             # Lint code
cargo fmt                                # Format code
cargo run --bin wing -- <command>      # Run CLI (binary is `wing`)
```

### Common Mistakes

- Running `wingdrive` or `wing-cli` instead of `wing` (the CLI binary is `wing`, crate `wing-cli`)
- Forgetting to restart daemon after rebuilding
- Using `println!` instead of `tracing` macros (`info!`, `debug!`, etc)
- Implementing `Wire` manually instead of using `register_*` macros
- Blocking the async runtime with synchronous I/O operations
- Hardcoding user-visible English text in the UI instead of an i18n key (see [Internationalization](#internationalization-i18n))

### Quick tips

- On frontend apps, such as the interface in React, you must ALWAYS ensure type-safety based on the auto generated TypeScript types from `ts-client`. Never cast to as any or redefine backend types. our hooks are typesafe with correct input/output types, but sometimes you might need to access types directly from the `ts-client`.
- If you have changed types on the backend that are public to the frontend (have `Type` derive), then you must regenerate the types using `cargo run --bin generate_typescript_types`
- Read the `.mdx` files in /docs for context on any part of the app, they are kept up to date.
- WingDrive ships for Linux (supported), Windows (supported since 3.12.0, beta from 3.0.0), Android (supported since 3.12.0) and macOS (preview `.dmg` for Apple silicon since 3.7.0 and for Intel after 3.13.1, ad hoc signed, not notarized, no self-update).
  Code that touches paths, processes, the clipboard or the shell needs both platforms in mind; see
  [Windows](#windows).

## Architecture Overview

WingDrive uses daemon-client architecture. A single daemon process manages core functionality. Clients (the desktop app, `wing`, `wing-server` and its web UI) speak JSON-RPC 2.0 to it over TCP on `127.0.0.1` (port 6969 for the default instance; each named instance gets its own port, which `crates/daemon-address` chooses and records in `daemon.lock` in its data folder), or over WebSocket for the web UI. Mobile embeds the core instead.

### CQRS and DDD Pattern

- **Domain** (`src/domain/`): Core data structures and business logic (nouns)
- **Operations** (`src/ops/`): Actions and queries (verbs)
- **Actions**: State-changing operations (writes)
- **Queries**: Data retrieval without state changes (reads)

### Feature Module Structure

Each feature lives in its own module under `src/ops/`. Example: `src/ops/files/share`

```
src/ops/files/share/
├── action.rs      # State-changing logic
├── input.rs       # Action input structures
├── output.rs      # Action output structures
└── job.rs         # Long-running job implementation (if needed)
```

Complete feature example:

```rust
// src/ops/files/share/input.rs
#[derive(Debug, Serialize, Deserialize)]
pub struct ShareFileInput {
    pub file_id: i32,
    pub recipient: String,
}

// src/ops/files/share/output.rs
#[derive(Debug, Serialize, Deserialize)]
pub struct ShareFileOutput {
    pub share_id: String,
    pub url: String,
}

// src/ops/files/share/action.rs
use super::{ShareFileInput, ShareFileOutput};

pub struct ShareFileAction;

crate::register_library_action!(ShareFileAction, "files.share");

impl Action for ShareFileAction {
    type Input = ShareFileInput;
    type Output = ShareFileOutput;

    async fn run(input: Self::Input, ctx: &ActionContext) -> Result<Self::Output> {
        // Implementation
    }
}
```

## Communication Architecture

WingDrive supports multiple communication patterns for different platforms and use cases.

### Daemon-Client Communication (Tauri Desktop, CLI, Web)

The Tauri desktop app, CLI, and web interface connect to the daemon over local TCP (or WebSockets for web). Communication uses JSON-RPC 2.0 with Wire method strings.

**Registration Macros:**

Never implement `Wire` manually. Use registration macros:

```rust
// Queries
crate::register_query!(NetworkStatusQuery, "network.status");
// Generates: "query:network.status"

// Library Actions
crate::register_library_action!(FileCopyAction, "files.copy");
// Generates: "action:files.copy.input"

// Core Actions
crate::register_core_action!(LibraryCreateAction, "libraries.create");
// Generates: "action:libraries.create.input"
```

**Registry System:**

The `inventory` crate collects operations at compile time. When you use `register_query!` or `register_library_action!`, the operation automatically appears in global `QUERIES` and `ACTIONS` hashmaps at startup. You never manually register operations.

Location: `core/src/infra/wire/registry.rs`

### Tauri Desktop Development

The Tauri app (`apps/tauri/`) is the primary desktop application for WingDrive. It connects to the daemon via the TypeScript client.

**Development Workflow:**

```bash
# Install dependencies
bun install

# Run Tauri app in dev mode (auto-starts daemon)
cd apps/tauri
bun run tauri:dev

# Build for production
bun run tauri:build
```

**TypeScript Client:**

The TypeScript client (`packages/ts-client/`) is auto-generated from Rust types using Specta:

```bash
# Generate TypeScript types
cargo run --bin generate_typescript_types
```

**Output:** `packages/ts-client/src/generated/`. CI fails when the committed copy is stale.

**Architecture:**

```
Tauri App (React)
    ↓
@wingdrive/ts-client (TypeScript)
    ↓
Daemon (TCP / WebSocket / IPC)
    ↓
RpcServer (Rust)
    ↓
Operation Registry
```

### Internationalization (i18n)

Every user-visible string in the UI is translated. A change that adds or edits UI text is not done until
the text goes through i18n with both English and Brazilian Portuguese entries. Reviews reject hardcoded
strings.

- **Stack:** i18next with react-i18next, set up in `packages/interface/src/i18n/`. English (`en`) is the
  source language and `pt` (Brazilian Portuguese) is the target. The daemon stores the choice in
  `preferences.language` as a two-letter code, which is why the folder is `pt`, not `pt-BR`.
- **Catalogs:** `packages/interface/src/i18n/locales/<lang>/<namespace>.json`. The namespaces are
  `settings`, `explorer`, `inspector`, `dialogs`, `navigation` and `common`. Add keys to the namespace that
  owns the component. A new namespace must also be registered in `i18n/index.ts`.
- **What to translate:** JSX text, labels, tooltips, `title`, `placeholder`, `aria-label`, `alt`, menu and
  context-menu items, toasts, dialogs, confirmations and empty states.
- **What not to translate:** logs, errors that never reach the user, identifiers, protocol and enum
  values, paths, URLs, keyboard symbols, and brand names (WingDrive, Wingbot).
- **In components:** `const { t } = useTranslation("explorer");` then `t("contextMenu.copy")`.
  `apps/tauri/src` imports `useTranslation` and `i18n` from `@wingdrive/interface`.
- **Outside React render** (module constants, registries, callbacks built once): never call `t` at module
  load. Resolve at call time with `i18n.t("explorer:contextMenu.copy")`, or store the key and translate
  where it is rendered. Add `t` to the dependencies of any `useMemo`/`useCallback` that builds labels.
- **Interpolation and plurals:** `t("copied", { count })` with `{{count}}` in JSON, and `_one` / `_other`
  suffixes for plurals. Never concatenate translated fragments into a sentence.
- **Parity:** `en` and `pt` files must have the same keys. Portuguese uses natural Brazilian wording with
  correct diacritics. Keys are nested and named after the component (`emptyState.title`), and JSON uses
  tab indentation.
- **Crowdin:** project `wingdrive`, configured in `crowdin.yml`. `.github/workflows/crowdin.yml` uploads the
  `en` sources on every push to `main` that changes them and opens a `chore(i18n)` pull request with the
  translations. To sync locally, use `bun crowdin upload sources` and `bun crowdin download` with
  `CROWDIN_PERSONAL_TOKEN` and `CROWDIN_PROJECT_ID` set. Do not edit Crowdin-managed `pt` strings by hand
  in the same pull request as a Crowdin sync.

### Native Prototypes (iOS, macOS)

**Note:** iOS and macOS apps are experimental prototypes, not production apps.

Native prototypes embed the core directly as a library via FFI rather than connecting to a daemon. They are private and not in this repository; only the generated Swift client is.

**Swift Client Generation:**

For the prototypes, Swift types can be generated:

```bash
cargo run --bin generate_swift_types
```

Output: `packages/swift-client/Sources/WingDriveClient/`

### Extension System (WASM)

Extensions run as sandboxed WASM modules that interact with WingDrive core via host functions. Extensions are distributed as compiled `.wasm` files.

**Architecture:**

```
Extension.wasm (compiled Rust)
    ↓
wingdrive-sdk (Rust crate)
    ↓
Host Functions (FFI boundary)
    ↓
Core (VDFS, Jobs, AI, etc.)
```

**Key Components:**

**SDK Location:** `crates/sdk/`

- High-level Rust API abstracting FFI details
- Procedural macros for extension definition
- Type-safe job, model, and action builders

**Extension Development:**

Extensions use procedural macros to minimize boilerplate:

```rust
use wingdrive_sdk::prelude::*;

#[extension(
    id = "test-extension",
    name = "Test Extension",
    version = "0.1.0",
    jobs = [test_counter],
)]
struct TestExtension;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CounterState {
    pub current: u32,
    pub target: u32,
}

#[job(name = "counter")]
fn test_counter(ctx: &JobContext, state: &mut CounterState) -> Result<()> {
    ctx.log(&format!("Starting counter (current: {}, target: {})",
        state.current, state.target));

    while state.current < state.target {
        // The state is saved when a job returns this error.
        if ctx.check_interrupt_sync() {
            return Err(Error::Interrupted);
        }

        state.current += 1;
        ctx.report_progress(
            state.current as f32 / state.target as f32,
            &format!("Counted {}/{}", state.current, state.target),
        );

        if state.current % 10 == 0 {
            ctx.checkpoint(state)?;
        }
    }

    Ok(())
}
```

**Host Functions:**

Extensions import minimal FFI functions:

```rust
#[link(wasm_import_module = "wingdrive")]
extern "C" {
    fn wingdrive_log(level: u32, msg_ptr: *const u8, msg_len: usize);
    fn register_job(
        job_name_ptr: *const u8,
        job_name_len: u32,
        export_fn_ptr: *const u8,
        export_fn_len: u32,
        resumable: u32,
    ) -> i32;
}
```

**Building Extensions:**

```bash
# From extension directory
cargo build --target wasm32-unknown-unknown --release

# Output: target/wasm32-unknown-unknown/release/extension_name.wasm
```

**Extension Capabilities:**

Extensions can define:

- Models: Data structures stored in `models` table (content-scoped, standalone, or entry-scoped)
- Jobs: Long-running resumable operations
- Actions: User-invoked operations with preview-commit workflow
- Agents: Autonomous logic with memory and event handling
- UI: Custom views via `ui_manifest.json`

**Example Use Cases:**

- Photos extension: Face detection, scene tagging, album organization
- Finance extension: Receipt extraction, expense tracking
- Research extension: Citation extraction, knowledge graphs

**Key Benefits:**

- Single `.wasm` file works on all platforms
- True sandboxing (WASM isolation)
- Resumable jobs with checkpointing
- Type-safe API with procedural macros
- No core modifications needed for new features

**Documentation:**

- `extensions/test-extension/` - Working example extension
- `crates/sdk/` - SDK implementation
- `crates/sdk-macros/` - SDK procedural macros

**Status:** the core loads WASM modules through `core/src/infra/extension/` (feature `wasm`, on by default except on mobile).
Jobs run, and they read files and folders that were granted. Models, actions, agents and UI are design only, and their SDK
methods panic. `core/src/infra/extension/README.md` has the interface, the permissions and the limits. The core tests run the
committed `test_extension.wasm`: rebuild it with `scripts/build-test-extension.sh` after a change to the SDK.
Extensions are milestone M5 work (`PLUG-000`).

### Adapters (store)

Adapters are processes, not WASM: the daemon starts them, writes the config and the last cursor as
JSON on stdin, and stores the JSON lines they print. The contract is `docs/core/adapters.mdx`;
`ScriptAdapter` (`crates/archive/src/adapter/script.rs`) implements it, and a change to one needs
the other. Official adapters live in the registry repository `bernardopg/wingdrive-adapters`, not in
this one; the store design is `docs/design/adapter-store.md`, and the signed index, trust levels
and install checks are in `docs/core/adapter-store.mdx` (`crates/archive/src/store.rs`).

## Code Standards

### Import Organization

Group imports with blank lines between groups:

```rust
// Standard library
use std::path::PathBuf;
use std::sync::Arc;

// External crates
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

// Local modules
use crate::domain::library::Library;
use crate::ops::Action;
```

### Naming Conventions

- Functions/variables: `snake_case`
- Types: `PascalCase`
- Constants: `SCREAMING_SNAKE_CASE`

### Error Handling

Use `Result<T, E>` for all fallible operations. Use `thiserror` for custom errors, `anyhow` for application errors.

```rust
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ShareError {
    #[error("File not found: {0}")]
    FileNotFound(i32),

    #[error("Permission denied")]
    PermissionDenied,

    #[error("Database error: {0}")]
    Database(#[from] sea_orm::DbErr),
}

pub async fn share_file(id: i32) -> Result<String, ShareError> {
    let file = find_file(id).await.ok_or(ShareError::FileNotFound(id))?;
    // Implementation
    Ok(share_url)
}
```

### Async Code

- Use `async/await` syntax
- Prefer `tokio` primitives (`tokio::sync::RwLock`, `tokio::spawn`)
- Avoid blocking operations (use `tokio::fs` not `std::fs`)
- Use `tokio::task::spawn_blocking` for CPU-intensive work

### Resumable Jobs

Store job state within the job struct. Use `#[serde(skip)]` for non-persistent fields.

```rust
#[derive(Serialize, Deserialize)]
pub struct FileCopyJob {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub copied_files: Vec<PathBuf>,  // Persisted for resumability

    #[serde(skip)]
    pub progress_tx: Option<tokio::sync::mpsc::Sender<Progress>>,  // Not persisted
}

impl Job for FileCopyJob {
    async fn run(&mut self, ctx: &JobContext) -> Result<()> {
        ctx.log().info("Starting file copy job");

        for file in &self.files_to_copy {
            if self.copied_files.contains(file) {
                continue;  // Skip already copied files on resume
            }

            copy_file(file).await?;
            self.copied_files.push(file.clone());
        }

        Ok(())
    }
}
```

### Documentation

**Core principle:** Explain WHY, not WHAT. Keep comments as short as possible. One sentence explaining rationale beats a paragraph restating code.

**Module docs (`//!`):**
- Add a title with `#` for the module name
- Explain what the module does in plain language (not bullet points)
- Include design rationale naturally in prose
- Add runnable code examples showing usage

````rust
//! # File Sharing System
//!
//! `core::ops::files::share` provides temporary file sharing via signed URLs.
//! Share links expire after 7 days by default to prevent indefinite access to
//! private files. UUID v5 deterministic IDs ensure the same file generates
//! consistent share URLs across devices without coordination.
//!
//! ## Example
//! ```rust,no_run
//! use wingdrive_core::ops::files::share::{ShareFileAction, ShareFileInput};
//!
//! let input = ShareFileInput { file_id: 123, recipient: "user@example.com" };
//! let output = ShareFileAction::run(input, &ctx).await?;
//! ```
````

**Function docs (`///`):**
- First line: brief one-liner
- Second paragraph: explain design rationale and why this exists
- Document error handling philosophy when relevant
- Explain non-obvious behavior and platform differences

```rust
/// Creates a share link with automatic expiration.
///
/// Share links use signed JWTs so the daemon can validate them without
/// database lookups on every request. Expiration is enforced server-side
/// to prevent timezone manipulation. Recipients without library access
/// get read-only access to the specific file only.
///
/// Returns `ShareError::PermissionDenied` if the file is private and
/// the recipient isn't a library member. The share is still created
/// but marked inactive for audit logging.
pub async fn share_file(input: ShareFileInput) -> Result<ShareFileOutput>
```

**Inline comments:**
- Delete comments that restate obvious code
- Explain WHY for decisions, not WHAT the code does
- Use one sentence when possible
- Only expand for truly non-obvious consequences

```rust
// Good: explains WHY
// Lowercase for case-insensitive search matching.
let ext = path.extension().map(|e| e.to_lowercase());

// Bad: restates code
// Extract file extension and convert to lowercase
let ext = path.extension().map(|e| e.to_lowercase());

// Good: explains consequence
// Preserve ephemeral UUIDs so tags attached during browsing survive promotion to managed location.
let uuid = ephemeral_cache.get(path).unwrap_or_else(|| Uuid::new_v4());

// Bad: verbose explanation of obvious behavior
// UUID assignment strategy:
// 1. First check if there's an ephemeral UUID
// 2. If not, generate a new one
let uuid = ephemeral_cache.get(path).unwrap_or_else(|| Uuid::new_v4());
```

**Error handling comments:**
Explain strategy and recovery, not just "log and continue".

```rust
// Good: explains recovery
// Best-effort: continue with remaining moves, stale paths cleaned up on next reindex.
Err(e) => ctx.log(format!("Failed to move: {}", e)),

// Bad: states the obvious
// Log error but continue
Err(e) => ctx.log(format!("Failed to move: {}", e)),
```

**Platform-specific comments:**
Explain consequences, not implementation blockers.

```rust
// Good: explains why and fallback
#[cfg(windows)]
pub fn get_inode(_metadata: &std::fs::Metadata) -> Option<u64> {
    // Windows file indices are unstable across reboots; fall back to path-only matching.
    None
}

// Bad: over-explains implementation details
#[cfg(windows)]
pub fn get_inode(_metadata: &std::fs::Metadata) -> Option<u64> {
    // Windows doesn't have inodes.
    // The method `file_index()` is unstable (issue #63010).
    // Returning None is safe as the field is Optional.
    None
}
```

**Never use:**
- Placeholder comments ("for now", "TODO: extract this later")
- Markdown formatting (`**bold**`, `_italic_`) in code comments
- ASCII diagrams (put those in `/docs/` if needed)
- Section divider comments (`// ========== Section ==========`)
- Comments explaining removed code during refactors

Track future work in GitHub issues, not code comments.

### Formatting

Run `cargo fmt` before committing. Tabs for indentation. No emojis.

## Logging

### Setup

Use `tracing_subscriber` in main or examples:

```rust
use tracing_subscriber::EnvFilter;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("wing_core=info"))
        )
        .init();
}
```

## Writing Style

This applies to all documentation, code comments, and design documents.

Use clear, simple language. Write short, impactful sentences. Use active voice. Focus on practical, actionable information.

Address the reader directly with "you" and "your". Support claims with data and examples when possible.

Avoid these constructions:

- Em dashes (use commas or periods)
- "Not only this, but also this"
- Metaphors and cliches
- Generalizations
- Setup language like "in conclusion"
- Unnecessary adjectives and adverbs
- Emojis, hashtags, markdown formatting in prose

Avoid these words:
comprehensive, delve, utilize, harness, realm, tapestry, unlock, revolutionary, groundbreaking, remarkable, pivotal

### Macros

Use `tracing` macros, never `println!`:

```rust
use tracing::{info, warn, error, debug};

info!("Server started on port {}", port);
debug!(file_id = %id, "Processing file");
warn!(error = %e, "Retrying operation");
error!("Failed to connect to database");
```

### Job Logging

Use `ctx.log()` in job implementations for automatic `job_id` tagging:

```rust
impl Job for MyJob {
    async fn run(&mut self, ctx: &JobContext) -> Result<()> {
        ctx.log().info("Job started");
        ctx.log().debug!(progress = %self.progress, "Processing");
        Ok(())
    }
}
```

### Log Levels

- `debug`: Detailed flow for troubleshooting
- `info`: User-relevant events (server start, job completion)
- `warn`: Recoverable issues (retry, fallback)
- `error`: Failures requiring attention

### Environment Control

Use `RUST_LOG` environment variable:

```bash
RUST_LOG=debug cargo run --bin wing
RUST_LOG=wing_core=trace cargo run
RUST_LOG=wing_core::ops=debug cargo run
```

## Testing

### Test Organization

- Unit tests: Colocated in `#[cfg(test)]` modules
- Integration tests: `tests/` directory at crate root

```rust
// src/ops/files/share/action.rs

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_share_file() {
        let input = ShareFileInput {
            file_id: 1,
            recipient: "test@example.com".to_string(),
        };

        let output = share_file(input).await.unwrap();
        assert!(!output.share_id.is_empty());
    }
}
```

### Running Tests

```bash
cargo test                    # All tests
cargo test test_share_file    # Specific test
cargo test --lib              # Library tests only
cargo test -- --nocapture     # Show output
```

## Pull request validation

Open the pull request as soon as the change is ready for review. GitHub Actions runs the full gates
and determines merge readiness. Full local CI is optional. Use `just ci-local` for a broad check
when needed, or run focused checks to answer a specific question about the change.

Rules for agents and contributors:

- Push to `origin` (`bernardopg/wingdrive`) and open pull requests there
  (`gh pr create --repo bernardopg/wingdrive`). It is the only remote.
- Pipe `just ci-local` through `tail` only after saving its exit code: `just ci-local | tail` reports
  `tail`'s status, so a failed run looks green.
- After a stacked pull request merges into its base branch, merge `origin/main` into the base.
  `scripts/ci-frontend-tests.txt` may conflict on the shared test list; keep both sides.
- When CI fails, read the failed step log. For code failures, reproduce with the smallest matching
  command, fix the cause, verify the fix and push. Rerun only the affected job for a runner, network
  or tool download failure. See [Android CI and releases](docs/core/mobile-development.mdx#ci-and-releases)
  for NDK installation errors.
- Record each resolved CI failure in the pull request with the failed job and step, a short error
  excerpt, the cause, the fix and the verification result. Add recurring failure guidance to the
  affected development guide.
- Reuse the local `target/` directory and run one Cargo command at a time.
- Follow required checks on the current PR commit through merge when asked.
- Changes limited to `.tasks/`, `docs/`, Markdown, `packages/` or the frontend skip the Rust CI job;
  `just ci-local` applies the same filter.
- Changes limited to one app's Rust crates (`apps/tauri/`, `apps/server/`, `apps/cli/`,
  `apps/mobile/modules/`) lint and test only that app. `scripts/ci-scope.sh` picks the scope and
  `scripts/ci-rust.sh` runs it, in CI and in `just ci-local`.
- A push to `main` runs only the gates its own changes need, and skips every job when it merged a pull
  request whose head has the same tree and already passed CI (`scripts/ci-changes.sh`). Keep a branch up
  to date with `main` before merging so the merge commit matches its tested tree. A nightly scheduled
  run on `main` runs every gate and refreshes the Rust cache that pull requests restore.
- CodeQL analyzes Rust (about 30 minutes) only in the nightly run, and only when `*.rs`, a
  `Cargo.toml`, `Cargo.lock` or the CodeQL config changed since the last nightly analysis; manual
  runs always include it. Pull requests upload an empty Rust result, because the code scanning rule
  needs one per language. Coverage also runs nightly, not after every merge.
- `scripts/ci-changed-files.sh` drops version files whose only change is the product version, so a
  `cargo xtask bump` pull request runs no Rust gate, Explorer smoke, Android job or Windows installer
  build. TypeScript jobs run only for TypeScript changes, the Explorer smoke only for Rust or web
  interface changes.
- GitHub sometimes loses a CodeQL upload: the job ends with "Timed out waiting for analysis to finish
  processing", or `Analyze (actions)` fails right after "Uploading results", and the PR stays
  `BLOCKED` with every check green ("1 configuration not found"). Rerun that one job
  (`gh run rerun <run> --job <job>`); nothing in the code needs to change.
- A release tag on a commit that `main`'s CI already checked reuses that run. Tag a commit on `main`
  after its CI finishes; a tag on any other commit makes the release dispatch a new CI run on the tag.
- Typecheck with `bun run typecheck` (or `just typecheck`). It runs `bun check` (Bun 1.4.3+) on
  tauri, web, interface, ts-client, ai and primitives. `bun check` reports the same errors as
  `tsc` 7 in about a third of the time. Your editor keeps using the `typescript` package for its
  language server.
- The desktop shell (`apps/tauri/src-tauri`, `wing-tauri-core`) must not depend on `wing-core`.
  Put anything it needs from the core in a small crate under `crates/`, as `wing-branding` does.
- Required checks on `main`: `Detect Rust changes`, `Repository Metadata`, `TypeScript`,
  `Rust Workspace`, `TypeScript (Windows)`, `Rust Workspace (Windows)`, `TruffleHog`,
  `Check server image`, `Check server image (arm64)` and `Explorer smoke`, plus CodeQL
  merge protection. A check skipped by its path filter counts as passed. The Windows Rust job takes
  about 25 minutes with the nightly cache and about 70 cold.
- `auto-merge.yml` turns on auto-merge for the owner's non-draft pull requests, so a pull request
  merges as soon as its required checks pass. Open it as a draft when it must wait.

## Windows

Windows builds, tests and ships installers since 3.0.0 (TAURI-016). Read
`docs/core/windows-development.mdx` before changing platform code. The traps that already cost
releases:

- Windows localizes command output. Call Win32 APIs instead of parsing `tasklist`, `ver` and the
  like, and test parsers with translated samples.
- Join stored paths with the stored path's own separator (`join_entry_path`), not `/`.
- SQLite with its default journal is very slow on Windows. Open every database through
  `crate::infra::db::connect_sqlite` (WAL, `synchronous=NORMAL`).
- `run_as_admin` exists on Linux (`pkexec`) and Windows (a UAC helper, TAURI-017). Keep it hidden
  on platforms that do not implement it in `apps/tauri/src/platform.ts`, not fail when clicked. The
  Windows helper is unsigned until REL-001.
- Without a Windows machine, check with `cargo clippy --target x86_64-pc-windows-msvc` for the
  crates that build on Linux, and let `Rust Workspace (Windows)` run the rest.

## Releases

`docs/core/releases.mdx` has the full pipeline, the asset list and both formats below. In short:

1. `cargo xtask bump <version>` updates the seven version files and `Cargo.lock`. In the same pull
   request, rename `## Unreleased` in `CHANGELOG.md` to `## X.Y.Z — YYYY-MM-DD` and run
   `python3 scripts/release/changelog.py check`. `main` only changes through pull requests.
2. After it merges and `main`'s CI finishes, tag the merge commit: `git tag -a vX.Y.Z -m "WingDrive
   X.Y.Z"` and `git push origin vX.Y.Z`. `scripts/release/version.py` rejects a tag that disagrees
   with the manifests, and `changelog.py require` one without its changelog section.
3. `release.yml` waits for CI on the tagged commit, builds and verifies every asset (AppImage,
   `.deb`, Flatpak, `PKGBUILD`/`SRCINFO`, Windows `.exe`/`.msi`/CLI `.zip`, macOS `.dmg`, Android
   `.apk`/`.aab`, server `.tar.gz`/`.tar.xz`/`.zip`), publishes the GitHub Release with the body
   `scripts/release/notes.py` writes, then the AUR packages.

Changelog rules (checked in CI): each version opens with a summary paragraph, then only the
subsections `Highlights`, `Added`, `Changed`, `Fixed`, `Performance`, `Security`, `Deprecated`,
`Removed`, `Internal`, in that order, each a list of user-facing `- ` bullets ending with the pull
request numbers. A pull request that changes behavior adds its bullet under `## Unreleased`. Pull
request titles use Conventional Commits; the release page groups them by type. A new release asset
goes into the table in `docs/core/releases.mdx`, `scripts/release/notes.py` and the website's
download page in the same pull request.

Alpha, beta and rc tags ship the Windows `.exe` only (WiX needs numeric pre-release versions) and
publish `wingdrive-nightly` on AUR. Stable tags publish `wingdrive-bin` and `wingdrive-nightly`.
`wing update` never replaces binaries; it prints the update command for the way `wing` was
installed (CLI-002).

## Website

`website/` is the wingdrive.org site: an Astro static site with English at `/` and Brazilian
Portuguese at `/pt/`. It is a standalone Bun project, not a workspace member, so it has its own
`website/bun.lock`; run `bun install` inside `website/`, never from the root for it.

```bash
cd website
bun install
bun run dev      # http://localhost:4321; copies ../CHANGELOG.md into src/data first
bun run build    # dist/
bun run assets   # rebuild images, hero sparkle points, favicons and og.png from raw-assets/
```

- Marketing copy for both languages is in `website/src/i18n/strings.ts`. Docs pages are
  `website/src/content/docs/{en,pt}/*.md` with the same file names; change both languages together.
- The download page reads the latest GitHub Release and the changelog page renders the root
  `CHANGELOG.md`, both at build time. Neither is edited by hand on the site.
- `.github/workflows/website.yml` builds pull requests and deploys `main` to Hostinger over SSH
  (rsync into `domains/wingdrive.org/public_html`). `release.yml` dispatches it
  after publishing a release. It also redeploys on pushes that touch `website/` or `CHANGELOG.md`,
  and daily, so releases reach the site with no manual step.
- Deploy credentials live only in the `website` GitHub environment (`WEBSITE_SSH_KEY`,
  `WEBSITE_SSH_KNOWN_HOSTS`, `WEBSITE_SSH_HOST`, `WEBSITE_SSH_PORT`, `WEBSITE_SSH_USER`), limited to
  `main`. The key is a dedicated deploy key on the Hostinger account. Never commit keys, hostnames
  with credentials or `.env` files under `website/`.
- Product facts on the site (platforms, shortcuts, CLI commands, roadmap) must match the code and
  `.tasks/ROADMAP.md`. Update the site in the same pull request that changes them.

## Repository Rules

`main` only changes through pull requests. Its ruleset (`.github/rulesets/main.json`) requires the CI
jobs, the TruffleHog secret scan and CodeQL merge protection, and blocks force-pushes and deletion.
`v*` tags cannot be moved or deleted. Change a rule by editing the JSON in a pull request, then run
`scripts/github-settings.sh` as an admin after it merges.

## Naming

Never name anything "Spacedrive" or with an `sd`/`sd-` prefix: crates, binaries, packages, scripts, functions, types, environment variables, or user-facing text. Use `wingdrive` or `wing`. The only exception is legally required upstream attribution. The `sd` names were removed on 2026-10-01; do not add new ones.

## Task Tracking

WingDrive uses a file-based task system in `/.tasks/` to track features, epics, and development work. All task files are version-controlled alongside the code.

Planning follows the hierarchy roadmap, milestone, epic, task, with two-week sprints. Read `.tasks/PLANNING.md` for the method and Definition of Done, `.tasks/ROADMAP.md` for milestone order, and `.tasks/sprints/` for the current sprint. Tasks set `parent` (epic), `milestone` (`M1`, `M2`, ...), and, once committed to a sprint, `sprint` (`S01`, ...).

The `wingdrive-board` MCP server (`.mcp.json`, `tools/board/`) reads and updates tasks, checklists and sprint logs; prefer it over hand edits. `just board` opens the same data as a kanban UI for the author.

Write everything under `.tasks/` in English: task files, epics, sprint goals and logs, reviews and retros, the roadmap, `PLANNING.md` and the bug log in `.tasks/testing/BUGS.md`. This holds even when the conversation with the author is in Portuguese, and it follows the [Writing Style](#writing-style) rules. Older text written in Portuguese (the closed sprints S03 to S05, parts of `BUGS.md` and of the coverage tasks) stays as it is; translate a passage when you rewrite it for another reason.

### When to Create Tasks

Create tasks for work that:

- Introduces a new feature or capability
- Refactors a significant system or module
- Fixes a bug requiring architectural changes
- Implements a whitepaper specification

Do not create tasks for:

- Routine code formatting or style fixes
- Trivial bug fixes (single line changes)
- Documentation updates to existing features
- Dependency version bumps

### Task Structure

Each task is a Markdown file: `CATEGORY-###-title-slug.md`

```yaml
---
id: CORE-042
title: "Implement file sharing API"
status: "In Progress"
assignee: "bernardopg"
priority: "High"
milestone: "M1"
sprint: "S01"
tags: ["core", "networking"]
whitepaper: "Section 4.2" # And/or design_doc: DESIGN_DOC_NAME.md
---

## Description
Brief overview of what needs to be done and why.

## Implementation Steps
- [ ] Create share action in src/ops/files/share
- [ ] Add database schema for shares table
- [ ] Implement expiration logic

## Acceptance Criteria
- Share links work across all platforms
- Expired shares return 404
- Tests cover edge cases
```

### Managing Tasks

```bash
# List your active tasks
cargo run -p task-validator -- list --assignee "yourname" --status "In Progress"

# List high priority tasks
cargo run -p task-validator -- list --priority "High" --sort-by id

# Show the current sprint board or a milestone backlog
cargo run -p task-validator -- list --sprint S01
cargo run -p task-validator -- list --milestone M1 --status "To Do"

# Validate before committing (automatic via git hook)
cargo run -p task-validator -- validate
```

### Task Lifecycle

1. Create task file in `/.tasks/` with `status: "To Do"`
2. Update status to `"In Progress"` when you start work
3. Complete implementation and tests
4. Update status to `"Done"` and commit

Full documentation: `/docs/core/task-tracking.mdx`

## Test coverage

For coverage work in any component, use the [WingDrive test coverage skill](.agents/skills/wingdrive-test-coverage/SKILL.md).
It defines measurement, diagnostics, defect records, regression validation and PR delivery.

## Debugging

### Log Files

Each job writes `logs/<job id>.log` in the folder of its library (`<data folder>/libraries/<name>.winglibrary`).

### Daemon Restart

After rebuilding, restart the daemon to use the latest code:

```bash
cargo build
cargo run --bin wing -- restart
```

### Administrator Retries (polkit)

`scripts/check-admin-retry.sh` runs `run_as_admin` through the real `pkexec` and polkit, in `/opt`,
with no one at the keyboard: a `pkttyagent` registered for the test process answers from
`WINGDRIVE_POLKIT_PASSWORD`. Never write that password to a file, a commit or a log.

### Mobile App

Never iterate with release APKs. Use the debug dev client and Metro: `just mobile-emulator`,
`just mobile-install-android`, `just dev-mobile`. Full loop in `docs/core/mobile-development.mdx`
and the agent skill `.agents/skills/wingdrive-mobile-dev/SKILL.md`.

iOS on Linux goes through x86Sim (`docs/core/mobile-development.mdx`, section "iOS"). Do not start a
macOS VM or write your own build commands for it; a macOS VM is needed only to test macOS itself.

- Simulator: `just mobile-ios-sim-core`, then `x86sim dev run apps/mobile`.
- Physical iPhone: `just mobile-ios-ipa` writes an unsigned `.ipa` to `target/ios-ipa/`. Add
  `--no-core` when no Rust changed. If a step fails, fix `scripts/mobile-ios-ipa.sh` in the same pull
  request, so the next build works for everyone.
- Published `.ipa` files come only from the `WingDrive iOS` workflow. Never release a Linux build.
- Installing on someone's iPhone replaces their app and uses their Apple ID: ask first. Do not open
  the app on the phone unless they asked for it.

### Themes and Colors

- WingDrive opens in **WingDrive Dark**, the theme of the brand. **WingDrive Light** is its light side. Do not change
  the default and do not add a second "generic" palette. The colors live in `packages/wingdrive-tokens/src/css/themes/`.
- A component takes every color from a theme token (`bg-app-box`, `text-link`, `text-accent-ink`), never from the
  Tailwind palette or a hex value. People make their own themes, and a fixed color breaks them.
  `docs/react/ui/colors.mdx` says which token to use. `fixedColors.test.ts` fails on a new fixed color.
- Draw file, folder and device art with `<ThemedIcon>` or `useThemedIcon()`, so that it follows the icon colors.
  In `apps/mobile`, use a class, or `useColors()` for a prop that takes a color. Never read a color at module level: the
  theme changes while the app runs. The phone app ships the drawings already recolored: run `bun apps/mobile/scripts/brand-icons.mjs` after a change to an icon.
- A new token needs a value in the brand themes, a label in both locales, an element in the preview of the theme editor
  and its contrast pairs in `contrast.ts`. The tests in `packages/interface/src/theme/` check all four.
- Text needs a contrast of 4.5 and symbols 3. Do not lower it again with `opacity-*` on text.

### Documentation Images

This rule is for every person and every agent, whatever tool or model it runs on. It covers each image in the README,
`docs/`, the website, the releases and the app stores:

- **The app is always in WingDrive Dark.** Another theme appears only where the text is about themes.
- **Every image carries the WingDrive frame**: the brand background, the logo and the rounded window. Never commit a bare
  screenshot. `scripts/doc-images/brand.mjs` draws the frame, and CI refuses an image that it did not write.
- **Only sample data.** Captures come from the sandbox of `scripts/doc-images/demo-server.sh`, where the user is `sam`
  and the computer is `studio`. No real name, path, account, address, drive or token may appear.
- **One size for one kind.** Take a capture at a scale of 2. The tool sets the final size.

```bash
(cd apps/web && bun run build) && cargo build --bin wing-server --bin wing-daemon --features wing-server/embed-web
just doc-images-server            # terminal 1: the interface with sample files
just doc-images                   # terminal 2: retakes all screenshots; `just doc-images grid media` for some
bun scripts/doc-images/brand.mjs add capture.png docs/public/WingName.webp            # a capture made by hand
bun scripts/doc-images/brand.mjs add phone.png website/public/img/docs/x.webp --kind phone
bun scripts/doc-images/brand.mjs add phone.png fastlane/metadata/android/en-US/images/phoneScreenshots/1.png --kind store
bun scripts/doc-images/brand.mjs svg docs/images/chart.svg   # a chart, already in brand colors
bun scripts/doc-images/brand.mjs check
```

Add a new screenshot to `SHOTS` in `scripts/doc-images/capture.mjs`, so that the next person can retake it. When a change
alters what a screenshot shows, retake it in the same pull request.

Phone captures come from an emulator started with `-read-only` after `adb shell pm clear com.wingdrive.app`, so that no
library of yours is in the picture and the emulator keeps its data.

### Checking UI Changes at Runtime

Typecheck and unit tests miss rendering bugs, so check Explorer and sidebar changes in the web UI
against an isolated daemon before calling them done. This never touches the author's daemon or
library:

```bash
(cd apps/web && bun run build)
cargo build --bin wing-server --bin wing-daemon
S=/tmp/wing-check   # any scratch folder
HOME=$S/home XDG_CONFIG_HOME=$S/home/.config ./target/debug/wing-server \
  --data-dir $S/data --instance check --host 127.0.0.1 --port 18089 --auth disabled
```

Drive `http://127.0.0.1:18089/` with a browser (Chrome DevTools MCP, isolated context). Stop the
server by PID: `pkill -f` with a pattern that matches its own command line kills your shell. The web
UI has no `homeDir`, `runAsAdmin` or service menus; those need the Tauri build.

### Frontend Pitfalls

- TanStack Table's legacy `getCoreRowModel` rebuilds only when `data` changes identity. Pass a new
  array when sub-rows change (see `ListView/useTable.tsx`).
- `bun test` resolves `./folderTree` to `FolderTree.tsx` in the same folder. Do not give two files
  names that differ only in case.
- The CSP's `connect-src` does not allow `asset:`. Fetch file bytes through
  `platform.getMediaSrc` (the loopback stream URL), as Quick Preview does.
- `useLibraryQueries` subscribes to no change events and keys queries without the `query:` prefix
  that `useNormalizedQuery` uses. Refresh its results yourself, as `useExpandedFolderEvents` does for
  expanded list rows.

### Verbose Logging

```bash
RUST_LOG=debug cargo run --bin wing-daemon
RUST_LOG=wing_core::jobs=trace cargo run
```

## Documentation Locations

- Core architecture: `/docs/core/` (start with `architecture.mdx`)
- Design docs and RFCs: `/docs/core/design/`
- Application docs: `/docs/`
- Releases: `/docs/core/releases.mdx`
- Windows: `/docs/core/windows-development.mdx`
- Mobile: `/docs/core/mobile-development.mdx`
- Task tracking: `/docs/core/task-tracking.mdx`


<!-- headroom:memory-instructions -->
## Memory

Use the `headroom_memory` MCP server for persistent cross-session knowledge.

**Before** answering questions about prior decisions, conventions, project context,
architecture, user preferences, org info, codenames, debugging history, or anything
from past sessions — call `memory_search` first.

**After** making durable decisions, discovering conventions, or learning important
facts — call `memory_save` to persist them for future sessions.

Memory is your first source of truth for anything not visible in the current conversation.
