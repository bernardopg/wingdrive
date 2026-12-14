---
id: INTG-004
title: "Validate Google authorization and file access per platform"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: High
milestone: M8
sprint: S16
tags: [integrations, google, testing, linux, windows, macos, partial]
last_updated: 2026-12-14
related_tasks: [CLOUD-004, TAURI-012]
whitepaper: Section 4.10
depends_on: [INTG-001]
---

## Outcome

Use an authorized test account and isolated folder for each claimed client. Keep provider approval separate from implementation.

Prerequisites: [INTG-001](../core/INTG-001-google-cloud-project-and-oauth-client-bundled-in-release-bui.md).

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Record a read, reversible write where permitted, token refresh, revocation and reconnect. Explicitly mark clients lacking real account evidence.

## Engineering notes and existing criteria

## Description

CLOUD-004 was verified against a fake Google (`core/tests/google_integration_test.rs`) and an isolated `wing-server`. It has never talked to Google itself or run in a packaged app.

## Implementation Steps

1. With the INTG-001 client, sign in from the Linux packages (deb, AUR, AppImage), Windows (`.exe`) and the `wing-server` web UI; macOS when TAURI-012 has a machine.
2. Check the loopback redirect through the desktop firewall on Windows and inside the Flatpak sandbox.
3. Run the matrix: two accounts, Drive browse with duplicates and Google Docs, upload and download over 1 GB with a dropped connection, rename and move, trash, local editing with a conflict, two-way sync with deletions, Photos upload to an album, picker import, disconnect.
4. Revoke access from https://myaccount.google.com/permissions and confirm WingDrive asks to reconnect (INTG-005).
5. Record results in the task log and file bugs as DESK/INTG tasks.

## Log

- 2026-11-13: first real round trip. The author connected their Google account from the desktop
  app of branch `feat/integrations-connection-modes` (debug build, Linux, isolated instance) with
  the bundled INTG-001 client in the "Google account" mode. The rest of the matrix is pending.
- 2026-11-22 (DEV-008): moved to `To Do` during S05 board cleanup. Blocked on third-party/external
  access: real Google validation on Windows/macOS packages and remaining matrix need external
  accounts/machines; not actively in progress.
- 2026-11-28: second round trip, Linux, packaged `wingdrive-bin` 3.8.2 (AUR, `/opt/wingdrive`),
  isolated instance (`--data-dir` on disk, `--instance gtest`, not the author's daemon), bundled
  client (`google-client show` reports `Bundled`), author's Google account.
  - `integrations connect google --no-browser`, consent in Chrome: account chooser and consent
    screen show "WingDrive" with the privacy and terms links and no unverified-app warning.
    Scopes requested: `openid email profile drive.file photoslibrary.appendonly
    photoslibrary.readonly.appcreateddata photospicker.mediaitems.readonly`.
  - `integrations list`: one Google account, services Drive (`app_files`) and Photos, sign-in
    "WingDrive app", `drive_picker: true`, `needs_reconnect: false`.
  - Drive mounted on connect; `file list gdrive://<account>/` listed the root (1 item, the files
    granted to WingDrive).
  - `integrations photos albums`: call succeeded, 0 albums created by WingDrive in this account.
  - Drive Picker (`integrations.google.drive.picker.start`) with a Picker-only API key restricted to
    the referrer `http://127.0.0.1/*`: the Picker loaded on the loopback page and listed Drive;
    cancelled, status `cancelled`.
  - `integrations remove --yes` revoked the grant: WingDrive no longer appears in the account's
    third-party connections. Instance stopped and its data deleted. No key or client secret in the
    daemon log.
- 2026-12-08: full matrix on Linux and Windows with 3.13.1 and WingDrive's bundled client.
  - Linux: `wingdrive-bin` 3.13.1 (AUR, `/usr/bin/wing`), isolated instance `gtest`, CLI.
  - Windows: Windows 11 VM, `WingDrive-3.13.1-x64-setup.exe` installed with `/S` (exit code 2,
    files and app in place, app relaunched), CLI `wing.exe` against the app's daemon, desktop app
    UI driven through WebView2 DevTools. The sign-in redirect reached the VM's loopback listener
    through an SSH tunnel from the host browser.
  - Two accounts: the author's main account and a second personal account, each with its own
    Drive volume. The account chooser and consent screen show "WingDrive" with the privacy and
    terms links. One account asked for a phone confirmation, a Google account policy.
  - Drive browse with duplicates and Google Docs: two Docs named "Documento sem título", granted
    through the Drive Picker (started over RPC, two sessions because each click replaces the
    selection), list as `Documento sem título.docx` and `Documento sem título (2).docx`. A
    download is a valid Word file. The same listing appears on Windows.
  - Large transfer: 1.1 GB up and down on Linux, with the daemon killed in the middle of each.
    Both jobs came back `Paused`, finished after `wing job resume`, and the SHA-256 matched.
    1 GiB up and down on Windows, SHA-256 equal. With the VM network disabled for 40 s during the
    upload, the job failed at once and could not be resumed (CORE-029).
  - Rename (accents included), move between Drive folders (a copy and delete, so the modified time
    changes), trash: Linux and Windows.
  - Two-way sync with `--propagate-deletes`: local add, remote add, remote overwrite against a
    local edit (both sides keep `conflito (conflict copy <time>).txt`), local delete and remote
    delete propagated. Linux and Windows.
  - Photos: two images uploaded to a new album "WingDrive INTG-004" from Linux, one more into the
    same album from Windows; the Photos picker downloaded the two selected images to a local
    folder.
  - Revoking WingDrive from https://myaccount.google.com/connections: the next listing failed with
    "Google account access was revoked or expired; reconnect the account" and the account showed
    `needs_reconnect: true`. Connecting again set it back to `false` and the Drive files WingDrive
    had used were visible again.
  - Disconnect with `integrations remove --yes` revoked the grant. The grant is per client and
    user, so disconnecting on Windows also cut the Linux instance off.
  - Desktop app (Windows, packaged 3.13.1): the Google Drive location opened in the Explorer and
    folders navigated. It showed "0 files" until the listing arrived (DESK-100).
  - Not covered: the deb, AppImage and Flatpak packages (same binaries as the AUR package), the
    `wing-server` web UI, Windows Firewall prompts (loopback needs none), macOS.
  - Test folders were moved to the Drive trash. The three test images stay in Google Photos,
    because the Photos API cannot delete them.

## Acceptance Criteria

- [ ] Every step of the matrix passes on Linux and Windows packages. Open on 2026-12-08: a dropped
      connection fails the transfer (CORE-029).
- [x] Results recorded with versions and dates.

## Sprint (2026-12-02)

Carried over from S05, which ended on 2026-11-25, to S06.
