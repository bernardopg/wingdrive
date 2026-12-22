---
id: DESK-107
title: "Handle drops and devices from one place on desktop and web"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [desktop, web, wingdrop, devices, ux]
last_updated: 2026-12-22
whitepaper: Section 6.4
depends_on: [NET-010, NET-011]
---

## Outcome

The Wingdrop window lists paired devices with their state, sends by drop or picker, answers offers, follows both directions and manages trusted devices.

Prerequisites: [NET-010](../core/NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](../core/NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md).

## Acceptance test

- [ ] In Tauri and in the browser, send, accept, decline, cancel and trust with keyboard only, and again with the pointer.
- [x] Closing the prompt does not decline without saying so. The offer stays reachable until its deadline.
- [ ] An offer that arrives with the window hidden posts a native notification in Tauri. The browser shows it when the page is open, and the limit is stated.
- [ ] With two clients open, answering in one closes the prompt in the other.

## Current state

PR #776 adds incoming transfers and device permissions to the shared interface. The Escape test closes a prompt,
opens it again from Review and verifies that only an explicit decline rejects the offer. Check native notifications and
two simultaneous clients separately.

## Technical design

- One data hook for drops, shared by the prompt, the window and the job list.
- Device actions (send, browse, settings, repair, unpair) come from one menu used in the sidebar, the overview and the window.
- The browser cannot give a local path to the server. In the web UI, sending picks files the server can read, and an upload from
  the visitor's computer is out of scope. State this in the UI.
- Error text comes from typed reasons. No matching on English messages.

## Implementation steps

- [ ] Move the prompt, window and job rows to the states of [NET-011](../core/NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md)
- [ ] Add the trusted-device list with its warning, and remove the global switch
- [ ] Add the device menu with the severity of [NET-012](../core/NET-012-give-each-device-one-steady-connection-state-with-a-severity.md)
- [ ] Translate all strings into Portuguese and check overflow
- [ ] Test components, then run both hosts with an isolated server
