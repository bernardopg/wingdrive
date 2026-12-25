---
id: MOB-028
title: Color the folder and device icons with the custom theme on the phones
status: To Do
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [mobile, themes]
last_updated: 2026-12-25
---

## Description

A custom theme can set the colors of folders, files and devices. The desktop shows them. On the phones only the symbols and surfaces change: the folder, drive and device pictures stay violet, because the app uses bundled images. Seen on Android 16 with 3.18.0 while recording the films, with a theme that has gold folders and teal files.

## Implementation Steps

- [ ] Find which picture each list, the location rows and the device rows use
- [ ] Give those pictures the folder, file and device colors of the active theme
- [ ] Keep the original drawing when the theme asks for it

## Acceptance Criteria

- [ ] A theme with gold folders shows gold folders in Browse and in a folder list on Android and iOS
- [ ] WingDrive Dark and WingDrive Light look as before
- [ ] The change shows without a restart
