---
id: DESK-104
title: Distinguish fixed Linux mounts from removable drives
status: In Progress
assignee: bernardopg
parent: DESK-000
priority: High
milestone: M3
tags: []
last_updated: 2026-12-13
---

## Description

The internal NVMe under /mnt offered Eject. Physical hotplug and power-off remain tracked in DESK-099.

## Implementation Steps

Check the disk behind Linux mounts before offering Eject.

## Acceptance Criteria

- [x] Hide eject for internal mounts under /mnt
- [x] Retain external classification for the USB drive

## Evidence

[Linux audit and regression checks](../../docs/ci/desktop-audit.md). Awaiting merge.
