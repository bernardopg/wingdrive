---
id: SEC-012
title: "Limit what a paired device can ask for"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: High
milestone: M7
sprint: S10
tags: [security, network, sync]
related_tasks: [SEC-007, SHARE-002]
last_updated: 2026-12-26
---

## Description

SEC-007 decides what a library shares. Two older gaps on the receiving side remain. Both were confirmed in the code on 2026-12-26 and not exercised.

- The length of a sync frame comes from the peer and is allocated as it is, up to 4 GiB (`core/src/service/network/protocol/sync/multiplexer.rs` and `sync/handler.rs`).
- A paired device that sends `library_id: null` registers itself in every open library that shares (`core/src/service/network/protocol/messaging.rs`). Nobody is asked.

## Implementation Steps

- [ ] Give every frame of the peer protocols a limit, and refuse larger ones before allocating
- [ ] Decide with the owner whether a device may register in a library without being asked, and enforce it
- [ ] Check the other length-prefixed readers in `core/src/service/network`

## Acceptance Criteria

- [ ] A frame that announces 4 GiB is refused, and the memory of the daemon does not grow
- [ ] The largest valid sync batch still arrives
- [ ] A paired device joins only the libraries that its owner chose
