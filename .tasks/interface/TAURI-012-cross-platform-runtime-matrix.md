---
id: TAURI-012
title: Runtime Regression Matrix on macOS and Windows
status: Done
assignee: bernardopg
parent: TAURI-000
priority: Medium
milestone: M3
tags: [tauri, testing, ci, macos, windows]
last_updated: 2026-12-08
sprint: S06
---

## Description

Split from TAURI-006 so M1 can close on Linux. Repeat the TAURI-006 checklist on macOS and Windows and capture the result in CI where possible.

## Acceptance Criteria

- [x] TAURI-006 checklist passes on macOS
      (macOS 26.7.3 on Intel, the macbox VM, on the x86_64 `.dmg` of the macOS bundle workflow,
      2026-12-08; findings and fixes under Progress)
- [x] TAURI-006 checklist passes on Windows, on the installed `v3.0.0` (or later) `.exe` and `.msi`
      (Windows 11 round on the installed 3.11.0 `.exe` and `.msi` on 2026-12-02; its faults were
      fixed in #640 to #654 and retested on the installer from `main` (TAURI-021, Done))
- [x] Terminal state captured on macOS and Windows CI runners
      (`macos-bundle.yml` on Apple silicon and Intel and `windows-bundle.yml` start the installed
      app and its daemon and fail if either exits; since 2026-12-08 the macOS job also fails on any
      library outside macOS and the app)

### Windows checks left over from TAURI-016

Each one is covered by unit tests and CI on the runner, but none has been done by hand on a real
Windows machine:

- [x] Copy in WingDrive and paste in Explorer, and the other way round; cut and paste moves the files
- [x] "Open with" and opening files with the default app (CORE-014)
- [x] The daemon service registered through `schtasks` starts at login and stops cleanly
- [x] A named instance (`WINGDRIVE_INSTANCE`) runs next to the everyday WingDrive
- [x] A job that ends in the background shows a toast with the WingDrive logo
      (3.13.1 on Windows 11, 2026-12-08: a 16 GB copy that ends with the window in the tray shows
      "Finished" with the WingDrive name and logo, and it stays in the notification center)
- [x] SmartScreen and Smart App Control behavior on a fresh machine, recorded for REL-001
      (3.13.1 `.exe` marked as downloaded from GitHub, 2026-12-08; details under Progress and in
      REL-001)

## Progress

2026-11-04: TAURI-016 makes the app build, test and open on Windows, so the Windows
round of this matrix can run. The TAURI-006 checklist itself has not run there yet.

2026-11-05: `v3.0.0` publishes the Windows installers, and `windows-bundle.yml` installs each one
on the runner, starts the daemon and the app, waits for the main window and uninstalls. That is
the part of "terminal state captured on CI" that exists for Windows; the checklist above still
needs a person at the machine.

2026-12-02: hand test of the installed 3.11.0 on a Windows 11 Pro (26200) virtual machine with no Visual C++ runtime
(results and screenshots in `/mnt/devcache/vms/logs/win-3.11.0/`, findings in TAURI-021):

- Clipboard: Ctrl+C in WingDrive and paste in Explorer copies (`CF_HDROP`, drop effect 5), Ctrl+X
  moves (drop effect 2); a file copied or cut in Explorer pastes into WingDrive the same way.
- "Open with" lists "Notepad (default)" and opens the file in it.
- The `WingDriveDaemon` task: Settings registers it, `schtasks /End` and `/Run` stop and start the
  daemon, and at login the daemon starts through it with no console window. Uninstalling left the
  task behind; #647 removes it from both uninstallers.
- `wing --instance t1 start` runs a second daemon on port 7135 with its data in
  `.wingdrive\instances\t1`, next to the everyday one; `stop` ends only that one.
- The toast shows with the WingDrive name and icon and stays in the notification center when the
  app calls `show_desktop_notification`. A job that ends while the window is in the tray is still
  to be seen: the 8 GB copy finished before the window was hidden.
- The `.exe` (also as an update over a running daemon) and the `.msi` install, open and uninstall.
- The TAURI-006 checklist ran through the Explorer, Settings, tags, favorites, Recents, Overview,
  Quick Look and the terminal. Its faults were fixed in #640 to #647; the rest are in TAURI-021.

2026-12-08: macOS round on the macbox VM (macOS 26.7.3, Intel, 10 cores, 12 GB). The published
`.dmg` is Apple silicon only, so `macos-bundle.yml` gained an `arch` input and built
`WingDrive-3.13.1-x86_64.dmg` on `macos-15-intel`; releases now ship it too.

- The daemon did not start: `wing` and `wing-daemon` linked Homebrew's
  `/usr/local/opt/xz/lib/liblzma.5.dylib`. The published 3.13.1 Apple silicon image links
  `/opt/homebrew/opt/xz/lib/liblzma.5.dylib` the same way, so it fails on any Mac without
  Homebrew's xz. The CI check let it through because the file exists on the runner. Fixed: `xz2`
  builds liblzma in on macOS and iOS, and the check fails on any library outside macOS and the app.
- With the library pointed at the system copy for the round: the app opened, the daemon started
  and the main window connected. A location added from the CLI appeared live.
- Browsing, the Inspector, grid, list, column and media views with thumbnails, Quick Preview with
  arrow navigation, search in "This Folder" (5 results), Recents, Settings as a native window and
  the Job Manager popover and full screen with the job history all worked.
- New Folder (Cmd+Shift+N) entered rename; Enter renamed a file; copy and paste worked, a 2 GB
  copy finished at once as an APFS clone, so no progress bar showed; delete asked for
  confirmation and moved the file to the Trash.
- Open With: see CORE-014. "TextEdit (default)" comes first, a three-file selection opens in
  TextEdit, and a double click opens the default app.
- Delete made macOS ask to let WingDrive control Finder, because the `trash` crate deletes through
  Finder by default, and the job took 24 s. WingDrive now trashes through NSFileManager, with no
  prompt (checked in the VM).
- Seen, not macOS-specific: the job list shows some copies as `file_copy` and others as
  "File Copy".

2026-12-08: the last two Windows checks, on the installed 3.13.1 (Windows 11 Pro 26200, the test VM).

- Toast: five copies of a 16 GB file ended with the window hidden in the tray. Four showed the
  toast with the WingDrive name and logo, and every one of those stayed in the notification
  center; one started from the CLI. The first copy after installing showed none, and it did not
  happen again after two more installs, so it is left as seen once. The toast said "file_copy"
  because the job list read only Local paths and fell back to the internal job name; the same
  change fixes it (below).
- SmartScreen: the unsigned `WingDrive-3.13.1-x64-setup.exe`, marked as downloaded from the
  GitHub release, opened "Windows protected your PC" with only "Don't run". "More info" shows
  "Unknown publisher" and adds "Run anyway". After that Windows removes the download mark, so
  running the same file again shows nothing.
- Smart App Control was in evaluation mode, as on a new Windows 11 install
  (`VerifiedAndReputablePolicyState` 2): it blocked neither the installer nor the app, and Code
  Integrity logged no block. With Smart App Control on, Windows blocks unsigned apps that have no
  reputation, so a person whose machine turned it on cannot install WingDrive until it is signed
  (REL-001). It was not switched on in the VM: leaving evaluation is one-way, and turning it off
  again could not be undone.
- Job names: copies from the Explorer showed "file_copy" and renames "File Copy" in the job list
  and the toast. Rename, delete and the move into a new folder now pass an action context, and the
  interface reads Physical, Local and Cloud paths, so the list says "Copying 'foto1.jpg'",
  "Renaming 'Album'" or "Deleting 'copia.jpg'".

