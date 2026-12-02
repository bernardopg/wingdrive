---
id: TAURI-020
title: Windows runtime acceptance verification (tray, logon, no console)
status: Done
assignee: bernardopg
parent: TAURI-000
priority: High
milestone: M3
sprint: S06
tags: [tauri, windows, verification, gap]
related_tasks: [TAURI-019, TAURI-017, DESK-003]
last_updated: 2026-12-02
---

## Description

TAURI-019 implemented no-console daemon startup, CREATE_NO_WINDOW spawn paths, and tray "Open Logs Folder". Real Windows machine verification is still pending because no Windows machine with the required environment is available in this session.

## Implementation Steps

- [x] On a real Windows machine, verify login starts daemon and WingDrive with no console window.
- [x] Verify closing all WingDrive windows leaves daemon running and tray icon present when "Keep running in background" is enabled.
- [x] Verify tray Quit follows "Keep running" setting.
- [x] Verify "Open Logs Folder" opens the correct logs directory on Windows.
- [x] Verify "Start at login" behavior and scheduled task interaction.

## Acceptance Criteria

- [x] All TAURI-019 acceptance criteria verified on Windows with evidence/screenshots/logs.

## Evidence (2026-12-02)

Installed 3.11.0 on a Windows 11 Pro (26200) virtual machine. Screenshots and notes are in
`/mnt/devcache/vms/logs/win-3.11.0/` (`23-tray-crop.png`, `25-logs-folder-s.png`, `30-after-login.png`,
`45-after-close-keeprunning-off.png`).

- Login: after a restart with automatic login, `WingDrive.exe --hidden` and `wing-daemon.exe` start
  with no window and no console.
- Closing every window with "Keep running in the background" on leaves the app, the daemon and the
  tray icon; with it off, the app and the daemon stop cleanly.
- Tray Quit closes the app; the daemon keeps running while the setting is on.
- "Open Logs Folder" opens `C:\Users\wing\.wingdrive\logs` in Explorer.
- "Start at login" writes and removes `HKCU\...\Run\WingDrive = "...\WingDrive.exe" --hidden`.
  The `WingDriveDaemon` task starts the daemon at login and answers `schtasks /End` and `/Run`.
  Two faults are in TAURI-021: the uninstaller removes the Run value while Settings still shows the
  switch on, and it left the task behind (fixed in #647).

