---
id: MOB-009
title: "Verify stable upgrades with the existing Android signer"
status: In Progress
assignee: bernardopg
parent: MOB-000
priority: High
milestone: M3
sprint: S14
tags: [mobile, android, release, partial]
last_updated: 2026-12-21
whitepaper: Section 6.4
---

## Outcome

Signed APK and AAB already ship. Check version-code ordering, signing continuity and recovery procedures.

Resume from the evidence below. This work was partially complete in S10 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Compare consecutive release fingerprints and codes, install the upgrade over a populated library and retain only public evidence.

## Engineering notes and existing criteria

## Description

Release builds are signed with the debug keystore, and the app stays at `1.0.0` / `versionCode 1`
while the desktop is `2.0.0-alpha.18`. Coordinates with REL-001 (Google Play credentials).

## Acceptance Criteria

- [x] Release keystore outside the repository, read from `WINGDRIVE_ANDROID_KEYSTORE*` env (CI decodes it from secrets)
- [x] `versionName` follows the tag; `versionCode` from `scripts/release/android_version.py`, self-tested
- [x] Signed AAB builds locally

## Evidence

- `release.yml` calls `mobile.yml` with the tag; the APK, AAB and `SHA256SUMS-android` join the GitHub Release when the upload key secrets exist.

### 2026-12-21, #763

The APK and AAB downloads for v3.16.0 and v3.16.1 matched the GitHub asset
digests. android_artifacts.py verified both pairs against the same public
SHA-256 certificate fingerprint, recorded in the script. The emulator accepted
the published upgrade (3160099 to 3160199), but ARM translation failed to load
libreactnative.so. This verifies package installation only.

For the populated upgrade, built x86_64 release APKs and AABs on Android 14
with the mobile-dev core, a .review suffix and an ephemeral local signing key.
These used the same version codes as the releases, with the fix applied to
the second build. This is a controlled upgrade, not a replay of the tagged ARM
binaries. Android rejected an alternate signer with INSTALL_FAILED_UPDATE_INCOMPATIBLE.
Before the fix, adb install -r kept the library but reset the device name.
After the fix, the active library M3Update (bc669bc5), its tracked Documents
folder, wing-m3-3160099.txt (20 bytes, one indexed file) and M3Device all
survived the update. The temporary key and test installation were removed.
See docs/core/mobile-development.mdx and mobile_model_only_seeds_the_first_launch.


## Progress (2026-11-17)

#418: `apps/mobile/app.json` and `apps/mobile/package.json` carry the product version, `cargo xtask
bump` updates them and `scripts/release/version.py` checks them against the tag. Builds without the
release properties take `versionName` from `app.json` and derive `versionCode` with the scheme of
`android_version.py`, instead of 1.0.0 and 1.

## Note (2026-11-28)

The four `WINGDRIVE_ANDROID_KEYSTORE_*` secrets exist and v3.8.2 shipped a signed APK and AAB.
This key must become the Google Play app signing key (DIST-001), so Play and GitHub builds update
each other.
