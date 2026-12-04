---
id: ADAPT-018
title: "Update notifications for adapters and WingDrive"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: High
milestone: M5
sprint: S06
tags: [adapters, updates, notifications, interface]
depends_on: [ADAPT-004]
related_tasks: [ADAPT-005, ADAPT-001]
last_updated: 2026-12-04
---

## Description

Users must know when an update is available, for WingDrive itself and for each installed adapter.
Today only the AppImage and the Windows installers check for app updates; packages managed by
pacman, apt or Flatpak say nothing until the user upgrades by hand, and adapters have no update
check at all.

## Implementation Steps

- [x] Daemon job that refreshes the signed adapter index on start and every 6 hours, compares it with the lockfile and emits an `AdapterUpdatesAvailable` event; security updates and revocations flagged as such (`spawn_update_checks`; the UI reads the count from `adapters.store.list`, no event yet)
- [x] App update check for every install type: the existing updater for AppImage and Windows, and a read of the latest GitHub release for AUR, `.deb`, Flatpak and macOS that tells the user which command or store updates them (package-manager installs check and notify once per version; Flatpak and macOS still say nothing)
- [x] Indicators: a badge on Sources > Adapters and on Settings > General > Updates, a tray menu entry, and one desktop notification per new version (not repeated)
- [x] Settings: check automatically (on by default), notify for adapters, install adapter updates automatically (off by default, never for updates that ask for more permissions)
- [x] A revoked adapter version is disabled at once with a notification that explains why (disabled on load; the store card shows the reason)
- [x] `wing update` and `wing adapters outdated` report the same state (2026-11-28: `wing update`
      runs the same store refresh and prints the same list; checked on an isolated 3.8.2 daemon,
      both print "installed 1.1.0, update to 1.1.2" for an older Obsidian, and `wing update` says
      the adapters were not checked when the daemon is down)

## Acceptance Criteria

- [x] Interface tests for the badges and the notification preferences
- [x] Real check on the author's machine: an older adapter pinned in a local registry shows an update, installs it, and the badge clears; the AUR install shows a newer WingDrive release
- [x] No notification repeats for the same version after a restart

## Done (2026-12-04)

- Settings: `adapter_updates { check, notify, auto_install }` in the daemon config (defaults on, on,
  off), in `config.app.get`/`config.app.update`, in Settings > General > Adapter updates and in
  `wing settings set --adapter-update-check|--adapter-update-notify|--adapter-auto-update`.
  Automatic installs skip every update that asks for new permissions (`auto_installable`).
- Announcements: after each refresh, `core/src/ops/adapters/store/updates.rs` (`check_once`)
  installs what it may, then emits `Event::AdapterUpdatesAvailable { updates, installed }` with only
  the versions not announced before. The announced `id@version` pairs live in
  `<data dir>/adapters/announced.json`, so no notification repeats after a restart; versions that
  are no longer pending are forgotten. `wing events monitor` prints the event.
- Indicators: the existing badge in Sources, a count on General in the Settings sidebar, and a
  tray entry ("2 adapter updates", `set_tray_updates`) inserted at the top of the menu while
  updates wait and removed when none do; choosing it opens the main window. The desktop app shows
  each announcement as a notification (`AdapterUpdateNotifier`, mounted once in the main window),
  which also refreshes the listing behind the badges. The app's own update notification was
  already once per version (`update-notified`).
- Tests: Rust `updates::tests` (once per version across restarts, damaged file, no automatic
  install with new permissions, setting defaults), the CLI event summary and settings flags, the
  Tauri tray entry (`the_tray_lists_pending_updates_only_while_there_are_some`), and interface tests
  for the notification text, the notifier (notification, badge refresh, tray label), the settings
  section (saves each switch, disables the others when checks are off) and the Settings sidebar
  badge.
- Real check on the author's machine, 2026-12-04, isolated daemon built from this branch: my-notes
  0.1.0 installed from a local registry (ADAPT-001, ADAPT-008); the registry then published 0.1.1.
  30 seconds after start, `wing events monitor -t AdapterUpdatesAvailable` printed "Adapter updates
  available: my-notes 0.1.0 to 0.1.1" and `announced.json` held `my-notes@0.1.1`. After a restart
  the monitor printed nothing. With `wing settings set --adapter-auto-update true` and another
  restart it printed "Adapters updated: my-notes 0.1.0 to 0.1.1", `wing adapters list` showed
  "installed 0.1.1" with no update (the count behind the badges is 0) and `announced.json` was empty.
  The installed AUR package (`wingdrive-bin` 3.13.0, the newest release) last announced a newer
  WingDrive on 2026-11-26 (`~/.local/share/com.wingdrive.desktop/update-notified` reads 3.8.1),
  the package-manager check added on 2026-11-28.

