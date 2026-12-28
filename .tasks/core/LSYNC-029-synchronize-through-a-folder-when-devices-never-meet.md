---
id: LSYNC-029
title: "Synchronize through a folder when devices never meet"
status: To Do
assignee: bernardopg
parent: LSYNC-000
priority: Low
milestone: M7
sprint: S15
tags: [sync, network, storage]
related_tasks: [CORE-036, VOL-011, LSYNC-026]
last_updated: 2026-12-27
---

## Description

Two computers that are never on at the same time, with a file server that cannot run WingDrive, have no way to synchronize. The share can be a mailbox: each device writes its changes as new encrypted files into its own folder there, and the others read them. No lock is needed, because each file has one writer and never changes.

Build it only when people have this case. A server that runs WingDrive solves it already.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), proposed on 2026-12-27.

## Implementation Steps

- [ ] Ask users whether they have this case
- [ ] Define the files, their encryption and who removes them
- [ ] Read and write them with the sync of today

## Acceptance Criteria

- [ ] Two computers that are never on together show the same library after each one was on
- [ ] A file that was cut by a lost connection is ignored and written again
- [ ] The server cannot read names or content
