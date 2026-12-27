---
id: VOL-009
title: "Use a network folder on Windows as a location"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: Medium
milestone: M3
sprint: S11
tags: [volume, windows, network]
related_tasks: [VOL-007, VOL-008, WATCH-010]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 on Windows 11 with 3.19.0:

- A UNC path (`\\server\share\folder`) and a folder of a mapped network drive cannot be locations: `No volume found for location path`. Volume detection does not list network drives.
- A volume that is mounted on a folder instead of a drive letter has no volume type.

## Implementation Steps

- [ ] List mapped network drives and the share of a UNC location as network volumes, and write no file on the server
- [ ] Give a volume without a drive letter its type
- [ ] Keep the index while the server is away, as on Linux

## Acceptance Criteria

- [ ] A folder of a mapped drive and a UNC path can be added, indexed and opened
- [ ] A server that drops keeps the location and its index, and the location catches up when it returns
- [ ] A volume mounted on a folder shows its type
