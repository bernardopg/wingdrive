---
id: CUSTOM-006
title: Choose the colors of icons and symbols
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [themes, icons]
last_updated: 2026-12-24
---

## Description

Folder and drive icons are images with a fixed blue, and interface symbols copied the text color. Both now have their own colors in a theme.

## Implementation Steps

- [x] Add colors for symbols, active symbols, sidebar symbols, folders, files and drives.
- [x] Recolor the icon images on the device and keep their shading.
- [x] Keep the original art as a choice.

## Acceptance Criteria

- [x] Folders, drives and symbols change color in the Explorer, the sidebar, the inspector and the overview
- [x] A folder with 1,000 icons scrolls as before, with each image recolored once
- [x] A brand or file type logo keeps its own colors

## Evidence

- `theme.test.ts` covers which icons take a color, the shading, the symbols that stay white and the logos that stay as they are.
- Runtime check with a folder of 1,000 folders, archives and documents: 240 frames while scrolling, median 16.7 ms, 95th percentile 16.8 ms, and 12 images recolored in total.
