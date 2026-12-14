---
id: ADAPT-011
title: "Import browser history and bookmarks by profile"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, browser, chrome]
depends_on: [ADAPT-004, ADAPT-008]
last_updated: 2026-12-14
whitepaper: Section 6.8
---

## Outcome

Read a consistent copy of the selected Chromium profile. Keep visits and bookmark nodes distinct.

Prerequisites: [ADAPT-004](../adapters/ADAPT-004-store-backend.md), [ADAPT-008](../adapters/ADAPT-008-developer-guidelines-and-template.md).

## Acceptance test

- [ ] Test a locked database, duplicate URLs, private exclusions and incremental reruns. Confirm the original profile files are unchanged.

## Engineering notes and existing criteria

## Description

Merge the `chrome-history` and `chrome-bookmarks` prototypes into one adapter for Chrome, Chromium,
Brave, Edge and Vivaldi, with every profile detected per platform. The History database is locked
while the browser runs, so read a copy.

## Implementation Steps

- [ ] Profile detection for Linux, macOS and Windows
- [ ] Read a copy of the locked History SQLite
- [ ] Bookmarks with folder paths

## Acceptance Criteria

- [ ] Lives in `bernardopg/wingdrive-adapters` under `adapters/<id>/`, created from the template (ADAPT-008), with README, license, icon and tests
- [ ] Published through a reviewed pull request that Wingbot's checks (ADAPT-007) pass, like any third-party adapter
- [ ] Installs from the store in the desktop app and from `wing adapters install <id>`
- [ ] Defaults: the source path or account is detected on Linux and macOS (and Windows once ADAPT-002 lands); a wrong value fails `sources.create` with a message that names the field
- [ ] Declares only the permissions it uses (ADAPT-009); runs with network off unless it declares hosts
- [ ] Sync is incremental: a second run with no changes writes nothing new, a changed item is updated in place, and an item removed upstream is removed from the source
- [ ] Items show in Sources > source > items with title, subtitle, date and preview, and are found by the library search
- [ ] Script tests with fixtures cover parsing, cursors, deletions and malformed input, and the contract harness (ADAPT-003) passes in the adapter's CI
- [ ] Real proof on the author's machine: install from the store, sync of real data with item counts, second run idempotent, items opened in the desktop app (screenshot in the PR)
- [ ] Store listing on wingdrive.org/adapters and a user page (EN and PT) with setup, what is indexed and privacy notes
