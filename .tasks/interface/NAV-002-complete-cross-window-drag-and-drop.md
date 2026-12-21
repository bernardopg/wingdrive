---
id: NAV-002
title: "Preview cross-window drops safely"
status: In Progress
assignee: bernardopg
parent: NAV-000
priority: Medium
milestone: M3
tags: []
last_updated: 2026-12-21
sprint: S11
whitepaper: Section 6.4
---

## Outcome

Resolve source and destination libraries before offering a move or copy.

## Acceptance test

- [x] Drop on a conflict, read-only target and closed window. Cancel preserves both trees and a successful drop emits one operation.

## Engineering notes and existing criteria

## Description

Validate transfers between two independent Explorer windows.

## Acceptance Criteria

- [x] Respect move and copy modifiers and destination permissions
- [x] Refresh both views and preserve the source on failure

## Verification on 2026-12-21

Dragged between two GTK Explorer windows on Xvfb. One copy job completed and both SHA-256 values matched. Escape kept both conflicting versions, and a read-only target rejected the drop. windowDrop.test.ts and FileOperationModal.test.tsx cover source closure, library change, duplicate Enter and cancellation during permission checks.
