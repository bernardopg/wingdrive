---
id: TAURI-021
title: Follow-ups of the 3.11.0 test round on Windows
status: Done
assignee: bernardopg
parent: TAURI-000
priority: Medium
milestone: M3
sprint: S06
tags: [tauri, windows, bug, polish]
related_tasks: [TAURI-012, TAURI-019, TAURI-020, REL-001]
last_updated: 2026-12-02
---

## Description

On 2026-12-02 the installed 3.11.0 went through a hand test on a clean Windows 11 Pro (26200)
virtual machine, with no Visual C++ runtime and a 1280x800 screen: every Settings page and switch,
the Explorer views, the context menu, the clipboard in both directions, the tray, start at login,
the command line and the scheduled task. The blocking and high faults were fixed in their own pull
requests (#640 to #647). This task holds the smaller ones that are still open.

## Implementation Steps

- [x] Thumbnails of videos and PDFs made right after a location is added do not show in the grid
      until the app restarts. F5 and leaving and entering the folder do not help; image thumbnails
      show at once.
- [x] `wing job list` reports a finished `indexer` at 99 and a finished `thumbnail_generation` at 0.
- [x] The "Daemon Did Not Start" screen gives no cause and no path to `daemon.log`. With a missing
      DLL the daemon exits before it logs, so the screen should show the exit code of the process
      (`0xC0000135` meant a missing DLL in 3.11.0).
- [x] After Ctrl+X in WingDrive and a paste in Explorer, the cut stays on the Windows clipboard
      (Explorer does not clear plain `CF_HDROP` data). The next Ctrl+V in WingDrive tries to move a
      file that is gone and fails with "Source file does not exist". Drop sources that no longer
      exist and clear a cut whose files are all gone. The error dialog also shows two "Close"
      buttons.
- [x] On a 1280x800 screen the main window opens taller than the work area, so the status bar and
      the end of the native context menu sit behind the taskbar.
- [x] `daemon.log` gets "Could not keep the modification time of a copy ... The system cannot find
      the file specified" on every move and rename.
- [x] After an uninstall and a new install, Settings shows "Start at login" on, but the
      `HKCU\...\Run\WingDrive` value is gone (the uninstaller removes it). Read the switch from the
      Run value, or write the value again at start when the setting is on.
- [x] Renaming the device in Settings changes the daemon and `wing status` at once; the sidebar of
      the main window keeps the old name until the app restarts.
- [x] With a file selected and the Inspector open in a 1284 px wide window, the last button of the
      top bar is cut at the edge.
- [x] `wing daemon install`, `status` and `uninstall` answer "currently only supported on macOS and
      Linux". The app can register the `WingDriveDaemon` scheduled task; give the command line the
      same path or say in the message that the app does it.
- [x] With "Keep running in the background" off, "Start minimized in the tray" stays on and can
      still be changed. Turn it off and disable it while the window cannot go to the tray.
- [x] Integrations shows "OneDrive, Microsoft account: Not in this build" in the 3.11.0 installer.
      Check that the release build receives `WINGDRIVE_MICROSOFT_CLIENT_ID`. Closed here: the
      secret waits on the Microsoft Entra app registration, tracked in INTG-022.

## Acceptance Criteria

- [x] Each item above is fixed with a regression test, or closed with the reason it stays as it is.
- [x] The fixed items are checked on the Windows virtual machine with an installer built from `main`.

## Notes

The Windows Firewall asks about `wing-daemon.exe` on the first start and shows "Publisher: Unknown".
That one belongs to REL-001 (signing).

## Fixes (2026-12-02)

Fixed in code with a regression test each; the check on the Windows virtual machine is still open.

- Thumbnails: `Thumb` keyed its loaded and failed state by file id, so an on-demand thumbnail that
  failed before its sidecar existed hid the sidecar until a restart. The state is keyed by URL now
  (`Thumb.test.tsx`).
- Job progress: a completed job reports 1.0 (`shown_progress_tests`).
- Daemon screen: `get_daemon_status` returns the exit code and the logs folder; the screen names a
  missing DLL for `0xC0000135` and opens the logs folder (`useDaemonStatus.test.ts`,
  `daemon_exit_tests`).
- Clipboard: the desktop drops clipboard paths that no longer exist, and a cut exported to the
  system that comes back empty is cleared (`keep_existing_tests`, `useClipboard.test.tsx`). The
  error dialog has one "Close" (`FileOperationModal.test.tsx`).
- Window size: the main window is fitted to the monitor's work area at start
  (`a_window_taller_than_the_work_area_shrinks_to_it`).
- Modification time: a source that is gone after a move is skipped
  (`a_renamed_source_leaves_the_destination_time_alone`).
- Start at login: the app writes the login entry again at start when the setting is on.
- Device name: a rename emits a `device` resource event to each open library
  (`renaming_the_device_announces_it_to_open_libraries`, fails without the fix).
- Top bar: the right side gets the width that the left side and the center leave. Reproduced in
  the web UI at 1284 px with a long folder name (`scrollWidth` 954 for 782 px, buttons past the
  edge) and gone with the fix. On Windows the left side was wide because the path bar split paths
  on `/` only and showed `C:\Users\wing\WingTest` as the folder name; `physicalPath.ts` handles
  drive paths for the name and the breadcrumbs (`physicalPath.test.ts`).
- `wing daemon`: `status` and `uninstall` use the `WingDriveDaemon` scheduled task; `install` points
  to "Start at login" in the app (`windows_install_points_at_the_app_and_its_task`).
- Start minimized: the switch is off and disabled without "Keep running in the background", and a
  hidden launch shows the window when there is no tray (`a_login_start_stays_hidden_only_with_the_tray`).
- OneDrive: not a code fault. The repository has no `WINGDRIVE_MICROSOFT_CLIENT_ID` secret, so
  release builds get no client ID. It waits on the Microsoft Entra app registration in INTG-022.

## Retest (2026-12-02)

Same virtual machine, with the NSIS installer from `windows-bundle.yml`: first on `main` at
`0984817`, then on #654 (`cc4ee34`), which is `main` after #653 plus the installer fixes. Every
fixed item passes. The table and the screenshots are in
`/mnt/devcache/vms/logs/win-3.12.0/RESULTADOS.md` on the test host.

- Pass on the first run: thumbnails (W2), job progress (W3), Views icons (W7), cut and paste with
  Explorer (W8), status bar at 1280x800 (W10), modification time (W11), `wing daemon` (W16), device
  name (W18), top bar (W20), pairing dialog (W21), start minimized (W22), "Retry as administrator"
  (W23).
- Failed, then fixed and passed:
  - The daemon screen showed the logs folder but no exit code. The app dropped the process that
    stopped (#653), then wrote the code only after a 600 s wait (#654). It now shows
    `0xC0000135`.
  - The job title read "Copying 'items'": the copy action dispatched its job without an action
    context (#653).
- Start at login (W17) and the task removal on uninstall (W24) pass. The retest found four
  installer faults, fixed in #654:
  - The 32-bit installer did not see the running 64-bit daemon.
  - It did not start the daemon again after the install.
  - "Install as persistent service" failed with "Access is denied" without elevation.
  - The uninstaller left `wing-daemon.exe` and its DLLs while the daemon ran.
- New faults fixed on the way: drive and UNC paths typed in the path bar, and a paste in the
  source folder that skipped every file (#653).
- OneDrive stays in INTG-022.
