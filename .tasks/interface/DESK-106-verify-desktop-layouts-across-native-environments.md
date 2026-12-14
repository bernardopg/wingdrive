---
id: DESK-106
title: Verify desktop layouts across native environments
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

Follow up the Linux Xvfb audit on actual compositors and supported desktop platforms.

## Implementation Steps

Run the same resize and keyboard flows on each native target and record frame timing.

## Acceptance Criteria

- [ ] Check split views, zoom, keyboard access and scaled displays on Wayland and Windows
- [ ] Measure frame pacing outside software rendering
- [ ] Verify cross-window drag and drop and geometry restoration under NAV-000
