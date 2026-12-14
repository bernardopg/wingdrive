---
id: INTG-007
title: "Browse shared Google Drive spaces"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S16
tags: [integrations, google, drive]
last_updated: 2026-12-14
related_tasks: [CLOUD-004]
whitepaper: Section 4.10
depends_on: [INTG-004]
---

## Outcome

Preserve provider IDs and ownership on shared drives and items shared with the user.

Prerequisites: [INTG-004](../core/INTG-004-end-to-end-validation-with-real-google-on-every-platform.md).

## Acceptance test

- [ ] List repeated names under separate owners, paginate and remove access. An inaccessible item cannot appear as a locally deleted file.

## Engineering notes and existing criteria

## Description

`GoogleDriveBackend` only browses My Drive. Many users keep work files in shared drives or in folders shared with them.

## Implementation Steps

1. List shared drives (`drives.list`) and expose each as a top folder, or as its own volume.
2. Add a virtual "Shared with me" folder (`sharedWithMe = true`), read-only for items the user cannot edit.
3. Respect `capabilities` (canEdit, canDelete, canAddChildren) in the backend and the UI.

## Acceptance Criteria

- [ ] Shared drives and shared items browse and copy like My Drive.
- [ ] Actions the user cannot perform are disabled, not failing.
