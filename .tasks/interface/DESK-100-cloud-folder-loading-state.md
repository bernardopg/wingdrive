---
id: DESK-100
title: Cloud folders show a loading state instead of "0 files"
status: Done
assignee: bernardopg
priority: Low
milestone: M5
sprint: S07
tags: [desktop, explorer, cloud, ux]
related_tasks: [CLOUD-004, INTG-004]
last_updated: 2026-12-09
---

## Description

In the packaged 3.13.1 desktop app on Windows (2026-12-08), opening the Google Drive location
showed an empty view with "0 files" in the status bar for several seconds, then the five items.
A slow cloud listing looks like an empty folder.

## Acceptance Criteria

- [x] While a cloud listing is in flight, the Explorer shows a loading state and the status bar
      does not say "0 files".
- [x] An empty cloud folder still says it is empty once the listing returns.

## Log

- 2026-12-09: done. Grid and list views show "Loading…" in the middle and the status bar says
  "Loading…" until the first answer for the folder arrives. After that the counts come back,
  "0 files" included for an empty folder. Checked on an isolated `wing-server` of the branch with
  the OneDrive root, the listing request held for 4 seconds by Playwright: "Loading…" while it
  waited, then "10 folders".
