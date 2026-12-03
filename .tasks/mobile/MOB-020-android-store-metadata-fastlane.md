---
id: MOB-020
title: "Android: store metadata and screenshots in the Fastlane layout"
status: Done
assignee: bernardopg
parent: DIST-000
priority: High
milestone: M5
sprint: S08
tags: [mobile, android, metadata, i18n, google-play, f-droid]
related_tasks: [DIST-002, DIST-006, DIST-007]
last_updated: 2026-12-02
---

## Description

F-Droid and IzzyOnDroid read the listing from `fastlane/metadata/android/<locale>/` in the
source repository, and Play can take the same files through the API. One copy in the repository
keeps the three listings equal.

## Implementation Steps

- [x] Create `fastlane/metadata/android/en-US` and `pt-BR` with `title.txt` (30 chars), `short_description.txt` (80 chars), `full_description.txt` (4000 chars)
- [x] Add `images/icon.png` (512x512), `images/featureGraphic.png` (1024x500) and 4 to 8 `images/phoneScreenshots`
- [x] Add `changelogs/<versionCode>.txt` (500 chars) from the release workflow, using the CHANGELOG summary
- [x] Add a CI check for the length limits

## Acceptance Criteria

- [x] Both locales have every text file within the limits and at least 4 phone screenshots
- [x] The tag run writes the changelog file for its versionCode
      (v3.12.0, `release.yml` run 47013570058: "fastlane/metadata/android/en-
      US/changelogs/3120099.txt: 461 characters", passed to the Play upload as its release notes)

## Progress

- 2026-11-28: en-US and pt-BR texts, icon, feature graphic (brand lockup on the night color) and 7
  phone screenshots per locale at 1080x1920, taken on the Moto G7 with the `.review` build, demo files
  generated for the shots and a clean status bar (demo mode). `scripts/release/check_store_metadata.py`
  runs in CI; `scripts/release/play_notes.py` writes the changelog file in the tag run of `mobile.yml`.
  Left: see the changelog file appear in the next tag run.
