---
id: SHARE-010
title: "Inspect and revoke existing shares"
status: To Do
assignee: bernardopg
parent: SHARE-000
priority: Medium
tags: [interface, sharing, ui]
milestone: M7
sprint: S15
last_updated: 2026-12-14
whitepaper: Section 5.6
depends_on: [SHARE-009]
---

## Outcome

List active, expired and revoked grants separately. Surface pending remote removal.

Prerequisites: [SHARE-009](../interface/SHARE-009-interface-share-creation.md).

## Acceptance test

- [ ] Revoke offline and restart. Local access remains denied, pending cleanup remains visible and retry does not duplicate records.

## Engineering notes and existing criteria

## Description

Per-Space and global "My Shares" view to inspect, edit, and revoke shares.

## Implementation Steps

1. "Active shares" tab on Space settings
2. Global "Shares" route in settings, listing across all spaces
3. Per-row actions: copy link, edit password/expiry, regenerate token (revoke old, mint new), revoke
4. Show: created date, expiry, last accessed, access count (when wingdrive.app provides them)
5. Sync indicator per row: published / pending / failed (visualizes SHARE-008 state)

## Acceptance Criteria

- [ ] User can see all active shares for a given Space
- [ ] User can revoke a share and the link stops resolving within seconds
- [ ] User can regenerate a token without losing the underlying share
