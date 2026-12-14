---
id: INTG-031
title: "Distinguish SFTP and SMB connection policies"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S17
tags: [integrations, sftp, smb, network]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Model remote identities, trust prompts, case sensitivity and reconnect behavior by protocol.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] Test two local servers with matching paths. Reject a changed host identity and handle a dropped share without removing the catalog.

## Engineering notes and existing criteria

## Description

DESK-009 mounts SMB and SFTP through GIO/gvfs on Linux. A cross-platform connector through OpenDAL (`services-sftp`) or `smb` crates would make them work on Windows and macOS and in cloud sync.

## Implementation Steps

1. Decide between gvfs (Linux only) and native connectors, recorded with DESK-009.
2. Key-based SFTP and SMB credentials through the framework.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
