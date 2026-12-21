---
id: MOB-019
title: "Reduce download size without dropping supported ABIs"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S14
tags: [mobile, android, size, release, partial]
related_tasks: [MOB-018, DIST-007]
last_updated: 2026-12-21
whitepaper: Section 6.4
---

## Outcome

Break down native libraries and resources by ABI before changing stripping or shrinker rules.

## Acceptance test

- [ ] Compare APK and installed size per architecture, then launch, pair and upgrade each tested variant. Keep symbols available for crash diagnosis.

## Engineering notes and existing criteria

## Description

`WingDrive-3.8.2-android-arm64-v8a.apk` is 121 MB for one ABI and the AAB is 62 MB. IzzyOnDroid
reserves about 30 MB per app, and a large download lowers installs on Play. Most of the size is
likely the Rust core library; measure before changing anything.

## Implementation Steps

- [x] Measure with `apkanalyzer` or `bundletool`: native libraries, Hermes bundle, resources
- [x] Check that the mobile core is stripped and built with the size profile (`opt-level = "s"`, LTO, `panic = "abort"` if safe)
- [x] Turn off core features the phone does not use (`wasm` is already off on mobile; check AI and media crates)
- [x] Enable R8 (`android.enableMinifyInReleaseBuilds`) and resource shrinking, with keep rules for the JNI module
- [ ] Publish per-ABI APKs (arm64-v8a, armeabi-v7a, x86_64) instead of one universal APK

## Acceptance Criteria

- [x] The arm64-v8a APK size is recorded before and after in this task
- [x] The arm64-v8a APK is under 60 MB, or the task records why not

## Evidence 2026-12-21

The published 3.16.1 arm64 APK measured 135,947,175 bytes with apkanalyzer.
The local debug-signed release candidate measured 47,645,879 bytes, down
65.0%. Both contain the same 71,860,984-byte Rust library, verified by SHA-256.
The candidate uses the published library to isolate packaging effects.
These measurements describe downloads, not installed size.

| APK bytes | 3.16.1 | Candidate |
|---|---:|---:|
| Rust core | 71,860,984 | 28,147,392 |
| Other native | 33,982,944 | 8,346,510 |
| DEX | 12,272,398 | 3,158,526 |
| Hermes | 11,364,388 | 3,495,637 |
| Resources | 4,923,780 | 4,169,323 |
| Other files and ZIP overhead | 1,542,681 | 328,491 |

The release profile already uses size optimization, LTO and stripping.
The arm64 ELF has a dynamic symbol table and no debug sections. Keep unwinding
for native error recovery. The mobile manifest disables default core features
and does not enable AI, FFmpeg or HEIF. R8 keeps the JNI names and the workflow
retains the Java/Kotlin mapping separately. Native debug symbols still need
a separate archive.

The x86_64 test APK used an existing mobile development core and measured
64,263,779 bytes. It launched on Android 16 AOSP. Do not compare its size
directly to an arm64 release build. The release workflow still publishes
arm64 only. Installed size and pairing and upgrade tests for each architecture
remain open.
