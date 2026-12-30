---
id: LSYNC-030
title: "Send the whole state of a library"
status: To Do
assignee: bernardopg
parent: LSYNC-000
priority: High
milestone: M7
sprint: S10
tags: [sync, network, data-loss, bug]
related_tasks: [LSYNC-026, SEC-012]
last_updated: 2026-12-28
---

## Description

Found in the reviews of #850 and #851 by reading the code. None was reproduced with devices.

- The full state stops at 100,000 rows of each model without a word (`get_full_shared_state` in `core/src/service/sync/peer.rs`). Eight models ignore the cursor: audit log, tag relationship, collection, tag, user metadata, tag of user metadata, collection entry and device.
- A model whose query fails is left out of the state, and the receiver takes the rest for complete (`core/src/infra/sync/registry.rs`).
- The answer to a state request says that more follows only when the page is full. Records with a missing reference are dropped before that count, so one dropped record ends the catch-up early (`core/src/service/network/protocol/sync/handler.rs`).
- Records of a device that wait for a missing record live only in memory, and the watermark moves on. A restart loses them until the next full reconciliation (`core/src/service/sync/backfill.rs`).
- The exchange of watermarks goes out on a one-way stream, so its answer is thrown away.
- The setting `peer_log_max_retention_days` has no effect.

## Implementation Steps

- [ ] Send the state in pages with a cursor for every model
- [ ] Count a page before records are dropped, and name what was dropped
- [ ] Fail the state when a model fails, and ask again
- [ ] Keep waiting records on disk, or hold the watermark until they are applied
- [ ] Read the answer of the watermark exchange, or remove the exchange
- [ ] Apply the retention setting, or remove it

## Acceptance Criteria

- [ ] A library with 250,000 tags of files arrives complete on a new device
- [ ] A page with one record that lacks its reference does not end the catch-up
- [ ] A restart in the middle of a catch-up loses no record
- [ ] A failed query of one model never leaves two devices different without an error in the sync status
