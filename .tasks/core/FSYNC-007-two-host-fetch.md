---
id: FSYNC-007
assignee: bernardopg
parent: FSYNC-000
tags: [vdfs, fsync]
title: "Prove offline discovery and verified fetch across hosts"
status: To Do
milestone: M4
sprint: S08
priority: High
last_updated: 2026-12-14
whitepaper: Section 4.5
depends_on: [FSYNC-006, INDEX-009, FILE-006]
---

## Outcome

FSYNC-006 recorded a same-host identity constraint. Use two independent device identities and a joined library. Publish a file on A, disconnect A and find it from B.

Prerequisites: [FSYNC-006](../core/FSYNC-006-s07-e2e-cli-fetch-validation.md), [INDEX-009](../core/INDEX-009-stale-file-detection.md), [FILE-006](../core/FILE-006-path-intersection-smart-diff.md).

Start with [apps/cli/src/domains/sync/fetch.rs](../../apps/cli/src/domains/sync/fetch.rs), [core/tests/sync_rpc_e2e_test.rs](../../core/tests/sync_rpc_e2e_test.rs).

## Acceptance test

- [ ] Reconnect, preview and fetch to B. Compare full digests and metadata before and after. Repeat with a renamed source, a stale copy and an interrupted transfer. Preserve any existing destination.

## Delivery steps

1. Record independent device IDs, library membership and disposable roots on two hosts. Seed duplicate names with distinct bytes.
2. Capture the offline search and fetch plan, reconnect and verify the selected identity.
3. Save sanitized CLI transcripts, hashes and the zero-byte repeat. A same-host fixture is a regression test only.
