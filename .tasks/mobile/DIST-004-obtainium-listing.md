---
id: DIST-004
title: "Document verified Android updates through Obtainium"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S14
tags: [android, distribution, docs, website]
related_tasks: [MOB-019]
last_updated: 2026-12-14
whitepaper: Section 6.4
---

## Outcome

Select the stable APK from the official release, excluding bundles and unrelated artifacts.

## Acceptance test

- [ ] Upgrade a previous installation and compare signer and library identity. Demonstrate that a mismatched signer is rejected.

## Engineering notes and existing criteria

## Description

Obtainium installs and updates APKs straight from GitHub Releases, with no store review. It works
today; it only needs a link and stable asset names.

## Implementation Steps

- [ ] Add an "Add to Obtainium" link (`obtainium://add/https://github.com/bernardopg/wingdrive`) to the website download page and the README
- [ ] Document the APK filter regex for the per-ABI names (MOB-019) and that pre-releases are opt-in
- [ ] Keep the APK asset names stable across releases

## Acceptance Criteria

- [ ] Obtainium installs the latest APK and detects the next release
