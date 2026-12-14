---
id: DIST-002
title: "Prepare bilingual Play listing and privacy disclosures"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S14
tags: [android, google-play, policy, privacy]
related_tasks: [DIST-001, MOB-020, INTG-002]
last_updated: 2026-12-14
whitepaper: Section 6.4
depends_on: [DIST-001]
---

## Outcome

Map each requested permission and data declaration to behavior in the release build.

Prerequisites: [DIST-001](../mobile/DIST-001-google-play-account-signing-and-closed-test.md).

## Acceptance test

- [ ] Check screenshots and copy in both locales. Record console validation and resolve discrepancies before submitting the listing.

## Engineering notes and existing criteria

## Description

Everything Play reviews besides the binary. The All files access declaration is the main review
risk: the app requests `MANAGE_EXTERNAL_STORAGE` (`apps/mobile/app.json`), which Play allows for
file managers only after the Permissions Declaration Form and a demo video.

## Implementation Steps

- [ ] Store listing in en-US and pt-BR from the Fastlane metadata (MOB-020): title, short and full description, icon, feature graphic, phone and tablet screenshots
- [x] Add an Android section to https://wingdrive.org/privacy: camera for pairing QR codes, local network discovery, All files access, no data sent to WingDrive servers
- [ ] Data safety form: no data collected by the developer; user-initiated transfers to Google Drive and OneDrive; encryption in transit
- [ ] All files access declaration with a demo video recorded on test files
- [ ] Camera permission justification (pairing QR code)
- [ ] Content rating (IARC), target audience 18+, no ads, app access notes for reviewers
- [ ] Check the app on a tablet and a foldable: with target SDK 36 Android 16 ignores `screenOrientation="portrait"` on large screens
- [ ] Promote the closed test release to production with a staged rollout

## Acceptance Criteria

- [ ] The All files access declaration is approved
- [ ] WingDrive is public on Google Play in Brazil and every other country

## Progress

- 2026-11-28: the privacy policy has an "Android app" section in English and Portuguese listing each
  permission and its use. The listing texts and images are in `fastlane/metadata/android` (MOB-020).
- Review risks found in the manifest on `main`: `FOREGROUND_SERVICE_CONNECTED_DEVICE` (MOB-021)
  needs the foreground service declaration in Play Console with a video, and
  `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` is a restricted permission that Play allows only when the
  core function needs it; prepare the justification (peer-to-peer sync with the screen off) or drop
  the direct request and open the battery settings page instead.
