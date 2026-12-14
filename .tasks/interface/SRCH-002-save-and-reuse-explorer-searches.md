---
id: SRCH-002
title: "Restore saved searches per library"
status: To Do
assignee: bernardopg
parent: SRCH-000
priority: Medium
milestone: M5
tags: []
last_updated: 2026-12-14
sprint: S11
whitepaper: Section 4.7
depends_on: [SRCH-001]
---

## Outcome

Persist the typed query, scope and sorting with a versioned definition.

Prerequisites: [SRCH-001](../interface/SRCH-001-support-search-operators-in-explorer.md).

## Acceptance test

- [ ] Restart, switch libraries and remove a saved root. A missing scope prompts repair without broadening the query.

## Engineering notes and existing criteria

## Description

Persist a search and its scope and filters within its library.

## Acceptance Criteria

- [ ] Create, rename and remove a saved search
- [ ] Restore a query after restart and explain unavailable scopes
