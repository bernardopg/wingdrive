---
id: TAURI-021
title: Follow-ups of the 3.11.0 test round on Windows
status: To Do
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

- [ ] Thumbnails of videos and PDFs made right after a location is added do not show in the grid
      until the app restarts. F5 and leaving and entering the folder do not help; image thumbnails
      show at once.
- [ ] `wing job list` reports a finished `indexer` at 99 and a finished `thumbnail_generation` at 0.
- [ ] The "Daemon Did Not Start" screen gives no cause and no path to `daemon.log`. With a missing
      DLL the daemon exits before it logs, so the screen should show the exit code of the process
      (`0xC0000135` meant a missing DLL in 3.11.0).
- [ ] After Ctrl+X in WingDrive and a paste in Explorer, the cut stays on the Windows clipboard
      (Explorer does not clear plain `CF_HDROP` data). The next Ctrl+V in WingDrive tries to move a
      file that is gone and fails with "Source file does not exist". Drop sources that no longer
      exist and clear a cut whose files are all gone. The error dialog also shows two "Close"
      buttons.
- [ ] On a 1280x800 screen the main window opens taller than the work area, so the status bar and
      the end of the native context menu sit behind the taskbar.
- [ ] `daemon.log` gets "Could not keep the modification time of a copy ... The system cannot find
      the file specified" on every move and rename.
- [ ] After an uninstall and a new install, Settings shows "Start at login" on, but the
      `HKCU\...\Run\WingDrive` value is gone (the uninstaller removes it). Read the switch from the
      Run value, or write the value again at start when the setting is on.
- [ ] Renaming the device in Settings changes the daemon and `wing status` at once; the sidebar of
      the main window keeps the old name until the app restarts.
- [ ] With a file selected and the Inspector open in a 1284 px wide window, the last button of the
      top bar is cut at the edge.
- [ ] `wing daemon install`, `status` and `uninstall` answer "currently only supported on macOS and
      Linux". The app can register the `WingDriveDaemon` scheduled task; give the command line the
      same path or say in the message that the app does it.
- [ ] With "Keep running in the background" off, "Start minimized in the tray" stays on and can
      still be changed. Turn it off and disable it while the window cannot go to the tray.
- [ ] Integrations shows "OneDrive, Microsoft account: Not in this build" in the 3.11.0 installer.
      Check that the release build receives `WINGDRIVE_MICROSOFT_CLIENT_ID`.

## Acceptance Criteria

- [ ] Each item above is fixed with a regression test, or closed with the reason it stays as it is.
- [ ] The fixed items are checked on the Windows virtual machine with an installer built from `main`.

## Notes

The Windows Firewall asks about `wing-daemon.exe` on the first start and shows "Publisher: Unknown".
That one belongs to REL-001 (signing).
