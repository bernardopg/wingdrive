---
id: NAV-001
title: "Restore window geometry on available monitors"
status: In Progress
assignee: bernardopg
parent: NAV-000
priority: Medium
milestone: M3
tags: []
last_updated: 2026-12-21
sprint: S11
whitepaper: Section 6.4
---

## Outcome

Save bounds per window and constrain restoration to the current work area.

## Acceptance test

- [ ] Disconnect a monitor and change scaling before restart. Every title bar remains reachable and maximize state survives.

## Engineering notes and existing criteria

## Description

Persist window placement separately from tab navigation.

## Acceptance Criteria

- [x] Restore size and position after restart
- [x] Fit a restored window to the available display after disconnecting a monitor

## Verification on 2026-12-21

The native host persists normal bounds and maximize state per window. Restarted Weston with a different scale and verified the title bar and controls at 1440 × 900 and 1040 × 720. geometry.test.js covers a missing screen, negative origins, offsets and corrupt dimensions. Physical monitor removal remains unverified.
