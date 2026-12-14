---
id: DIST-001
title: "Preserve the Android signing identity for Play"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S14
tags: [android, google-play, release, signing, partial]
related_tasks: [MOB-009, REL-001, MOB-020]
last_updated: 2026-12-14
whitepaper: Section 6.4
depends_on: [MOB-009]
---

## Outcome

Distinguish developer enrollment, app signing and upload keys. Document which provider controls each without recording private material.

Prerequisites: [MOB-009](../mobile/MOB-009-android-release-signing.md).

Resume from the evidence below. This work was partially complete in S08 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Compare the public signer fingerprints from a sideloaded APK and a Play test install. Record compatibility or a migration blocker before rollout.

## Engineering notes and existing criteria

## Description

New personal Play Console accounts must run a closed test with at least 12 testers opted in for
14 consecutive days before they can apply for production. This is the longest lead time of every
store, so it starts first. The signing decision is permanent: the APKs on GitHub Releases are
already signed with the key in `WINGDRIVE_ANDROID_KEYSTORE_*`, and Play must use that same key as
its app signing key, or users cannot move between Play and GitHub builds without uninstalling.
See "Google Play" in `docs/design/app-store-distribution.md`.

## Implementation Steps

- [ ] Create a personal Play Console account (USD 25 once), verify identity and the Android device
- [ ] Create the app `com.wingdrive.app`, default language en-US, free, category Productivity
- [ ] Play App Signing: choose "Use a different key" and upload the current release key with the PEPK tool
- [ ] Generate a new upload key, store it in Bitwarden and register it in Play Console
- [ ] Upload a signed AAB from a tag run to the internal track, then to a closed track
- [ ] Recruit at least 20 testers (Discord, friends) and keep 12 or more opted in for 14 days
- [ ] Apply for production and answer the closed test questionnaire

## Acceptance Criteria

- [ ] The GitHub Release APK and the Play build have the same signing certificate (`apksigner verify --print-certs`)
- [ ] The closed test ran 14 days with 12 or more testers and production access was granted

## Progress

- 2026-11-28: Play Console sign-up filled up to the last page for a personal account of the author
  (developer name WingDrive, existing Google payments profile, public email
  bernardo.gomes@bebitterbebetter.com.br verified, contact email and phone, 1 app, no monetization,
  site wingdrive.org). Left for the author: accept the Developer Distribution Agreement, pay the
  USD 25 fee, verify identity with a document and verify the phone.
- 2026-11-28: upload key created (PKCS12, RSA 4096, alias `wingdrive-play-upload`, certificate
  SHA-256 `D5:BD:DE:03:83:75:E2:6D:16:A3:00:5D:F6:7D:00:2F:BE:2F:DB:6C:CC:49:AA:38:E3:1A:DD:A5:B2:62:5D:43`),
  stored in Bitwarden ("WingDrive Google Play upload key"), `~/.config/wingdrive/play-upload.jks` and
  the `WINGDRIVE_PLAY_UPLOAD_*` secrets. Register it in Play Console when the app is created; PEPK
  needs the encryption key Play shows on that page.
