---
id: SEC-012
title: "Limit what a paired device can ask for"
status: Done
assignee: bernardopg
parent: SEC-000
priority: High
milestone: M7
sprint: S10
tags: [security, network, sync]
related_tasks: [SEC-007, SEC-014, SHARE-002]
last_updated: 2026-12-28
---

## Description

SEC-007 decides what a library shares. Two older gaps on the receiving side remain. Both were confirmed in the code on 2026-12-26 and not exercised.

- The length of a sync frame comes from the peer and is allocated as it is, up to 4 GiB (`core/src/service/network/protocol/sync/multiplexer.rs` and `sync/handler.rs`).
- A paired device that sends `library_id: null` registers itself in every open library that shares (`core/src/service/network/protocol/messaging.rs`). Nobody is asked.

## Implementation Steps

- [x] Give every frame of the peer protocols a limit, and refuse larger ones before allocating
- [x] Check the other length-prefixed readers in `core/src/service/network`

## Acceptance Criteria

- [x] A frame that announces 4 GiB is refused, and the memory of the daemon does not grow
- [x] The largest valid sync batch still arrives

## Moved

What a paired device may join and see is [SEC-014](SEC-014-give-a-paired-device-only-what-its-owner-chose.md), because it needs a choice of the owner and a check at every entry. This task keeps the limits for sizes.

## Evidence

#850, merged on 2026-12-28 as `814c06022`. One reader, `core/src/service/network/protocol/frame.rs`, serves every peer protocol. It checks the length before it reserves memory, and the buffer grows only as the bytes arrive.

- `core/tests/peer_frame_limits_test.rs` sends a frame that announces 4 GiB on all five protocols over a real connection. The memory stays under the 64 MiB margin of the test, and the same connection answers the next valid request. The old code rose to 4,193 MiB.
- The same file delivers 25,000 of the largest entries in one answer. `sync_peer_test` reads 25,000 real rows from the database in pages.
- The pull request lists each reader with its old and new limit, and how each limit was chosen. It was not tested against a running older version: that rests on the message formats of 2.0.0, 3.0.0 and 3.19.0.
