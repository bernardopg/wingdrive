---
id: INTG-009
title: "Choose photo albums and report upload state"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S16
tags: [integrations, google, photos, ux]
last_updated: 2026-12-14
related_tasks: [CLOUD-004]
whitepaper: Section 4.10
depends_on: [INTG-004]
---

## Outcome

Separate album selection, photo upload and album association. Explain provider limits in the UI.

Prerequisites: [INTG-004](../core/INTG-004-end-to-end-validation-with-real-google-on-every-platform.md).

## Acceptance test

- [ ] Test an interrupted batch, duplicate retry and revoked album access. Show per-item failures and avoid a second upload for a confirmed photo.

## Engineering notes and existing criteria

## Description

The context menu uploads without an album and reports only start and end. The backend already supports albums (`integrations.google.photos.albums`, `new_album_title`).

## Implementation Steps

1. Offer "New album..." and the existing WingDrive albums in the upload submenu.
2. Show per-file progress in the job panel.
3. Let the import pick a destination with the folder picker in one step.

## Acceptance Criteria

- [ ] Uploading into a new or existing album works from the Explorer.
- [ ] Long uploads show progress.
