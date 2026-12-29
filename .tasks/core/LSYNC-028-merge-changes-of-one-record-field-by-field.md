---
id: LSYNC-028
title: "Merge changes of one record field by field"
status: To Do
assignee: bernardopg
parent: LSYNC-000
priority: Medium
milestone: M7
sprint: S11
tags: [sync, metadata, data-safety]
related_tasks: [LSYNC-011, LSYNC-026]
last_updated: 2026-12-27
---

## Description

The last change of a shared record replaces the whole record. When one person writes a note and another one marks the same file as a favorite before the devices synchronize, one of the two changes is lost.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), approved on 2026-12-28.

## Implementation Steps

- [ ] Give each field of the user metadata its own clock, and join two versions with `Syncable::JOINS`
- [ ] Keep a replaced note in a history
- [ ] Check the other shared models and list which ones need the same
- [ ] Define how a device with an older version takes part

## Acceptance Criteria

- [ ] Two devices change different fields of one record while separated, and both changes stay on both
- [ ] Two devices change the same field, and all devices show the same value
- [ ] A note that was replaced can be read and restored
