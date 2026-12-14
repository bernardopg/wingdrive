---
id: NAV-002
title: "Preview cross-window drops safely"
status: To Do
assignee: bernardopg
parent: NAV-000
priority: Medium
milestone: M3
tags: []
last_updated: 2026-12-14
sprint: S11
whitepaper: Section 6.4
---

## Outcome

Resolve source and destination libraries before offering a move or copy.

## Acceptance test

- [ ] Drop on a conflict, read-only target and closed window. Cancel preserves both trees and a successful drop emits one operation.

## Engineering notes and existing criteria

## Description

Validate transfers between two independent Explorer windows.

## Acceptance Criteria

- [ ] Respect move and copy modifiers and destination permissions
- [ ] Refresh both views and preserve the source on failure
