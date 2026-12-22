---
id: DIST-008
title: "Validate a Flathub submission in isolation"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S12
tags: [linux, flatpak, flathub, distribution, website]
related_tasks: [REL-003, INTG-001]
last_updated: 2026-12-14
whitepaper: Section 6.4
---

## Outcome

Check the app ID, metainfo, filesystem portals and update path against the existing Flatpak.

## Acceptance test

- [ ] Install the candidate, open a selected location and access a removable drive after restart. Record permission prompts and the upstream review outcome.

## Engineering notes and existing criteria

## Description

The release already builds a Flatpak bundle (`packaging/flatpak/com.wingdrive.desktop.yml`) by
repackaging the `.deb`. Flathub needs three changes. The app ID must sit on a domain the project
controls, and `wingdrive.com` is a parked page, so `com.wingdrive.desktop` would be refused; use
`org.wingdrive.WingDrive`. The metainfo needs screenshots and releases. `--filesystem=host` needs a
linter exception with a file-manager justification. The Tauri identifier and data directories do
not change.

## Implementation Steps

- [ ] Rename the Flatpak app ID to `org.wingdrive.WingDrive` in the manifest, metainfo `<id>`, desktop file and icon names, and in `flatpak-bundle.yml`
- [ ] Metainfo: `<screenshots>` with hosted images, `<releases>` generated from CHANGELOG, `<branding>` colors, `<launchable>`, OARS answers; pass `flatpak run --command=flatpak-builder-lint org.flatpak.Builder appstream`
- [ ] Manifest for Flathub: the `.deb` from the GitHub Release by URL and sha256, with `x-checker-data` so the Flathub bot opens update PRs
- [ ] Show "update with flatpak update" instead of the pacman hint when `FLATPAK_ID` is set (`apps/tauri/src-tauri/src/updates.rs`)
- [ ] Open the PR to github.com/flathub/flathub (branch `new-pr`) with the `--filesystem=host` justification
- [ ] After acceptance, publish the token at `website/public/.well-known/org.flathub.VerifiedApps.txt`

## Acceptance Criteria

- [ ] `flatpak install flathub org.wingdrive.WingDrive` installs and starts the app and daemon
- [ ] The app shows as verified on flathub.org
- [ ] A new release reaches Flathub through the bot PR

## 2026-12-21

The [submission branch](https://github.com/bernardopg/flathub/tree/wingdrive)
built from the verified 3.16.1 package for GNOME 51. AppStream validation,
a local user installation, library resolution, CLI version, isolated daemon
status and shutdown passed. The existing standalone bundle keeps its ID
until migration of user data is verified. The candidate was uninstalled.

The [submission checker](https://github.com/flathub/flathub/pull/11728)
closed the PR for missing checklist items. The local GUI indexed 88 demo
files on a mounted volume with host access restricted. A stale host mount
caused volume detection to fail with the original permissions.
Before resubmission, review the [source build and AI requirements](https://docs.flathub.org/docs/for-app-authors/requirements).
The experimental Debian repack and AI-assisted manifest are unsuitable
for submission. Domain verification remains pending.

## 2026-12-22

The local 3.16.1 experiment passed both Flatpak Builder lint modes
(manifest and repository) after a clean rebuild with screenshot mirroring.
AppStream generated relative URLs under a shared media base. The linter
expected absolute URLs. Composing with `--no-partial-urls` and keeping
cached icons under `share/app-info/icons/flatpak` resolved the errors.
The exported repository included the screenshots/x86_64 ref. This checks
the local catalog only. The old submission remains closed.

The 3.17.0 frontend built in a network namespace without external connectivity.
A separate frozen Bun install for @wingdrive/tauri resolved 1,393 packages
from the local cache with lifecycle scripts disabled. A clean SDK build
still needs reproducible dependency sources, a human-authored manifest,
a review of static permissions and a fresh installation test.
