---
id: CUSTOM-001
title: Open in the WingDrive Dark and Light brand themes
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [themes, brand]
last_updated: 2026-12-24
---

## Description

The default dark theme was a blue palette that matched neither the logo nor wingdrive.org. The ids `dark` and `light` now hold the brand palettes, so a profile that used `dark`, `light` or `system` gets them with no migration. The old palettes stay as `classic-dark` and `classic-light`.

## Implementation Steps

- [x] Write the two palettes from the colors of the website.
- [x] Keep one definition of the default variables for desktop and web.
- [x] Move the old palettes to `classic-dark` and `classic-light`.
- [x] Open new profiles in WingDrive Dark.
- [x] Name both themes as the defaults in Settings, Appearance.

## Acceptance Criteria

- [x] A new profile opens in WingDrive Dark on desktop and web
- [x] `system` follows the computer between WingDrive Dark and WingDrive Light
- [x] A profile saved with `dark` or `light` opens in the brand theme, and Classic is selectable
- [x] The core and the interface accept the same list of themes, checked by a test

## Evidence

- `cargo test -p wing-core --lib theme` and `packages/interface/src/theme/themes.test.ts` keep one list of themes in the core, the interface and the tokens.
- Runtime check on 2026-12-24 with an isolated `wing-server`: a new profile opens with `--color-app` `#0f0a1f`; `system` gives `#fff` with a light desktop and `#0f0a1f` after the desktop changes to dark; `classic-light` is selectable.
