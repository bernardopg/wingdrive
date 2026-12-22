---
id: MOB-024
title: "Stop the Network tab from flickering on every refresh"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [mobile, android, ios, network, ux, bug]
last_updated: 2026-12-22
whitepaper: Section 6.4
---

## Outcome

The Network tab stays still while it keeps itself current. The spinner appears only when the user pulls to refresh.

## Acceptance test

- [ ] Leave the tab open for 5 minutes on both phones with stable devices. A screen recording shows no spinner, no layout shift and no change in the rows.
- [ ] Pull to refresh shows the spinner until the request ends, and an error keeps the last list visible with a notice.
- [ ] A device that connects or drops changes its row within 5 s.

## Current state

`apps/mobile/src/screens/network/NetworkScreen.tsx` polls two queries every 5 s and passes
`status.isRefetching || devices.isRefetching` to `RefreshControl`, so every automatic refresh shows the spinner. This matches
the reported flicker on both phones. It was found by reading the code and not confirmed on a device.

## Technical design

- Separate the user's refresh from background fetches with local state.
- Keep previous data, and keep row identity by device ID and order stable.
- Replace the 5 s poll with the change event of [NET-012](../core/NET-012-give-each-device-one-steady-connection-state-with-a-severity.md) plus a slow safety poll. Pause it when the tab or app is hidden.
- Search the other tabs for the same `isRefetching` pattern.

## Implementation steps

- [ ] Record the current behaviour on both phones as the baseline
- [ ] Fix the spinner condition and add a test that a background fetch does not set it
- [ ] Check that unchanged data does not render the rows again
- [ ] Fix the same pattern in the other mobile screens and list them here
- [ ] Record again on both phones
