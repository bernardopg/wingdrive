---
id: DESK-105
title: "Finish scan history and location rule management"
status: In Progress
assignee: bernardopg
parent: DESK-000
priority: High
milestone: M3
tags: []
last_updated: 2026-12-21
sprint: S11
whitepaper: Section 6.4
depends_on: [DESK-102]
---

## Outcome

Build on persisted indexing controls. Show the last scan result and the effect of a proposed exclusion before saving.

Prerequisites: [DESK-102](../interface/DESK-102-persist-location-indexing-controls-and-show.md).

## Acceptance test

- [x] Change and undo an exclusion, restart and rescan. Verify both the file list and history. A failed scan must remain distinguishable from an empty folder.

## Engineering notes and existing criteria

## Description

The current service reports only the last run and the host. Extend the API before adding controls.

## Implementation Steps

Define a permission-aware API and a preview of affected entries before exposing more controls.

## Acceptance Criteria

- [x] Expose paginated per-location job history and verified device permissions
- [x] Support custom glob rules consistently in scans, live watchers and recovery
- [x] Offer explicit reconciliation of previously indexed exclusions with a review step

## Linux verification, 2026-12-21

Run `cargo build --bin wing --bin wing-daemon` and then
`python3 scripts/tests/location_review.py` as an ordinary user. The replay
creates a disposable library. It checks the local RPC against the SQLite
index and the files on disk. It covers stale approval, watcher events,
restart, offline recovery, undo, pagination and directory read failures.

The React tests exercise a zero-file result, a failed older page, editing
after review and unavailable access. The 332 px inspector capture used
simulated responses with the desktop stylesheet. The real daemon ran
separately. Windows and macOS hardware were outside this check.

The final replay passed all six groups. A rule matching every item now
clears the indexed children and keeps the original files on disk. When
a subdirectory was unreadable the scan preserved its indexed contents.
All 11 indexing rule tests passed. Clippy passed with warnings denied
for the core library. PR #754 includes the regression tests.
