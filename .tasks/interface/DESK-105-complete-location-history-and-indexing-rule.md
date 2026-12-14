---
id: DESK-105
title: Complete location history and indexing rule management
status: To Do
assignee: bernardopg
parent: DESK-000
priority: Medium
milestone: M3
tags: []
last_updated: 2026-12-14
sprint: S08
---

## Description

The current service reports only the last run and the host. Extend the API before adding controls.

## Implementation Steps

Define a permission-aware API and a preview of affected entries before exposing more controls.

## Acceptance Criteria

- [ ] Expose paginated per-location job history and verified device permissions
- [ ] Support custom glob rules consistently in scans, live watchers and recovery
- [ ] Offer explicit reconciliation of previously indexed exclusions with a review step
