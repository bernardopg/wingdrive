# Next work

Use the [milestone progress table](ROADMAP.md#progress) for totals and the [sprint calendar](ROADMAP.md#sprint-calendar) for dates. Change status and priority in each task. The board reads those fields directly.

## First priority

[NET-008](core/NET-008-send-files-between-any-two-paired-devices-with-wingdrop.md) groups WingDrop work under M10. Follow the commitment order in [S08](sprints/S08.md). Keep the two active slots for consent and mobile transfers. Interrupt that queue for data loss or a broken upgrade.

## Get a complete transfer

- [NET-010](core/NET-010-trust-chosen-devices-to-send-without-a-prompt.md) Trust chosen devices to send without a prompt
- [MOB-022](mobile/MOB-022-send-accept-and-decline-drops-on-android-and-ios.md) Send, accept and decline drops on Android and iOS
- [NET-011](core/NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md) Report what a drop is waiting for and let either side stop it
- [NET-009](core/NET-009-repair-pairings-that-only-one-device-remembers.md) Repair pairings that only one device remembers
- [MOB-024](mobile/MOB-024-stop-the-network-tab-from-flickering-on-every-refresh.md) Stop the Network tab from flickering on every refresh
- [NET-012](core/NET-012-give-each-device-one-steady-connection-state-with-a-severity.md) Give each device one steady connection state with a severity
- [MOB-023](mobile/MOB-023-recover-drops-when-the-app-leaves-and-returns-to-the.md) Recover drops when the app leaves and returns to the foreground
- [DESK-107](interface/DESK-107-handle-drops-and-devices-from-one-place-on-desktop-and-web.md) Handle drops and devices from one place on desktop and web

## Make the device checks repeatable

- [MOB-027](mobile/MOB-027-keep-the-test-iphone-and-android-phone-controllable-for-qa.md) Keep the test iPhone and Android phone controllable for QA
- [DEV-009](core/DEV-009-show-the-task-board-from-the-home-server-read-only.md) Show the task board from the home server, read-only
- [DESK-108](interface/DESK-108-resize-both-side-panels-and-keep-the-sidebar-usable-when.md) Resize both side panels and keep the sidebar usable when narrow

## Validate every route and interruption

- [NET-013](core/NET-013-continue-an-accepted-drop-after-a-network-change-or-restart.md) Continue an accepted drop after a network change or restart
- [NET-014](core/NET-014-keep-a-private-history-of-drops-with-their-results.md) Keep a private history of drops with their results
- [NET-015](core/NET-015-receive-drops-on-a-server-without-a-screen.md) Receive drops on a server without a screen
- [CLI-011](core/CLI-011-drive-a-complete-drop-from-the-command-line.md) Drive a complete drop from the command line
- [MOB-025](mobile/MOB-025-open-a-device-profile-with-status-settings-and-quick-actions.md) Open a device profile with status, settings and quick actions
- [MOB-026](mobile/MOB-026-send-to-a-device-from-the-system-share-sheet.md) Send to a device from the system share sheet
- [NET-016](core/NET-016-measure-wingdrop-throughput-and-remove-the-largest-cost.md) Measure Wingdrop throughput and remove the largest cost
- [NET-017](core/NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) Verify Wingdrop in twelve directions on four devices

Use [S09](sprints/S09.md) for the release checks and [S11](sprints/S11.md) for unresolved findings. See the [device matrix](../docs/ci/wingdrop-device-matrix.md) and [audit](AUDIT.md) before updating completion counts.
