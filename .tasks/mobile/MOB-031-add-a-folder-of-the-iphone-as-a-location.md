---
id: MOB-031
title: "Add a folder of the iPhone as a location"
status: In Progress
assignee: bernardopg
priority: High
milestone: M3
sprint: S11
tags: [mobile, ios, location, volume, bug]
related_tasks: [VOL-010, MOB-007]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0 on an iPhone XS with iOS 18.7.12. The simulator does not show it.

"Add as location" always fails on a real iPhone:

```
No volume found for location path: local://wingdrive-mobile//private/var/mobile/Containers/Data/Application/<id>/Documents. Volume detection is required for all locations.
```

`/var` is a link to `/private/var` on iOS. `volume_for_path` (`core/src/volume/manager.rs`) resolves the links of the folder, and the volume keeps `/var/mobile/...` as its mount point, so the two never match. The phone cannot index or share any of its own folders.

The listing has a related defect: a folder created in the app exists on the phone, but the list does not show it, also after leaving the folder and opening it again. It showed up only after the app was closed and opened. Check if the same two spellings of the path keep the event from the listing.

The message is long, in English, and shows an internal path.

## Implementation Steps

- [x] Compare resolved paths on both sides, or store the resolved mount point, with a test for a linked mount point
- [x] Update the listing after a new folder, a rename and a deletion on iOS
- [x] Show a short, translated message when a location cannot be added

## Acceptance Criteria

- [x] On a real iPhone, Documents and a folder inside it can be added, are indexed and show up on a paired computer
- [x] A new folder shows up at once

## Evidence

2026-12-27, iPhone XS with iOS 18.7.12 and a build of this change: Documents and a folder inside it were added as locations, and both showed up on the paired Thinkpad within seconds. A new folder was in the list at once.
