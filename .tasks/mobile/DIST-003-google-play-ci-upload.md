---
id: DIST-003
title: "Google Play: upload the AAB to the internal track from the release workflow"
status: In Progress
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M5
sprint: S10
tags: [android, google-play, ci, release]
related_tasks: [DIST-001, MOB-009]
last_updated: 2026-11-28
---

## Description

`.github/workflows/mobile.yml` already builds a signed AAB on tags. Add a step that uploads it
to Play so a release needs no manual upload. Production promotion stays a manual click.

## Implementation Steps

- [x] Create a Google Cloud service account with the Play Developer API and grant it release rights in Play Console
- [x] Store its JSON key as the secret `PLAY_SERVICE_ACCOUNT_JSON`
- [x] In `mobile.yml`, upload the AAB and the release notes (Fastlane changelog for the versionCode) to the internal track on stable tags; alpha, beta and rc tags go to the closed track
- [x] Skip the step with a warning when the secret is missing, like the keystore step
- [x] Document the step in `docs/core/releases.mdx`

## Acceptance Criteria

- [ ] A stable tag puts its AAB on the internal track with release notes
- [ ] A run without the secret still finishes and warns

## Progress

- 2026-11-28: service account `play-publisher@wingdrive-514618.iam.gserviceaccount.com` with the
  Play Developer API enabled; its key is in `PLAY_SERVICE_ACCOUNT_JSON`, Bitwarden and the
  maintainer's `~/.config/wingdrive/`. The token exchange works (Play answers "Package not found"
  until the app exists). `mobile.yml` re-signs the AAB with the upload key and runs
  `scripts/release/play_upload.py` (standard library and `openssl`, no extra package), as a draft
  until `WINGDRIVE_PLAY_RELEASE_STATUS` says `completed`. Re-signing was checked on the 3.8.2 AAB:
  one signer, the upload key. Left: grant the service account release rights in Play Console once
  the account exists, then see a tag run upload.
