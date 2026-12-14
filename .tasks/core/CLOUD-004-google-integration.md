---
id: CLOUD-004
title: "Validate the complete Google workspace flow"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S16
tags: [cloud, integrations, google-drive, google-photos, oauth, sync, partial]
last_updated: 2026-12-14
related_tasks: [CLOUD-003, FILE-003, INTG-000, INTG-001, INTG-002, INTG-003, INTG-004, INTG-005]
whitepaper: Section 4.10
depends_on: [INTG-004]
---

## Outcome

Inventory the existing Drive, Photos and folder sync surfaces. Separate bundled-client readiness from each feature result.

Prerequisites: [INTG-004](../core/INTG-004-end-to-end-validation-with-real-google-on-every-platform.md).

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Link evidence for login, selective sync, offline recovery and disconnect on each supported client. Document restricted scopes and account limitations.

## Engineering notes and existing criteria

## Description

First integration with a third-party cloud: connect several Google accounts
per library through the browser, mount each Google Drive as a cloud volume,
copy, move, rename, edit and sync files with it, and upload to and import
from Google Photos. Requested by the author on 2026-11-12. Design and
behavior are documented in `docs/core/integrations.mdx`.

## Implementation Steps

1. OAuth for installed apps with PKCE and a loopback redirect; encrypted
   account storage per library; shared access tokens with retries.
2. `GoogleDriveBackend`: path addressing over Drive IDs, Google Docs export,
   resumable uploads, ranged downloads, rename, copy, trash, quota.
3. Copy, move and rename jobs between local and cloud volumes (FILE-003);
   live cloud folder listing; create folder and trash on cloud volumes.
4. Cloud sync pairs (two-way, upload, download) with manifest, conflict
   copies, trash on deletion and a scheduler.
5. Local editing of cloud files with upload on save and conflict copies.
6. Google Photos upload into app albums and picker import.
7. Settings > Integrations, Explorer actions, Add Storage sign-in,
   `wing integrations`, docs and tests.

## Acceptance Criteria

- [x] Two Google accounts connect to one library through the browser and each gets its own Drive volume and sidebar location.
- [x] Drive folders list in the Explorer, including duplicate names and Google Docs.
- [x] Files and folders upload, download, copy, move and rename between local folders and Drive.
- [x] A Drive file opens in a local app and saved edits upload back; a remote change yields a conflict copy.
- [x] A local folder syncs with a Drive folder in all three modes, on demand and on an interval.
- [x] Photos upload to Google Photos into an album, and picked photos download at original quality.
- [x] Disconnecting revokes the grant and removes only that account's Drive.
- [x] The Drive volume survives a daemon restart and the volume monitor's refresh.
- [x] Integration test against a fake Google (`core/tests/google_integration_test.rs`) and runtime check on an isolated `wing-server`.
- [x] Sign-in and one round trip against real Google with a WingDrive OAuth client (2026-11-13 from a debug build; 2026-11-28 from the packaged 3.8.2 build, see INTG-004).
- [x] Checked in the packaged desktop app (Windows 11, 3.13.1, 2026-12-08; see INTG-004).

## Next

Pending work to make Google work for any user with just a sign-in is tracked under the epic
INTG-000 and planned in sprint S06:

- INTG-001: WingDrive Google Cloud project and OAuth client bundled in release builds.
- INTG-002: privacy policy, terms and Limited Use disclosure on wingdrive.org.
- INTG-003: Google OAuth verification (restricted `drive` scope needs a yearly CASA assessment).
- INTG-004: end-to-end validation with real Google on every platform and package.
- INTG-005: reconnect flow for revoked or expired accounts.
- INTG-006 to INTG-009 (backlog): remote wing-server and mobile sign-in, shared drives,
  Drive change feed and search, Photos albums and progress.

This task closes when INTG-001 to INTG-004 are Done.

## Log

- 2026-11-12: implemented on `feat/google-integration`. Runtime check on an
  isolated `wing-server` with a fake Google found two bugs, both fixed: the
  volume monitor removed cloud volumes 30 s after startup, and
  `locations.list` turned cloud locations into local paths.
- 2026-11-12: Explorer completed for Drive (Quick Look through a preview cache, Open in Browser,
  New File and templates in Drive, upload by drop and Upload Files Here, Copy To downloads, Column
  view and drag and drop for cloud folders, Drive volume opens the cloud root). Runtime check on an
  isolated `wing-server` found that deleting in a cloud folder did nothing; fixed in the delete
  strategy router.
- 2026-11-28: real Google round trip from the packaged `wingdrive-bin` 3.8.2 (isolated CLI
  instance, bundled client): connect, account listed, Drive mounted and listed, Photos albums
  listed, Drive Picker opened, disconnect revoked the grant. Details in INTG-004. The desktop app UI
  of a package was not driven in this round, so "Checked in the packaged desktop app" stays open.
  INTG-002 and INTG-003 are Done; INTG-001 and INTG-004 remain.
- 2026-12-08: checked in the packaged desktop app. On Windows 11 with the 3.13.1 installer, the
  Google Drive location opened in the Explorer of the desktop app, listed the Drive root (two
  folders, two Google Docs with the same name, an image) and navigated into folders. The rest of
  the INTG-004 matrix ran the same day on Linux and Windows; it found CORE-029 (transfers fail
  on a dropped connection) and DESK-100 (cloud folders show "0 files" while loading). The task
  stays open until INTG-001 and INTG-004 are Done.
