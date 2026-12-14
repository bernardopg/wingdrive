---
id: DESK-105
title: "Finish scan history and location rule management"
status: To Do
assignee: bernardopg
parent: DESK-000
priority: High
milestone: M3
tags: []
last_updated: 2026-12-14
sprint: S11
whitepaper: Section 6.4
depends_on: [DESK-102]
---

## Outcome

Build on persisted indexing controls. Show the last scan result and the effect of a proposed exclusion before saving.

Prerequisites: [DESK-102](../interface/DESK-102-persist-location-indexing-controls-and-show.md).

## Acceptance test

- [ ] Change and undo an exclusion, restart and rescan. Verify both the file list and history. A failed scan must remain distinguishable from an empty folder.

## Engineering notes and existing criteria

## Description

The current service reports only the last run and the host. Extend the API before adding controls.

## Implementation Steps

Define a permission-aware API and a preview of affected entries before exposing more controls.

## Acceptance Criteria

- [ ] Expose paginated per-location job history and verified device permissions
- [ ] Support custom glob rules consistently in scans, live watchers and recovery
- [ ] Offer explicit reconciliation of previously indexed exclusions with a review step
