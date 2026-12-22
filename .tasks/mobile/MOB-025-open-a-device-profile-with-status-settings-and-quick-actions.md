---
id: MOB-025
title: "Open a device profile with status, settings and quick actions"
status: To Do
assignee: bernardopg
parent: NET-008
priority: Medium
milestone: M10
sprint: S09
tags: [mobile, android, ios, network, devices, ux]
last_updated: 2026-12-22
whitepaper: Section 6.4
depends_on: [NET-010, NET-012, MOB-022]
---

## Outcome

Each device in the Network tab has a status marker and quick actions. A short tap on its name opens a profile with its alerts, information and settings.

Prerequisites: [NET-010](../core/NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-012](../core/NET-012-give-each-device-one-steady-connection-state-with-a-severity.md), [MOB-022](MOB-022-send-accept-and-decline-drops-on-android-and-ios.md).

## Acceptance test

- [ ] From the Network tab, send a file, open the profile and unpair, each in at most two taps after choosing the device. Destructive actions ask for confirmation.
- [ ] Each severity of [NET-012](../core/NET-012-give-each-device-one-steady-connection-state-with-a-severity.md) shows its colour, a different shape and the reason in text, and the profile offers the matching action.
- [ ] Trust, browse and Wingdrop settings of the profile affect that device only.
- [ ] The row has separate accessible targets of at least 44 pt for the profile and the actions.

## Current state

In 3.17.0 the row shows a green or grey dot, a short tap does nothing and a long press unpairs. The screen folder
`apps/mobile/src/screens/device` exists and should be checked for reuse before adding another screen.

An uncommitted change for this task was present in the shared checkout on 2026-12-22. It has no review, test record or merge yet, so nothing here is checked. It holds a status indicator and an actions sheet only.

## Technical design

Profile sections, in order: alerts with their action; quick actions (send files, browse, reconnect, more); Wingdrop (trusted,
recent drops); information (platform, version, path, latency, last seen, device ID to copy); pairing (repair, unpair).

Disable an action with its reason when it does not apply. Do not hide it. Desktop and web get the same content through [DESK-107](../interface/DESK-107-handle-drops-and-devices-from-one-place-on-desktop-and-web.md).

## Implementation steps

- [x] Map the existing device screen and decide what to reuse
- [x] Add severity and actions to the row
- [ ] Build the profile from the core output, with no severity logic in the client
- [ ] Handle offline devices, removed devices and deep links to an unknown device
- [ ] Test both languages, large text and screen readers on both phones
