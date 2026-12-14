---
id: DESK-101
title: Repair stale FTS5 tokens after rename and delete
status: In Progress
assignee: bernardopg
parent: DESK-000
priority: High
milestone: M3
tags: []
last_updated: 2026-12-13
---

## Description

The Linux USB audit reproduced matches on obsolete names in direct searches, background jobs and Explorer.

## Implementation Steps

Use the old token values in FTS5 triggers and rebuild once on upgrade.

## Acceptance Criteria

- [x] Rebuild existing external content indexes transactionally
- [x] Verify rename, extension change and deletion against FTS5 integrity checks
- [x] Verify offline changes on NTFS

## Evidence

[Linux audit and regression checks](../../docs/ci/desktop-audit.md). Awaiting merge.
