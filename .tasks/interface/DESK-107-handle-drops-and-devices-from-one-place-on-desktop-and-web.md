---
id: DESK-107
title: "Handle drops and devices from one place on desktop and web"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [desktop, web, wingdrop, devices, ux]
last_updated: 2026-12-24
whitepaper: Section 6.4
depends_on: [NET-010, NET-011]
---

## Outcome

The Wingdrop window lists paired devices with their state, sends by drop or picker, answers offers, follows both directions and manages trusted devices.

Prerequisites: [NET-010](../core/NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](../core/NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md).

## Acceptance test

- [x] In Tauri and in the browser, send, accept, decline, cancel and trust with keyboard only, and again with the pointer.
- [x] Closing the prompt does not decline without saying so. The offer stays reachable until its deadline.
- [x] An offer that arrives with the window hidden posts a native notification in Tauri. The browser shows it when the page is open, and the limit is stated.
- [x] With two clients open, answering in one closes the prompt in the other.

## Evidence

Delivered on 2026-12-24, on top of the first part in PR #776.

- One hook, `useDrops`, reads the drops of both directions. The prompt, the Wingdrop window, the settings and the job rows use it,
  so an answer given anywhere shows everywhere. Error text comes from the typed cause.
- `useDeviceActions` builds the device menu for the sidebar, the Overview and the Wingdrop window.
- The web UI has the page at `/wingdrop`. It picks files on the server and says that it does not upload from the visitor's computer.
- The window opens on the paired devices when there is one. Before, the desktop opened on sending without pairing, which hid the
  offers.
- A fault found while testing by keyboard is fixed: the trust switch lost the focus while it saved.

Runtime checks on Linux with two isolated instances, once by keyboard only and once by pointer:

| Host | Checked |
| --- | --- |
| Web, English and Portuguese | Accept, decline, Escape, trust from the prompt and from the list, revoke, stop, send, cancel while waiting and while sending, device menu, overflow. A second browser closed its prompt after each answer. |
| Tauri under Xvfb | The same actions, sending through the native file picker. The main window and the Wingdrop window close each other's prompt. |
| Tauri, all windows hidden | One native notification per offer. Its action opens the window with the prompt, and the offer can be accepted. |

Dropping files on the window is covered by component tests, not by a real drag from a file manager. Windows and macOS were
not run. The full Rust suites of the network, CLI and Tauri crates, clippy, the typecheck and the interface and mobile tests pass.

## Technical design

- One data hook for drops, shared by the prompt, the window and the job list.
- Device actions (send, browse, settings, repair, unpair) come from one menu used in the sidebar, the overview and the window.
- The browser cannot give a local path to the server. In the web UI, sending picks files the server can read, and an upload from
  the visitor's computer is out of scope. State this in the UI.
- Error text comes from typed reasons. No matching on English messages.

## Implementation steps

- [x] Move the prompt, window and job rows to the states of [NET-011](../core/NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md)
- [x] Add the trusted-device list with its warning, and remove the global switch
- [x] Add the device menu with the severity of [NET-012](../core/NET-012-give-each-device-one-steady-connection-state-with-a-severity.md)
- [x] Translate all strings into Portuguese and check overflow
- [x] Test components, then run both hosts with an isolated server
