---
id: LSYNC-027
title: "Shorten the first sync and the catch-up on a phone"
status: To Do
assignee: bernardopg
parent: LSYNC-000
priority: Medium
milestone: M7
sprint: S10
tags: [sync, mobile, performance]
related_tasks: [LSYNC-026, MOB-030]
last_updated: 2026-12-27
---

## Description

Measured on 2026-12-27 with 3.19.0 on a Moto G7 (development build of the app, core built with the `mobile-dev` profile) and a library of 18,536 entries:

| Step | Phone | Computer (homelab) |
|---|---|---|
| First sync | about 50 entries per second, one full pass 7 min 23 s | about 90 s |
| A live change after the pass | 0.5 to 0.9 s | below 2 s |
| One new file after the app was opened again | 3 min 50 s | not measured |

- A live change waits until the running pass ends.
- Opening the app again costs minutes for a single new file. Phones close apps often, so this is the usual case.
- Nothing was lost: the phone had every entry in the end, also after the first sync was interrupted.

## Implementation Steps

- [ ] Measure where the time goes: network, SQLite commits, closure table, or the walk over unchanged rows
- [ ] Continue from the last watermark when the app opens again
- [ ] Apply live changes while a pass runs
- [ ] Show the progress of the pass on the phone

## Acceptance Criteria

- [ ] One new file shows up in less than 10 seconds after the app was opened again, in a library of 18,000 entries
- [ ] The first sync of that library takes less than 3 minutes on the same phone
- [ ] A change made during the first sync arrives before it ends
