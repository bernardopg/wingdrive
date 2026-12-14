---
id: INTG-029
title: "Evaluate Proton Drive interoperability"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Low
milestone: M8
sprint: S17
tags: [integrations, proton, encryption]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Confirm a supported integration path and model locked, unlocked and signed-out states before claiming support.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] Use disposable encrypted fixtures. Demonstrate revocation and relock, or record the missing provider capability and keep the option unavailable.

## Engineering notes and existing criteria

## Description

Proton Drive is end-to-end encrypted and Proton is publishing official SDKs. There is no stable public API for third parties yet.

## Implementation Steps

1. Track Proton's SDK release and terms.
2. Prototype once an official SDK allows third-party clients.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
