---
id: FSYNC-000
title: "Deliver a verifiable manual sync workflow"
status: To Do
assignee: bernardopg
priority: Medium
milestone: M4
sprint: S08
tags: [sync, service, epic, index-driven, partial]
whitepaper: Section 4.5
design_doc: docs/core/file-sync.mdx
documentation: docs/core/file-sync.mdx
last_updated: 2026-12-14
depends_on: [FSYNC-003]
---

## Outcome

Separate library metadata replication, single-file fetch and folder mirroring. Start with a reviewable manual run.

Prerequisites: [FSYNC-003](../core/FSYNC-003-sync-service-core.md).

Resume from the evidence below. This work was partially complete in S07 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Demonstrate offline discovery, verified receipt and a second empty plan. A conflict or disconnect preserves both originals and explains the next action.

## Milestone checks

- [ ] Verify single-entry receipt on separate hosts in FSYNC-007. Record metadata replication independently from byte transfer.
- [ ] Prove a stale mirror preview cannot authorize mutations in FSYNC-008. Exercise recovery in FSYNC-009.
- [ ] Deliver manual conduit management in FSYNC-004. Validate unattended triggers separately in FSYNC-005.

The [service design](../../docs/core/file-sync.mdx) separates current local mirror behavior from planned bidirectional and selective modes. A single-file fetch cannot establish that remote mirroring works.

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/FSYNC-000-file-sync-system.md)
