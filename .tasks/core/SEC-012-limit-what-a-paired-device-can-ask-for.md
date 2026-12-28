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
related_tasks: [SEC-007, SEC-014, SHARE-002]
last_updated: 2026-12-26
---

## Description

SEC-007 decides what a library shares. Two older gaps on the receiving side remain. Both were confirmed in the code on 2026-12-26 and not exercised.

- The length of a sync frame comes from the peer and is allocated as it is, up to 4 GiB (`core/src/service/network/protocol/sync/multiplexer.rs` and `sync/handler.rs`).
- A paired device that sends `library_id: null` registers itself in every open library that shares (`core/src/service/network/protocol/messaging.rs`). Nobody is asked.

## Implementation Steps

- [ ] Give every frame of the peer protocols a limit, and refuse larger ones before allocating
- [ ] Check the other length-prefixed readers in `core/src/service/network`

## Acceptance Criteria

- [ ] A frame that announces 4 GiB is refused, and the memory of the daemon does not grow
- [ ] The largest valid sync batch still arrives

## Moved

What a paired device may join and see is [SEC-014](SEC-014-give-a-paired-device-only-what-its-owner-chose.md), because it needs a choice of the owner and a check at every entry. This task keeps the limits for sizes.
