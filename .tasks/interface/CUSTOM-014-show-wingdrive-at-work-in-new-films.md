---
id: CUSTOM-014
title: Show WingDrive at work in new films
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S09
tags: [docs, brand, website]
last_updated: 2026-12-25
---

## Description

The films on the website and in the README show an old blue theme and little of the product. New films show the app in real use, with a phone, a laptop, a server and a drive working together.

## Implementation Steps

- [x] Make films of different lengths and shapes: the main one, Wingdrop, themes, a vertical cut and a silent loop.
- [x] Use only real screens with sample data, in the brand themes.
- [x] Replace the films on the home page, in both READMEs and in the media kit.
- [x] Send old film addresses to the new files.

## Acceptance Criteria

- [x] No page or README links to a film in the old theme
- [x] No frame shows a real name, address, account or device id
- [x] The home page shows every film on a wide window and on a phone

## Evidence

- Five films and a loop, 36 MB in total: H.264, faststart, -14 LUFS, a poster for each.
- The Wingdrop scenes come from two isolated servers. The photo arrived with the same SHA-256.
- `bun run build` made 89 pages. The section was checked at 1400 px and 400 px in English and Portuguese.

### Second edit, 2026-12-25

- The first edit showed phones only as 3D props and one transfer of 83 KB. The new films show the Android app in use, transfers of up to 798 MB with progress, and a theme change on Android and iPhone.
- 42, 24, 24 and 18 s, and a loop of 6.5 s. 34 MB in total, 60 fps, -14 LUFS, title contrast of at least 5:1.
- The hashes of the recorded transfers match. The transfer scenes are time lapse, so they do not show the real speed. The
  phone in them is an Android phone. The way from the phone to the laptop in the main film is a 3D illustration, and so are the devices around the screens.
- The recording found two bugs, now tasks: the icon colors on the phones, and the Media view in a narrow window.
