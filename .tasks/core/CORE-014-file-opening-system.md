---
id: CORE-014
title: Cross-Platform File Opening Backend
status: Done
assignee: bernardopg
priority: High
tags: [core, platform, file-operations]
whitepaper: DESIGN-open-with.md
last_updated: 2026-12-08
related_tasks: [EXPL-004, DESK-004]
milestone: M3
sprint: S06
---

## Description

Implement the backend infrastructure for opening files with default and specific applications across macOS, Windows, and Linux. This ports v1's sophisticated platform-specific implementation to v2's architecture.

## Implementation Notes

Create platform-specific crates following v1's proven architecture:
- `apps/tauri/crates/file-opening/` - Shared types and traits
- `apps/tauri/crates/file-opening-macos/` - Swift via FFI using NSWorkspace APIs
- `apps/tauri/crates/file-opening-windows/` - COM Shell APIs (SHAssocEnumHandlers)
- `apps/tauri/crates/file-opening-linux/` - GTK/GIO with content type detection

Each platform implementation must:
1. Query OS for applications that can open a file
2. Return intersection of compatible apps for multi-file selection
3. Open file with default application
4. Open file(s) with specific application

See `DESIGN-open-with.md` for complete architecture details.

## Acceptance Criteria

Audit 2026-10-08: the code for all three platforms exists. macOS and Windows boxes stay open because
they can only be verified on those systems; the code locations are listed so the check is quick there.

- [x] Shared `file-opening` crate with `FileOpener` trait and types
      (`apps/tauri/crates/file-opening/src/lib.rs:7` `OpenWithApp`, `:30` `OpenResult`, `:39` `FileOpener`;
      types live in `lib.rs`, no separate `types.rs`)
- [x] macOS implementation using Swift FFI + NSWorkspace
      (checked on macOS 26.7.3, Intel, in the TAURI-012 round on 2026-12-08, with unit tests that ran
      in the same VM)
  - [x] Query apps using `urlsForApplications(toOpen:)` API (code: `file-opening-macos/src-swift/FileOpening.swift:101`)
  - [x] Filter to `/Applications/` directory (code: `FileOpening.swift:115`, also `/System/Applications` and `~/Applications`)
  - [x] Open with default via NSWorkspace (code: `FileOpening.swift:159`)
  - [x] Open with specific app by bundle ID (code: `FileOpening.swift:168`, `:183` for several files)
- [x] Windows implementation using COM Shell APIs (needs Windows to verify)
      (checked by hand on Windows 11 in the TAURI-012 round on 3.11.0, 2026-12-02: "Open with" lists
      "Notepad (default)" and opens the file in it)
  - [x] Query apps using `SHAssocEnumHandlers` (code: `file-opening-windows/src/lib.rs:132`)
        (code now at `file-opening-windows/src/lib.rs:56`)
  - [x] Thread-local COM initialization (code: `file-opening-windows/src/lib.rs:16`)
        (code now at `file-opening-windows/src/lib.rs:19`)
  - [x] Open with default via ShellExecute (code: `file-opening-windows/src/lib.rs:53`)
        (code now at `file-opening-windows/src/lib.rs:170`, `:177`)
  - [x] Open with specific app via IAssocHandler (code: `file-opening-windows/src/lib.rs:83`, `:116`)
        (code now at `file-opening-windows/src/lib.rs:189`, `:223`)
- [x] Linux implementation (done with the XDG specifications directly instead of GTK/GIO, see DESK-004)
  - [x] Content type detection: shared-mime-info globs first like GIO, then content sniffing through
        `xdg-mime query filetype` / `file --mime-type` (`file-opening-linux/src/mime_apps.rs:196`, `:223`, `:216`)
  - [x] Query apps from desktop entries + `mimeapps.list` defaults/added/removed associations with MIME subclass
        lineage, the data `AppInfo::recommended_for_type` reads (`mime_apps.rs:90`, `:144`, `:336`)
  - [x] Open with default via `xdg-open` with a clean host environment (`file-opening-linux/src/host_env.rs:59`)
  - [x] Open with specific app by desktop entry ID, Exec field codes expanded without a shell
        (`file-opening-linux/src/lib.rs:62`, `desktop_entry.rs:185`)
- [x] Tauri commands registered (`apps/tauri/src-tauri/src/main.rs:2433-2437`):
  - [x] `get_apps_for_paths(paths)` - returns Vec<OpenWithApp> (`apps/tauri/src-tauri/src/file_opening.rs:42`)
  - [x] `open_path_default(path)` - returns OpenResult (`file_opening.rs:56`)
  - [x] `open_path_with_app(path, app_id)` - returns OpenResult (`file_opening.rs:67`)
  - [x] `open_paths_with_app(paths, app_id)` - returns Vec<OpenResult> (`file_opening.rs:79`)
- [x] Intersection logic for multi-file selections works correctly (`file-opening/src/lib.rs:47`; unit test
      `intersection_keeps_first_files_order_and_shared_apps_only` at `:132`)
- [x] Error handling returns proper OpenResult variants (Linux: `FileNotFound` `file-opening-linux/src/lib.rs:44`,
      `:68`; `AppNotFound` `:74`; `PlatformError` `:51`, `:82`; the UI toasts each variant in
      `packages/interface/src/hooks/useOpenWith.ts` `handleOpenResult`. Linux never reports `PermissionDenied`:
      an unreadable file surfaces as the app's own error)
- [x] All commands are async and non-blocking (`file_opening.rs:33` runs every opener call on the blocking pool)

## Interface (2026-10-08)

- Double-click opens through the default handler in every view (`useOpenFile`, e.g.
  `packages/interface/src/routes/explorer/views/GridView/FileCard.tsx:61`).
- Enter opens the selection on Linux and Windows, Cmd+Down on macOS (`explorer.openSelection` in
  `packages/interface/src/util/keybinds/registry.ts:21`); Cmd/Ctrl+O and the context menu's Open now open
  every selected file (`useOpenFiles` in `packages/interface/src/routes/explorer/hooks/useOpenFile.ts`), up to
  20 at once, skipping folders when files are selected too.
- Open With / Always Open With show app icons on Linux (`file-opening-linux/src/icon_theme.rs`), in the native
  menu through `IconMenuItem` (`apps/tauri/src/contextMenu.ts`) and in the web menu.

## Implementation Files

To be created:
- `apps/tauri/crates/file-opening/src/lib.rs`
- `apps/tauri/crates/file-opening/src/types.rs`
- `apps/tauri/crates/file-opening-macos/src/lib.rs`
- `apps/tauri/crates/file-opening-macos/src-swift/FileOpening.swift`
- `apps/tauri/crates/file-opening-windows/src/lib.rs`
- `apps/tauri/crates/file-opening-linux/src/lib.rs`
- `apps/tauri/src-tauri/src/commands/file_opening.rs`

To be modified:
- `apps/tauri/src-tauri/src/main.rs` (register commands and service)
- `apps/tauri/src-tauri/Cargo.toml` (add dependencies)

## Reference Implementation

v1 implementation can be found at:
- `~/Projects/wingdrive_v1/apps/desktop/src-tauri/src/file.rs`
- `~/Projects/wingdrive_v1/apps/desktop/crates/macos/src-swift/files.swift`
- `~/Projects/wingdrive_v1/apps/desktop/crates/windows/src/lib.rs`
- `~/Projects/wingdrive_v1/apps/desktop/crates/linux/src/app_info.rs`

## Testing

- Unit tests for intersection logic
- Platform-specific tests with mock file system
- Manual testing on macOS, Windows, Linux
- Test edge cases: no apps available, permission denied, file not found

## WingDrive triage (2026-10-16)

Linux is covered by DESK-004. The macOS and Windows backends need real machines, so this task
moves to M3 and runs with the TAURI-012 matrix in S05.

2026-11-05: `file-opening-windows` builds, passes clippy and runs its tests on the Windows CI
runner, and ships in the `v3.0.0` installers. The Windows boxes above still need a check by hand
on a real machine, listed in TAURI-012.

2026-11-17 (#421): the Windows backend shows each app's display name (`GetUIName`) instead of its
program path, marks the default program from `AssocQueryStringW` and lists it first, frees the
strings the shell allocates, and reports a missing file before invoking a handler. New tests list
the handlers of the Windows CI runner without starting a program. The boxes above stay open until
the TAURI-012 check on a real machine.

2026-12-08: macOS checked on the macbox VM (macOS 26.7.3, Intel). Unit tests in
`file-opening-macos` found two gaps, both fixed: no app was marked as the default, and a missing
file came back as a generic platform error. The backend now marks the app Launch Services uses
(`urlForApplication(toOpen:)`), lists it first and the others by name, lists each bundle ID once,
and reports `FileNotFound` before opening. In the app, "Open With" on a `.txt` lists
"TextEdit (default)", Notes, Script Editor and Xcode; choosing TextEdit opens the file, three
selected files open in three TextEdit windows, and a double click opens TextEdit.

