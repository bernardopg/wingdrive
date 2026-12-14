---
id: INTG-008
title: "Resume Drive change feeds after disconnect"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S16
tags: [integrations, google, drive, sync, search]
last_updated: 2026-12-14
related_tasks: [CLOUD-004, FILE-003]
whitepaper: Section 4.10
depends_on: [INTG-004]
---

## Outcome

Persist one cursor per account and drive. Reconcile renamed, moved and removed items in search.

Prerequisites: [INTG-004](../core/INTG-004-end-to-end-validation-with-real-google-on-every-platform.md).

## Acceptance test

- [ ] Replay duplicate pages, an expired cursor and offline edits. Compare the final indexed IDs with a fresh listing after resync.

## Engineering notes and existing criteria

## Description

Changes made in Drive appear only after the 30-second listing cache expires and the user refreshes, and Drive files are not in library search because the location is not indexed.

## Implementation Steps

1. Use the Drive changes API (`changes.getStartPageToken`, `changes.list`) per account to invalidate listings and emit resource events.
2. Let cloud sync use the change feed instead of walking the whole folder each run.
3. Index Drive metadata (names, sizes, dates, MIME, MD5) without downloading content, so Drive files appear in search; validate the generic cloud indexer against Drive or add a Drive-specific one.

## Acceptance Criteria

- [ ] A file created in the Drive web UI shows up in an open Explorer tab without a manual refresh.
- [ ] Searching the library finds Drive files by name.
