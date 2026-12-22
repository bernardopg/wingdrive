---
id: DIST-009
title: "Install and upgrade WingDrive through winget"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: High
milestone: M3
sprint: S12
tags: [windows, winget, distribution, ci]
related_tasks: [REL-002, TAURI-016]
last_updated: 2026-12-14
whitepaper: Section 6.4
---

## Outcome

Generate the manifest from the published installer and checksums. Verify the package identity and upstream acceptance requirements.

## Acceptance test

- [ ] Install on a clean Windows profile, upgrade from the prior stable build and uninstall. Confirm that library data survives and installer hashes match.

## Engineering notes and existing criteria

## Description

winget is free, needs no account beyond GitHub, and accepts the NSIS installer, which installs
silently with `/S`. Unsigned installers are accepted but go through Microsoft's malware scan and
SmartScreen still warns; REL-002 improves both.

## Implementation Steps

- [ ] Pick the package ID `WingDrive.WingDrive` and run `wingetcreate new` with the stable `-x64-setup.exe` URL
- [ ] Sign the CLA on the first pull request and answer the validation
- [ ] Add a release job on `windows-latest` that runs `wingetcreate update WingDrive.WingDrive --version <v> --urls <url> --submit` for stable tags, with a classic PAT in `WINGET_TOKEN`
- [ ] Document the job and the secret in `docs/core/releases.mdx`

## Acceptance Criteria

- [ ] `winget install WingDrive.WingDrive` installs the latest stable release
- [ ] A stable tag opens the winget-pkgs pull request without manual steps

## 2026-12-21

The [three manifests](https://github.com/bernardopg/winget-pkgs/tree/wingdrive-3.16.1/manifests/w/WingDrive/WingDrive/3.16.1)
passed Microsoft JSON schema 1.10.0 validation. The release installer
matched SHA256SUMS and 7-Zip identified NSIS. Windows installation,
upgrade, CLA status and acceptance remain unverified.

[Microsoft submission 513799](https://github.com/microsoft/winget-pkgs/pull/513799)
passed all 11 executed checks, including license/cla and installer
validation. The package still needs upstream acceptance.
