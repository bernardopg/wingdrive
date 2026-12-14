---
id: RES-000
title: "Keep interactive browsing responsive during background work"
status: To Do
assignee: bernardopg
priority: Medium
tags: [epic, core, performance, mobile]
whitepaper: Section 6.5
milestone: M5
sprint: S07
last_updated: 2026-12-14
---

## Outcome

Define budgets for memory, I/O and foreground latency on reference hardware. Separate mobile and desktop profiles.

## Acceptance test

- [ ] Replay the same browse and cancel flow with and without indexing. Publish latency distributions and document saturation behavior.

## Engineering notes and existing criteria

## Description

This epic covers the implementation of features that ensure WingDrive is a "responsible citizen" on all user devices, especially those with constrained resources like mobile phones and laptops running on battery.
