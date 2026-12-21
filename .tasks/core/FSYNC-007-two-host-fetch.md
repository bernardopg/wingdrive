---
id: FSYNC-007
assignee: bernardopg
parent: FSYNC-000
tags: [vdfs, fsync]
title: "Prove offline discovery and verified fetch across hosts"
status: In Progress
milestone: M4
sprint: S08
priority: High
last_updated: 2026-12-20
whitepaper: Section 4.5
depends_on: [FSYNC-006, INDEX-009, FILE-006]
---

## Outcome

FSYNC-006 recorded a same-host identity constraint. Use two independent device identities and a joined library. Publish a file on A, disconnect A and find it from B.

Prerequisites: [FSYNC-006](../core/FSYNC-006-s07-e2e-cli-fetch-validation.md), [INDEX-009](../core/INDEX-009-stale-file-detection.md), [FILE-006](../core/FILE-006-path-intersection-smart-diff.md).

Start with [apps/cli/src/domains/sync/fetch.rs](../../apps/cli/src/domains/sync/fetch.rs), [core/tests/sync_rpc_e2e_test.rs](../../core/tests/sync_rpc_e2e_test.rs).

## Acceptance test

- [x] Reconnect, preview and fetch to B. Compare full digests and metadata before and after. Repeat with a renamed source, a stale copy and an interrupted transfer. Preserve any existing destination.

## Delivery steps

1. Record independent device IDs, library membership and disposable roots on two hosts. Seed duplicate names with distinct bytes.
2. Capture the offline search and fetch plan, reconnect and verify the selected identity.
3. Save sanitized CLI transcripts, hashes and the zero-byte repeat. A same-host fixture is a regression test only.

## Two independent Linux hosts, 2026-12-20

The profiles used separate temporary roots and device IDs. Neither used the installed daemon or the user's catalog. The receiver joined the sender's library and had no indexed locations of its own. Use [the two-host replay](../../scripts/tests/two_host_fetch.py) as described in [File sync](../../docs/core/file-sync.mdx).

Before the fix, the receiver found both 21-byte files after reopening offline. A fetch of the left entry returned the correct bytes. A same-size stale file kept its original SHA-256. A rename could lag behind a later insert until another sync round. Killing the sender with 4 MiB staged left no final file but the job incorrectly reported completion. The automated replay reproduced that terminal status. A fresh 256 MiB pull matched the sender and repeated with zero bytes.

### Corrected replay

The sender and receiver used separate private roots under `/tmp/wing-fetch.*`. The replay compared the UUID, source path, name, extension, size and modification time on both sides before and after each fetch. The following sanitized output includes full SHA-256 values and the number of bytes requested on repeat.

```text
library 10c1d959-9999-4592-9709-f4a463d5ca07 sender d001a6ac-9894-4b22-9a30-e4ba15847bd0 receiver 47b5cf69-ab7e-4b1a-9ebe-c77013be32dd
offline search retained both entries and refused the write
probe007.txt 3123593d-6cd2-4c45-a893-6383143b2827 21 ba2059062f75157053aeb2a642b1103fca9a7b01e7c40a88195295f6a36eb38e repeat 0
preserved stale destination f17426cc08ea58a20d34a183b23836b7a999a9d69d8ac05d3cd541bedd41821c
renamed007.txt 3123593d-6cd2-4c45-a893-6383143b2827 21 ba2059062f75157053aeb2a642b1103fca9a7b01e7c40a88195295f6a36eb38e repeat 0
interrupted transfer failed without publishing a file
interrupt007.bin 91e16093-129c-4528-a9d7-6c0139d5d0cf 268435456 a6d72ac7690f53be6ae46ba88506bd97302a093f7108472bd9efc3cefda06484 repeat 0
```

The replay passed again with ACT-002 enabled on both hosts. The new library used a fresh pair of device identities. The same-name, stale destination and interrupted transfer checks all passed with the same digests.

```text
library 92bc6b3c-984f-4429-b943-c5ad462ce230 sender d03360c4-f6ae-4c8f-965b-49b365517ccb receiver 8d2c328c-0f1e-473c-9a34-71222ec1c6c5
offline search retained both entries and refused the write
probe007.txt c510cf9d-d8ec-464d-b029-e6f7069bafd2 21 ba2059062f75157053aeb2a642b1103fca9a7b01e7c40a88195295f6a36eb38e repeat 0
preserved stale destination f17426cc08ea58a20d34a183b23836b7a999a9d69d8ac05d3cd541bedd41821c
renamed007.txt c510cf9d-d8ec-464d-b029-e6f7069bafd2 21 ba2059062f75157053aeb2a642b1103fca9a7b01e7c40a88195295f6a36eb38e repeat 0
interrupted transfer failed without publishing a file
interrupt007.bin 5f4f32c5-b5c8-4284-bd60-65af2aad8710 268435456 a6d72ac7690f53be6ae46ba88506bd97302a093f7108472bd9efc3cefda06484 repeat 0
```
