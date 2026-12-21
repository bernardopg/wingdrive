# Coverage inventory on December 21, 2026

[Run 50811992818](https://github.com/bernardopg/wingdrive/actions/runs/50811992818)
measured 8e837a8369c4cd4e228dffa6695596908c49a369 on Ubuntu 24.04.
Both collectors succeeded. The coverage floors job failed. Replaying the
two original LCOV artifacts after replacing the runner checkout prefix
reproduced all nine published components, including their denominators.

| Component | Published covered / measured | Local replay with updated Bun suite |
|---|---:|---:|
| Core | 70,104 / 88,824 | 70,104 / 88,824 |
| Desktop | 6,771 / 7,601 | 6,771 / 7,601 |
| CLI | 7,069 / 7,696 | 7,069 / 7,696 |
| Interface | 31,285 / 46,128 | 31,292 / 46,128 |

The second column of results combines the same Linux Rust artifact with
a local Linux Bun 1.4.5 run. It does not measure new Rust execution or
native macOS and Windows code. The interface difference was seven lines.
No change to a floor or exclusion contributed to the difference.

Run `scripts/coverage-frontend.sh` on the branch. It invokes each of the
161 shared test files separately and runs the mobile suite. The four
added suites cover overflow, thumbnails, path width and physical paths.
Together they passed 12 tests. Across all suites, 1,305 passed and the
private Wingbot test skipped. The 19 error messages came from failure
fixtures for jobs, filesystem access, indexing, validation, service
management and permissions. No test failed. QuickPreview also logged five stylesheet load errors in
Happy DOM and the sort preference fixture logged one unavailable storage
message. These are test environment limits. The separate SQLCipher
integration suite now runs in the Linux filesystem group.

Run `python3 -m unittest discover -s scripts/tests -v` for the collector
and floor tests. The report step accepted both original collectors with
their manifests, rejected a wrong revision and a missing artifact, and
labeled a simulated failed collector as partial. A percentage failure
remains visible. The replay rejected desktop at 89.0804%, CLI at
91.8529% and 4,819 of 6,605 changed lines against 80% since 0e53362f8.

The inventory identified 366 Rust paths without an LLVM record, 46
estimated frontend files, and 41 measured files with zero hits. Six
TypeScript integration suites use the daemon bridge. Two board tests
have their own runner. See [coverage scope](../../COVERAGE.md) before
interpreting absences. The following rankings use the original artifacts.

## Core: daemon, operations, sync

| File | Covered / measured | Missed |
|---|---:|---:|
| `core/src/service/sync/peer.rs` | 1464 / 1952 | 488 |
| `core/src/volume/manager.rs` | 919 / 1404 | 485 |
| `core/src/service/network/core/mod.rs` | 832 / 1302 | 470 |
| `core/src/service/network/protocol/file_transfer.rs` | 566 / 1013 | 447 |
| `core/src/infra/job/manager.rs` | 1389 / 1775 | 386 |
| `core/src/ops/search/query.rs` | 890 / 1255 | 365 |
| `core/src/library/manager.rs` | 1044 / 1348 | 304 |
| `core/src/service/network/protocol/pairing/mod.rs` | 1197 / 1500 | 303 |
| `core/src/service/sync/backfill.rs` | 845 / 1140 | 295 |
| `core/src/service/file_sync/mod.rs` | 90 / 348 | 258 |
| `core/src/infra/extension/host_functions.rs` | 49 / 265 | 216 |
| `core/src/ops/media/thumbnail/job.rs` | 347 / 553 | 206 |
| `core/src/service/sidecar_manager.rs` | 348 / 541 | 193 |
| `core/src/library/mod.rs` | 687 / 879 | 192 |
| `core/src/bin/generate_typescript_types.rs` | 0 / 191 | 191 |
| `core/src/bin/generate_swift_types.rs` | 0 / 183 | 183 |
| `core/src/ops/indexing/database_storage.rs` | 577 / 752 | 175 |
| `core/src/service/network/core/event_loop.rs` | 454 / 629 | 175 |
| `core/src/service/file_sharing.rs` | 98 / 269 | 171 |
| `core/src/ops/files/copy/strategy.rs` | 762 / 932 | 170 |

## Desktop: Tauri shell and its crates

| File | Covered / measured | Missed |
|---|---:|---:|
| `apps/tauri/src-tauri/src/main.rs` | 1374 / 1624 | 250 |
| `apps/tauri/src-tauri/src/nearby.rs` | 16 / 162 | 146 |
| `apps/tauri/src-tauri/src/appearance.rs` | 125 / 183 | 58 |
| `apps/tauri/src-tauri/src/windows.rs` | 493 / 539 | 46 |
| `apps/tauri/src-tauri/src/file_drag.rs` | 51 / 83 | 32 |
| `apps/tauri/src/stubs/wingbot-api-client.ts` | 36 / 68 | 32 |
| `apps/tauri/src-tauri/src/server.rs` | 413 / 438 | 25 |
| `apps/tauri/src-tauri/src/terminal.rs` | 276 / 300 | 24 |
| `apps/tauri/src-tauri/src/background.rs` | 251 / 273 | 22 |
| `apps/tauri/src-tauri/src/notifications.rs` | 349 / 367 | 18 |
| `apps/tauri/src-tauri/src/file_chooser.rs` | 214 / 230 | 16 |
| `apps/tauri/crates/file-opening-linux/src/mime_apps.rs` | 245 / 260 | 15 |
| `apps/tauri/src-tauri/src/gvfs.rs` | 215 / 227 | 12 |
| `apps/tauri/src-tauri/src/files.rs` | 162 / 173 | 11 |
| `apps/tauri/src-tauri/src/keybinds.rs` | 39 / 50 | 11 |
| `apps/tauri/src-tauri/src/scheduled_task.rs` | 47 / 58 | 11 |
| `apps/tauri/crates/file-opening-linux/src/lib.rs` | 108 / 117 | 9 |
| `apps/tauri/src-tauri/src/drag/mod.rs` | 99 / 108 | 9 |
| `apps/tauri/src-tauri/src/file_opening.rs` | 82 / 90 | 8 |
| `apps/tauri/crates/file-opening-linux/src/service_menus.rs` | 163 / 170 | 7 |

## CLI (`wing`)

| File | Covered / measured | Missed |
|---|---:|---:|
| `apps/cli/src/domains/network/nearby.rs` | 10 / 225 | 215 |
| `apps/cli/src/domains/cloud/setup.rs` | 247 / 286 | 39 |
| `apps/cli/src/domains/search/mod.rs` | 46 / 84 | 38 |
| `apps/cli/src/domains/events/mod.rs` | 154 / 187 | 33 |
| `apps/cli/src/domains/sync/mirror.rs` | 0 / 29 | 29 |
| `apps/cli/src/main.rs` | 530 / 557 | 27 |
| `apps/cli/src/domains/adapters/mod.rs` | 211 / 237 | 26 |
| `apps/cli/src/domains/daemon/mod.rs` | 183 / 208 | 25 |
| `apps/cli/src/domains/integrations/mod.rs` | 355 / 376 | 21 |
| `apps/cli/src/util/confirm.rs` | 107 / 125 | 18 |
| `apps/cli/src/domains/library/mod.rs` | 317 / 329 | 12 |
| `apps/cli/src/domains/network/mod.rs` | 236 / 247 | 11 |
| `apps/cli/src/domains/index/mod.rs` | 317 / 327 | 10 |
| `apps/cli/src/domains/tag/mod.rs` | 82 / 92 | 10 |
| `apps/cli/src/domains/adapter/mod.rs` | 278 / 287 | 9 |
| `apps/cli/src/domains/job/mod.rs` | 296 / 305 | 9 |
| `apps/cli/src/domains/file/mod.rs` | 263 / 271 | 8 |
| `apps/cli/src/domains/logs/mod.rs` | 202 / 210 | 8 |
| `apps/cli/src/domains/sync/mod.rs` | 503 / 511 | 8 |
| `apps/cli/src/domains/update/mod.rs` | 131 / 139 | 8 |
