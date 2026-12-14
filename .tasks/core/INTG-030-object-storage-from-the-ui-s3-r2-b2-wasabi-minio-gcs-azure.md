---
id: INTG-030
title: "Configure object storage in the UI"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: High
milestone: M8
sprint: S17
tags: [integrations, s3, object-storage, gcs, azure]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Expose endpoint, region, bucket and prefix separately. Begin with an isolated S3-compatible fixture and label untested vendors.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] List paginated keys, distinguish a prefix from an object and deny writes outside the selected scope. Reopen the profile without displaying secrets.

## Engineering notes and existing criteria

## Description

CLOUD-003 added these as volumes through OpenDAL with access keys, but they were never validated end to end and do not appear in Settings > Integrations.

## Implementation Steps

1. Move them onto the provider framework with a connection test before saving.
2. Validate each against a real or local endpoint (MinIO in CI).
3. Native Backblaze B2 API where S3 compatibility falls short.
4. Show bucket usage where the service reports it.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
