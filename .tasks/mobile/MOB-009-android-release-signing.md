---
id: MOB-009
title: "Verify stable upgrades with the existing Android signer"
status: To Do
assignee: bernardopg
parent: MOB-000
priority: High
milestone: M3
sprint: S14
tags: [mobile, android, release, partial]
last_updated: 2026-12-14
whitepaper: Section 6.4
---

## Outcome

Signed APK and AAB already ship. Check version-code ordering, signing continuity and recovery procedures.

Resume from the evidence below. This work was partially complete in S10 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Compare consecutive release fingerprints and codes, install the upgrade over a populated library and retain only public evidence.

## Engineering notes and existing criteria

## Description

Release builds are signed with the debug keystore, and the app stays at `1.0.0` / `versionCode 1`
while the desktop is `2.0.0-alpha.18`. Coordinates with REL-001 (Google Play credentials).

## Acceptance Criteria

- [x] Release keystore outside the repository, read from `WINGDRIVE_ANDROID_KEYSTORE*` env (CI decodes it from secrets)
- [x] `versionName` follows the tag; `versionCode` from `scripts/release/android_version.py`, self-tested
- [ ] Signed AAB builds locally

## Evidence

- `release.yml` calls `mobile.yml` with the tag; the APK, AAB and `SHA256SUMS-android` join the GitHub Release when the upload key secrets exist.
- Pending: generate the upload key and add the four secrets (with REL-001), then one signed tag run.

## Progress (2026-11-17)

#418: `apps/mobile/app.json` and `apps/mobile/package.json` carry the product version, `cargo xtask
bump` updates them and `scripts/release/version.py` checks them against the tag. Builds without the
release properties take `versionName` from `app.json` and derive `versionCode` with the scheme of
`android_version.py`, instead of 1.0.0 and 1.

## Note (2026-11-28)

The four `WINGDRIVE_ANDROID_KEYSTORE_*` secrets exist and v3.8.2 shipped a signed APK and AAB.
This key must become the Google Play app signing key (DIST-001), so Play and GitHub builds update
each other.
