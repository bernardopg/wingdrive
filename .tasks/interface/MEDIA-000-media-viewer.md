---
id: MEDIA-000
title: "Keep preview and file identity in sync"
status: To Do
assignee: bernardopg
parent: UI-000
priority: Medium
tags: [media, viewer, photos, videos, partial]
whitepaper: Section 4.1
last_updated: 2026-12-14
milestone: M9
sprint: S18
---

## Outcome

Use the existing viewer and sidecar paths for images, video and unavailable files.

Resume from the evidence below. This work was partially complete in S10 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Switch selections rapidly, revoke access and reopen offline. A stale frame must never appear under a different filename.

## Engineering notes and existing criteria

Quick tag actions and slideshow mode shipped (commits 577c1d56c, f26665d27). Favorite action and Live Photo playback still pending.

## Description

Build a full-screen media viewer for photos and videos with support for navigation, zoom, and metadata display.

## Features

- Photo viewer with zoom/pan
- Video player with controls
- Swipe/arrow navigation between items
- Metadata panel (EXIF, location, tags)
- Quick actions (tag, favorite, share, delete)
- Slideshow mode
- Live Photo support (via reference sidecars)

## Implementation Notes

- Uses platform-appropriate media APIs
- Hardware-accelerated rendering
- Lazy loading for performance
- Keyboard shortcuts for all actions
- Touch gestures on mobile

## Acceptance Criteria

- [x] Open photo in full-screen viewer
- [x] Zoom and pan with mouse/touch
- [x] Navigate with arrow keys or swipe
- [x] Video playback with controls
- [x] Display metadata panel
- [x] Quick tag actions
- [x] Slideshow mode
- [x] Favorite action
- [ ] Live Photo playback
- [x] Smooth transitions between items

## Linux audit (2026-12-13)

A file opened in Quick Preview on Linux was starred in the Inspector and appeared in Favorites. Live Photo playback remains open.
