---
id: FILE-000
title: "Unify local and remote operation outcomes"
status: To Do
assignee: bernardopg
priority: Medium
tags: [epic, core, file-ops, partial]
whitepaper: Section 4.4
milestone: M8
sprint: S16
last_updated: 2026-12-14
---

## Outcome

Separate completed bytes, durable destination confirmation and source cleanup in the job result.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Compare copy, conflict, cancellation and retry across local and remote fixtures. Verify source retention on every unconfirmed transfer.

## Engineering notes and existing criteria

## Description

Encompasses all core file manipulation tasks, including copying, moving, deleting, and validation. These operations will be implemented as durable jobs orchestrated by the Action System.

## Child Tasks

- **FILE-001**: File Copy Job - Done
- **FILE-002**: File Deletion Job - Done
- **FILE-003**: Cloud Volume File Operations - Done
- **FILE-004**: Rename and Folders - Done
- **FILE-005**: Bidirectional Remote Copy - Done
- **FILE-006**: Path Intersection & Smart Diff - To Do
