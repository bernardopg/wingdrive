---
id: SRCH-001
title: "Parse search operators with clear errors"
status: To Do
assignee: bernardopg
parent: SRCH-000
priority: Medium
milestone: M5
tags: []
last_updated: 2026-12-14
sprint: S11
whitepaper: Section 4.7
depends_on: [SRCH-004]
---

## Outcome

Translate quoted text, file kind, dates and size into typed filters. Show the resulting scope.

Prerequisites: [SRCH-004](../interface/SRCH-004-expose-optional-semantic-search-in-explorer.md).

## Acceptance test

- [ ] Cover escaped quotes, invalid ranges and conflicting pills. Compare results with the equivalent structured query.

## Engineering notes and existing criteria

## Description

Provide predictable query syntax across existing search paths.

## Acceptance Criteria

- [ ] Cover AND, OR, NOT and quoted phrases with parser tests
- [ ] Preserve filtering, pagination and ranking in direct and background results
