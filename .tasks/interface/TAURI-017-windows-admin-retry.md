---
id: TAURI-017
title: "Verify elevated retries on Windows"
status: To Do
assignee: bernardopg
parent: TAURI-000
priority: Medium
milestone: M3
sprint: S12
tags: [tauri, windows, permissions, file-operations, partial, blocked]
related_tasks: [DESK-033, TAURI-016]
last_updated: 2026-12-22
whitepaper: Section 6.4
depends_on: [REL-002]
---

## Outcome

Use the existing UAC helper for a denied operation. Bind the retry to the original source and destination.

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Record success and cancellation from a standard Windows account. A changed destination requires new consent. Verify a single final copy and no persistent elevation.

## Engineering notes and existing criteria

## Description

On Linux, an operation that fails for lack of permission offers "Retry as administrator", which
runs the copy, move, rename or delete through `pkexec` and coreutils (DESK-033). Windows has no
such path: since TAURI-016 the action is hidden off Linux, because it only failed there.

Windows needs its own design. There is no coreutils, and a UAC prompt elevates a whole process.
Building an elevated `cmd` or PowerShell command line from file paths would let a crafted name run
code as administrator, so paths must never pass through a shell.

## Implementation Steps

- [x] Pick the elevated helper: a small `wing-elevate.exe` started with `ShellExecuteExW`
      and the `runas` verb, which reads its operations from a file, not from its command line
- [x] Support the same operations as DESK-033: copy, move, rename, delete, create folder
- [x] Report each operation's result back to the app, so a partial failure is shown per file
- [x] Offer the action on Windows in `apps/tauri/src/platform.ts` and the Explorer error toasts

## Acceptance Criteria

- [x] Copying into `C:\Program Files\<folder>` without rights shows "Retry as administrator", raises
      one UAC prompt and completes the copy
- [x] Declining the UAC prompt leaves the files untouched and shows a cancelled state, not an error
- [x] A file name with `&`, `|`, `"`, `%` or `^` is handled as data: test it in the helper's unit tests
- [ ] The helper is signed with the release's Authenticode certificate (REL-002)

## Notes

Created on 2026-11-05 from the open list of TAURI-016. It waits for REL-001: an unsigned
elevated helper shows an "unknown publisher" UAC prompt, which users should not learn to accept.

## Progress (2026-11-23)

### What was done

- Added `crates/wing-elevate`: protocol types (`AdminOperation`, `AdminRequest`, `AdminResponse`,
  `AdminStatus`, `AdminItemFailure`), validation, file-operation execution, and request/response
  file helpers. The `wing-elevate` binary reads `--request <file> --response <file>` and never takes
  operations from the command line.
- Updated Tauri admin command (`apps/tauri/src-tauri/src/admin.rs`) to return `AdminRunOutcome`
  (`completed | cancelled | partial`). Linux keeps the pkexec path and now maps dismissal to
  `cancelled`. Windows launches `wing-elevate` with `ShellExecuteExW`/`runas`, waits for exit, reads
  the response file, and maps UAC cancellation to `cancelled`.
- Exposed `runAsAdmin` on Windows in `apps/tauri/src/platform.ts`; updated `PlatformContext` types
  and `useAdminRetry` to handle cancelled/partial outcomes. Added i18n keys for cancelled/partial in
  `en` and `pt` common locales.
- Wired build/packaging: added wing-elevate to `build-daemon.ts`, `dev-with-daemon.ts`,
  `apps/tauri/src-tauri/build.rs` sidecar staging, and `tauri.conf.json` `externalBin`.
- Updated docs/AGENTS to reflect Linux+Windows admin retry (Windows helper unsigned until REL-001).

### Evidence

- `cargo test -p wing-elevate` (Linux): 5 passed, 0 failed. Includes special-character names
  (`& | " % ^`), request/response round trip, skip-existing transfer, partial failure reporting,
  and validation refusals.
- `cargo test -p wingdrive --bin WingDrive admin` (Linux): **not completed** in this environment;
  cargo failed with `Disk quota exceeded` while compiling dependencies (not a code failure). Linux
  admin tests were updated for `AdminRunOutcome` and should be validated in CI/local with disk space.
- PR: https://github.com/bernardopg/wingdrive/pull/489

### Remaining / not verified

- Windows UAC flow not manually verified in this Linux environment (no Windows machine/session).
- Authenticode signing not done; tracked by REL-001.
- Full Windows CI/build validation depends on GitHub Windows runners.

## Realignment (2026-11-23)

- PR #489 merged with Windows UAC helper scaffolding and frontend wiring. Windows runtime verification, Authenticode signing (REL-001), and ACs requiring a real Windows machine remain open. Kept In Progress.

## Progress (2026-12-02, Windows 11 virtual machine)

With UAC on (`EnableLUA=1`), `wing-elevate.exe` raises one prompt, which names an unknown publisher
until REL-001 signs it. Run through the backend, declining ends as cancelled with the files
untouched, and accepting completes a copy and a delete in a protected folder. The installed 3.11.0
never offered the action: a copy into `C:\Program Files` failed with "Access is denied. (os error
5)", which `isPermissionError` did not know. #646 fixes that. The two acceptance criteria above
stay open until the button is checked in an installer built from `main`.

## Native readiness review on 2026-12-21

The 3.16.1 installer binaries on Windows 11 offered Retry as administrator after error 5. Cancellation left the destination empty. Accepting a new prompt produced one matching file. No helper remained. The filtered administrator account does not establish standard-account behavior. The updated dialog test checks cancellation and repeat consent. See docs/ci/desktop-audit.md for the remaining installer and signing checks.

## Standard account evidence on 2026-12-21

See [the Windows run](../../docs/ci/desktop-audit.md#standard-account-retry-on-windows-11-2026-12-21).
The standard account exercised native credential dismissal and fresh
consent for a changed destination. The dialog regression checked the
cancelled state separately. The 3.16.1 helper is unsigned. Both installer
smokes now require the helper, run it and verify the publisher when
Authenticode is enabled. REL-002 still needs a signed release.

## Planning review, 2026-12-22

Moved from S11 to S12. The Authenticode check needs REL-002, now recorded as a prerequisite.
