---
id: MEDIA-001
title: "Play paired photo and motion assets"
status: To Do
assignee: bernardopg
parent: MEDIA-000
priority: Medium
milestone: M9
tags: []
last_updated: 2026-12-14
sprint: S18
whitepaper: Section 4.1
depends_on: [VSS-002]
---

## Outcome

Associate the still image and motion file by identity and metadata. Offer a still fallback when motion cannot decode.

Prerequisites: [VSS-002](../core/VSS-002-job-system-integration.md).

## Acceptance test

- [ ] Test matching and mismatched pairs, missing video and keyboard playback. Closing preview releases handles for immediate rename.

## Engineering notes and existing criteria

## Description

Use the video sidecar linked by VSS-003 when available.

## Acceptance Criteria

- [ ] Play and stop the paired motion clip
- [ ] Keep still image preview available if the clip is missing
