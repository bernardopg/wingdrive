---
id: TAURI-019
title: Windows daemon runs without a console window, with a tray icon
status: Done
assignee: bernardopg
parent: TAURI-000
priority: High
milestone: M3
sprint: S06
tags: [tauri, windows, daemon, tray]
related_tasks: [TAURI-012, TAURI-016, TAURI-017, DESK-003]
last_updated: 2026-12-02
---

## Description

Reported by the author on 2026-11-15. On Windows, `wing-daemon.exe` opens a terminal window, and
closing it stops WingDrive. On Linux the daemon is a systemd user service with no window.

`wing-daemon` is a console program. The desktop app registers it as the `WingDriveDaemon` scheduled
task (`schtasks`, `apps/tauri/src-tauri/src/main.rs`), and Windows gives a console program started
in the user's session its own console window. The Tauri app itself uses
`windows_subsystem = "windows"`, so only the daemon shows a console.

Expected behavior, like OneDrive, Google Drive, Dropbox or iCloud: the service runs in the background
with no window and a small notification-area icon. The icon opens WingDrive, shows the daemon state
and the background settings, and quits.

## Implementation Steps

- [x] Start the daemon with no console: build `wing-daemon` for Windows as a GUI-subsystem program
      that logs to its log file, or start it with `CREATE_NO_WINDOW`; the scheduled task keeps
      working without a window either way.
- [x] `wing daemon start` and `wing restart` on Windows start it the same way.
- [x] The notification-area icon belongs to the WingDrive app in background mode (DESK-003), which on
      Windows keeps running hidden when "Keep running in the background" is on. Check that the icon,
      its menu and "Start at login" work there, and that the daemon keeps running when the window
      closes.
- [x] Logs reach a file the user can open from the tray menu or Settings, since there is no console. Tray menu already has "Open Logs Folder" (`apps/tauri/src-tauri/src/background.rs`); real Windows verification still pending.

## Acceptance Criteria

- [x] On a real Windows machine, logging in starts the daemon and WingDrive with no console window.
- [x] Closing every WingDrive window leaves the daemon running and the tray icon in place.
- [x] Quitting from the tray stops the app; the daemon follows the "Keep running" setting.

## Progress (2026-11-16, without a Windows machine)

- `wing-daemon` is a GUI-subsystem program in Windows release builds
  (`windows_subsystem = "windows"` in `core/src/bin/daemon.rs`), so the scheduled task and every
  other start open no console. Debug builds keep the console for development, and
  `wing start --foreground` still shows the output through inherited handles.
- The app starts the daemon and `schtasks` with `CREATE_NO_WINDOW`; `wing start` and `wing restart`
  do the same in background mode.
- Console programs the daemon itself runs (`cmd /c ver` for the device info, `git` for the status
  emblems, `ffmpeg`, `ffprobe`, `sharp`) get `CREATE_NO_WINDOW` through
  `wing_core::common::process::hide_console_window`, so a GUI daemon never flashes their windows.
- The tray icon already exists on Windows: `background::create_tray` runs on every platform and
  "Keep running in the background" is on by default, so closing the window leaves WingDrive in the
  notification area with Open, New tab and Quit. Logs are in `%APPDATA%` under the data folder's
  `logs/daemon.log`.
- Left for the author on Windows: the acceptance criteria below with the next release's installer.

## Progress (2026-11-17, without a Windows machine)

- #423: the tray menu has "Open Logs Folder", which opens `<data dir>/logs` with the platform's
  default handler. The tray's "New Tab" used `$HOME`, unset on Windows, and now uses Tauri's home
  folder. The logs item still needs a check on Windows.
- #420: the `WingDriveDaemon` scheduled task definition is written as UTF-16, as it declares, with
  the paths escaped for XML and quoted for the command line (`scheduled_task.rs`, tested on Linux).

## Progress (2026-11-22, code-only)

- Marked "Logs reach a file..." as done in code: tray menu has "Open Logs Folder" (`background.rs`). Remaining acceptance criteria require real Windows runtime verification; recorded as S08 gap `TAURI-020`.

## Verification (2026-12-02, Windows 11 virtual machine)

Checked on the installed 3.11.0 (TAURI-020 has the details):

- After a restart with automatic login, `WingDrive.exe --hidden` and `wing-daemon.exe --data-dir
  C:\Users\wing\.wingdrive` start in the user's session with no window and no console.
- With "Keep running in the background" on, closing every window leaves `WingDrive.exe` and the
  daemon running and the icon in the notification area. A left click opens the window again; the
  menu has Open WingDrive, New Tab, Open Logs Folder and Quit WingDrive.
- Quit WingDrive closes the app and leaves the daemon. With the setting off, closing the last
  window ends the app and the daemon with a clean shutdown and releases the library lock.
- `wing daemon install` answers that it only works on macOS and Linux; on Windows the app's "Start
  at login" and the scheduled task do that job (TAURI-021).

