---
id: NET-020
title: "Tell paired devices about a new name at once"
status: Done
assignee: bernardopg
parent: NET-000
priority: Medium
milestone: M10
sprint: S11
tags: [networking, devices, bug]
related_tasks: [NET-017]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0, when the laptop and the home server got new names. The devices of the library showed the new names within three seconds. The list of paired devices kept the old ones (`wing network devices`, the Network screen of the phones, "Send to" and the name in a Wingdrop offer), because a device describes itself to a peer only when it connects.

## Implementation Steps

- [x] Send the description to every connected peer after a rename

## Acceptance Criteria

- [x] Unit test: a connected peer is told, an absent one hears it when it connects
- [x] Two real devices show the new name in the list of paired devices without a reconnection (2026-12-27: the Moto got another name and back, and the iPhone and the laptop showed each one within seconds)
