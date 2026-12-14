---
id: INTG-026
title: "Support Box item identities and pagination"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Low
milestone: M8
sprint: S17
tags: [integrations, box, oauth]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Resolve folder IDs independently of names and document enterprise restrictions on access and collaboration.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] Exercise a shared folder, rate-limit response and revoked session. Resume listing without duplicate IDs.

## Engineering notes and existing criteria

## Description

Box API with OAuth 2 (user authentication), upload sessions for files over 50 MB, events API for changes, trash.

## Implementation Steps

1. Register the app in the Box Developer Console.
2. Sign-in, backend, trash and change feed through the framework.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
