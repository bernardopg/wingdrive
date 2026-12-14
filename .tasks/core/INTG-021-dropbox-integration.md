---
id: INTG-021
title: "Add Dropbox with resumable listing"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S17
tags: [integrations, dropbox, oauth]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Implement cursor-based listing and read-only access before enabling writes. Preserve provider case semantics.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] Exercise cursor reset, shared folder access and a case-only rename. Compare one complete listing with incremental results.

## Engineering notes and existing criteria

## Description

Dropbox supports OAuth 2 with PKCE for public clients, so no secret ships in the binary. API v2 offers `content_hash` for change detection, upload sessions for large files and a cursor-based change feed (`list_folder/continue`). OpenDAL's dropbox service is compiled in but needs a pasted refresh token today.

## Implementation Steps

1. Register the WingDrive app in the Dropbox App Console (full Dropbox access), with the loopback redirect.
2. Sign-in with PKCE through the framework; several accounts.
3. Backend over API v2 or OpenDAL with the obtained refresh token; map `content_hash` to `revision`.
4. Large uploads with upload sessions; trash maps to Dropbox's deleted files (restorable).
5. Apply for production status in the Dropbox App Console (needed past 500 users).

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
