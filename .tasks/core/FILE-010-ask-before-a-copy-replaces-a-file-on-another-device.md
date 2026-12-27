---
id: FILE-010
title: "Ask before a copy replaces a file on another device"
status: In Progress
assignee: bernardopg
parent: FILE-000
priority: Critical
milestone: M3
sprint: S11
tags: [files, copy, network, bug, data-loss]
related_tasks: [FILE-007, FILE-009]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0 on two Linux daemons that share a library.

- A copy to a paired device replaces a file of the same name there without a question, and the job ends as `Completed`. The old file is lost: it is not set aside and there is no undo. The conflict rules only looked at destinations on this device (`plan::decide`, `FileCopyAction::check_for_conflicts_detailed`), so "Skip" and "Keep both" did nothing either.
- A move to a paired device leaves the original where it was and reports the move as done.

## Implementation Steps

- [x] Ask the other device which destinations exist, in the preflight, in the action and in the job
- [x] Apply every choice (replace, skip, keep both) to a destination on another device
- [x] After a confirmed move, delete the source on this device when it is still what was sent
- [x] Say so when the original stays: links that were not sent, a change in between, or a source on the other device

## Acceptance Criteria

- [x] A copy onto an existing file of another device asks first, and without an answer the file stays as it was
- [x] "Skip" and "Keep both" work for a destination on another device
- [x] A move to another device removes the original, and never one that was not sent whole

## Evidence

2026-12-27, two daemons with this change, a file `um.txt` on both sides: without an answer and with "Skip" the old file stays, "Keep both" writes `um (1).txt`, and "Replace" replaces it. A folder of the same name with "Keep both" becomes `pasta (1)`. A moved folder leaves the source device, and one with a link that was not sent stays there.

## Notes

A device with 3.19 or older cannot be asked. A copy to it still replaces a file of the same name.
