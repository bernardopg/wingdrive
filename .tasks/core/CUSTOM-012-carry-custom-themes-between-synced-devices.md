---
id: CUSTOM-012
title: Carry custom themes between synced devices
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: Medium
milestone: M11
sprint: S11
tags: [themes, sync]
last_updated: 2026-12-24
---

## Description

The appearance preference can be published to other devices. A custom theme should travel with it.

## Implementation Steps

- [x] Include the custom theme in the published appearance.
- [x] Keep an older device working when it does not know the theme.

## Acceptance Criteria

- [x] A custom theme published on one device can be applied on another
- [x] A device with an older version falls back to the base theme

## Evidence

- `appearance::tests` in `apps/tauri/src-tauri` pass (7 tests, 2026-12-24). Two devices share one folder: a custom theme arrives with its colors, and a later change reaches the other device.
- A file from a newer version gives the brand theme that the custom one starts from. An older version can change the theme without losing the custom one.
- `app_config_action_test` in `core` passes (9 tests).
