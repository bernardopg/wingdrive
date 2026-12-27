---
id: DEV-012
title: "Merge a pull request that got a push while it was merging"
status: Done
assignee: bernardopg
parent: DEV-000
priority: Low
milestone: M3
sprint: S11
tags: [ci, bug]
related_tasks: [DEV-005]
last_updated: 2026-12-27
---

## Description

#843 stayed open on 2026-12-27 with every check green. A push landed five seconds before GitHub merged, so GitHub turned auto-merge off with the reason `not_mergeable`. `scripts/release/auto_merge.py` took that for a person who holds the pull request, and never turned it on again.

## Implementation Steps

- [x] Read the last auto-merge event, and turn auto-merge on again when GitHub itself turned it off (#846)

## Acceptance Criteria

- [x] A hold by a person still holds: unit test for both cases
- [x] Against real pull requests, #843 reads as dropped by GitHub and #842 does not
