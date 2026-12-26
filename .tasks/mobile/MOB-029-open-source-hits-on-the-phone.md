---
id: MOB-029
title: Open source hits on the phone
status: To Do
assignee: bernardopg
priority: Low
milestone: M8
sprint: S19
tags: [mobile, search, adapters]
related_tasks: [ADAPT-030]
last_updated: 2026-12-26
---

## Description

Since ADAPT-030 the library search of the phone app lists items of the sources above the files. Tapping one does nothing, because the app has no screen for a source item. Phones do not run adapters and sources do not sync between devices, so only sources that the library of the phone holds appear.

## Implementation Steps

- [ ] Decide what the phone shows: its own screen, the original link, or both
- [ ] Open a hit from the search and go back to the same results

## Acceptance Criteria

- [ ] A tap opens the item with its source and the time of the last good sync
- [ ] Checked on Android and on iOS
