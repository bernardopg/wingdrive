---
id: DIST-012
title: "Evaluate a confined Snap package"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Low
milestone: M3
sprint: S12
tags: [linux, snap, distribution]
related_tasks: [DIST-008]
last_updated: 2026-12-21
whitepaper: Section 6.4
---

## Outcome

List required interfaces for selected folders, removable media and daemon communication.

## Acceptance test

- [ ] Install under strict confinement. Test allowed and denied paths, disconnect removable access and document any blocking interface request.

## Engineering notes and existing criteria

## Description

Ubuntu users find apps in the Snap Store. Store reviewers refuse classic confinement and
`removable-media` auto-connect for file managers, so the snap runs strictly confined with `home`
(auto-connected on classic distributions) and a manually connected `removable-media`. Lower
priority than Flathub, which most other distributions use.

## Implementation Steps

- [ ] Register the snap name `wingdrive`
- [x] Write `snap/snapcraft.yaml` that repackages the `.deb` (core24, gnome extension), plugs `home`, `removable-media`, `network`, `network-bind`
- [x] Detect missing `removable-media` with `snapctl is-connected` and tell the user to run `snap connect wingdrive:removable-media`
- [ ] Publish to the edge channel from the release workflow with `SNAPCRAFT_STORE_CREDENTIALS`, stable by hand

## Acceptance Criteria

- [ ] `snap install wingdrive` installs the app and the daemon starts

## 2026-12-21

The candidate uses core24 with GNOME, a checked Debian input and a
removable-media connection hint. Store uploads require explicit
activation and credentials. The local machine has no snapd. Confirm
file access before and after disconnecting removable-media in Ubuntu
before enabling publishing.

The [Ubuntu run](https://github.com/bernardopg/wingdrive/actions/runs/50944301967)
built the 3.16.1 candidate, installed it under strict confinement and
ran the CLI version check. The follow-up exercises a visible file, a
hidden file, a removable media path before and after disconnection and
a named daemon. Store registration and promotion remain separate.

The [expanded smoke test](https://github.com/bernardopg/wingdrive/actions/runs/50949408741/job/157284809390)
confirmed ordinary home file access, denied hidden files and verified
access to a removable volume only while connected. Startup then failed
to resolve libva.so.2. The bundled FFmpeg libraries declare both
libva.so.2 and libva-drm.so.2 as needed objects. Stage both Ubuntu
packages explicitly, even when the runner has its own VA libraries.

Staging the libraries alone did not fix the loader failure. The CLI now
uses the GNOME runtime and explicit library paths. The [installed candidate](https://github.com/bernardopg/wingdrive/actions/runs/50953486375/job/157298380588)
passed the permission checks, dynamic dependency check and named daemon
startup and status checks. Store publication still requires registration
and credentials.
