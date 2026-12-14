---
id: NET-003
title: "Receive from an unpaired nearby device with consent"
status: To Do
assignee: bernardopg
parent: NET-000
priority: Medium
tags: [networking, wingdrop, sharing, p2p]
whitepaper: Section 4.5
milestone: M4
sprint: S09
last_updated: 2026-12-14
depends_on: [FSYNC-007]
---

## Outcome

NET-005 already handles paired peers. Limit the new flow to short-lived local discovery, explicit identity confirmation and a single offered transfer.

Prerequisites: [FSYNC-007](../core/FSYNC-007-two-host-fetch.md).

## Acceptance test

- [ ] Test accept, decline, expiry and retry with two unpaired devices. Decline writes nothing and acceptance grants no library access or permanent pairing.
