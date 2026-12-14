---
id: INTG-027
title: "Respect pCloud account regions"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Low
milestone: M8
sprint: S17
tags: [integrations, pcloud, oauth]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Bind each account to its approved regional endpoint and isolate caches by provider identity.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] Simulate two regions and an invalid redirect. No authentication material may cross an unapproved endpoint.

## Engineering notes and existing criteria

## Description

pCloud has an OAuth 2 API with separate US and EU data regions, checksums and a diff API for changes.

## Implementation Steps

1. Register the app with pCloud.
2. Handle the account's region host.
3. Backend, trash (rewind) and change feed.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
