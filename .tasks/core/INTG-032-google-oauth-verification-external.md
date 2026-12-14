---
id: INTG-032
title: "Track Google OAuth verification separately from code"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S16
tags: [integrations, google, oauth, blocked, external]
related_tasks: [INTG-003, CLOUD-004]
last_updated: 2026-12-14
whitepaper: Section 4.10
depends_on: [INTG-001]
---

## Outcome

Document requested scopes, user-facing consent, privacy links and required owner actions. Keep live submission explicit.

Prerequisites: [INTG-001](../core/INTG-001-google-cloud-project-and-oauth-client-bundled-in-release-bui.md).

## Acceptance test

- [ ] Record a dated provider decision or outstanding requirement and show the effect on new users without treating test-account login as approval.

## Engineering notes and existing criteria

## Description

INTG-003 (Google OAuth app verification) requires external Google review/console actions and possibly organization/legal approvals. Not completable in-code-only sessions. Track as S08 external blocker.

## Acceptance Criteria

- [ ] Sensitive/restricted scope verification submitted and approved as required.
- [ ] Production OAuth consent screen and domain verification complete.
- [ ] Evidence linked in task.
