---
id: CUSTOM-010
title: Bring the brand themes to the phone apps
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [themes, brand, mobile]
last_updated: 2026-12-27
---

## Description

The phone apps draw from their own copy of the blue palette and only have a dark theme in practice.

## Implementation Steps

- [x] Generate the phone palette from the same colors as desktop.
- [x] Replace fixed colors in the phone screens.
- [x] Check contrast with the same limits.

## Acceptance Criteria

- [x] Both phone apps open in WingDrive Dark
- [x] The phone palette and the desktop palette come from one source, checked by a test
- [x] Splash, icon background and system bars use the brand background

## Evidence

- `apps/mobile/src/theme/palette.test.ts` compares the phone palette with `dark.css` of the desktop, token by token, runs the same contrast rules on it, and checks the background of the Expo config, the Android splash, window and icon, and the iOS launch screen.
- `apps/mobile/src/theme/fixedColors.test.ts` fails when a screen writes a fixed color or names a color token that does not exist.
- Android: a new install on a disposable emulator on 2026-12-24. The store and website images come from that run.
- iOS: a debug build in the iOS 27.2 simulator on 2026-12-24. The launch background, Overview, Browse, Network, Settings and the app icon use the brand colors.
- The simulator kept a library from 2026-12-15. Its wing is still blue, because a wing keeps the color saved when it was created. New libraries start with the brand violet.
- On an iPhone XS, 3.19.0 opens in WingDrive Dark (2026-12-27). The other themes were not checked there.
- Seen in the same run and not part of this task: networking did not start in the simulator ("Networking not initialized"). The cause is not known.
