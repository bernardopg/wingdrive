---
id: INTG-024
title: "Provide a portable WebDAV baseline"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: High
milestone: M8
sprint: S17
tags: [integrations, webdav, self-hosted]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Map collection discovery, escaped paths, ETags and conditional writes to provider capabilities.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] Use a local DAV fixture with spaces and Unicode names. Force a stale ETag, assert conflict and compare the remote bytes.

## Engineering notes and existing criteria

## Description

Many services and NAS devices speak WebDAV: Koofr, Yandex Disk, Seafile, Synology, QNAP, Box (legacy), 4shared. A generic connector with URL, user and password covers them.

## Implementation Steps

1. Connector with server URL, user and password or app password; test the connection before saving.
2. Shares the WebDAV backend with INTG-023.
3. Document tested services and their URLs.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
