---
id: NET-014
title: "Keep a private history of drops with their results"
status: To Do
assignee: bernardopg
parent: NET-008
priority: Medium
milestone: M10
sprint: S09
tags: [networking, wingdrop, history, privacy]
last_updated: 2026-12-22
whitepaper: Section 7
depends_on: [NET-011]
---

## Outcome

The user finds what arrived, from whom, where it was saved and what failed, after closing the app.

Prerequisites: [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md).

## Acceptance test

- [ ] Send, receive, decline, cancel and fail one drop each, restart and find five correct entries on each device.
- [ ] A partial drop lists the files that arrived and the ones that did not, and can send only the missing ones.
- [ ] Clearing the history removes the entries and no file. History is never synced to another device.

## Current state

Ended drops are not recorded outside the job log. The receiver has no list of past drops.

## Technical design

- Store a bounded history on the device, outside the synced library data: direction, peer, times, result, counts,
  destination and per-file outcome. Suggested limit: 500 drops or 90 days, whichever comes first.
- Do not store contents or previews. Keep file names out of `info` logs.
- Opening an entry reveals the file when it still exists, and says when it was moved or deleted.

## Implementation steps

- [ ] Add storage with the limit, and a paged query
- [ ] Record both directions at every ending, including crashes found at startup
- [ ] Add retry of the missing files and clear history
- [ ] Show the history in desktop, mobile and CLI
