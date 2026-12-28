---
id: FILE-015
title: "Deliver a delete to another device and report its result"
status: To Do
assignee: bernardopg
parent: FILE-000
priority: High
milestone: M7
sprint: S10
tags: [files, delete, network, bug]
related_tasks: [SEC-014, FILE-014]
last_updated: 2026-12-27
---

## Description

A delete of a file on another device is never delivered. The network answers `Unknown protocol: file_delete` in the log, and the job reports success with every file as deleted (`RemoteDeleteStrategy` in `core/src/ops/files/delete/strategy.rs`). Found on 2026-12-27.

The receiver does not check which device asks. So SEC-014 has to come first: repaired alone, this would let any paired device delete files.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), approved on 2026-12-28.

## Implementation Steps

- [ ] Refuse such a delete with a clear message until it works
- [ ] After SEC-014, send the request over a stream of its own and wait for the answer
- [ ] Report each file with the result of the other device, and use its trash

## Acceptance Criteria

- [ ] A deleted file is gone on the other device, and is in its trash when the user chose the trash
- [ ] A device that is offline or refuses gives a failed job with the reason
- [ ] A device without the right to delete is refused
