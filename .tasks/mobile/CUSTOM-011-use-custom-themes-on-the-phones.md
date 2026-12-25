---
id: CUSTOM-011
title: Use custom themes on the phones
status: In Progress
assignee: bernardopg
parent: CUSTOM-000
priority: Medium
milestone: M11
sprint: S11
tags: [themes, mobile]
last_updated: 2026-12-24
---

## Description

The core already stores custom themes. The phones need runtime colors to show them.

## Implementation Steps

- [x] Move the phone colors to runtime variables.
- [x] List the custom themes in the phone settings.
- [x] Offer WingDrive Light on phones.

## Acceptance Criteria

- [ ] A custom theme can be chosen on Android and iOS
- [x] WingDrive Light is readable on every phone screen
- [x] Changing the theme does not restart the app

## Evidence

- iPhone XS with iOS 18.7, 3.18.0 build of 2026-12-24: a theme file imported from Files applied at once on every screen. Deleting it went back to the base theme. Overview, Browse, Network, Jobs, libraries, Settings, the file list and its menus are readable in WingDrive Light.
- Moto G7: the same screens are readable in WingDrive Light and Dark.
- `bun test src` in `apps/mobile`: 324 pass. `Appearance screen` covers the choice, import and deletion of a custom theme.

## Remaining

- Import a custom theme on an Android phone. The build is ready, and the phone was not free on 2026-12-24.
