---
id: DIST-003
title: "Verify internal Play distribution from a stable tag"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S14
tags: [android, google-play, ci, release, partial]
related_tasks: [DIST-001, MOB-009]
last_updated: 2026-12-14
whitepaper: Section 6.4
depends_on: [DIST-001]
---

## Outcome

Reuse the signed AAB from the release workflow and bind the upload to the intended package and internal track.

Prerequisites: [DIST-001](../mobile/DIST-001-google-play-account-signing-and-closed-test.md).

Resume from the evidence below. This work was partially complete in S10 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Check the version code on a tester device. Repeat delivery of the same artifact without duplicate releases or promotion to production.

## Engineering notes and existing criteria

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
