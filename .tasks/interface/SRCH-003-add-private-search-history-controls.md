---
id: SRCH-003
title: "Control private search history"
status: In Progress
assignee: bernardopg
parent: SRCH-000
priority: Medium
milestone: M5
tags: []
last_updated: 2026-12-20
sprint: S11
whitepaper: Section 4.7
depends_on: [SRCH-004]
---

## Outcome

Offer opt-out, clear and retention controls. Define behavior for locked libraries.

Prerequisites: [SRCH-004](../interface/SRCH-004-expose-optional-semantic-search-in-explorer.md).

## Acceptance test

- [x] Search for a unique marker with history disabled and inspect persisted history after restart. Clear one library without touching another.

## Engineering notes and existing criteria

## Description

Offer recent queries without storing keystrokes in job history.

## Acceptance Criteria

- [x] Allow users to disable and clear history
- [x] Keep libraries separate and support keyboard selection
