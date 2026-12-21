---
id: SETS-000
title: "Make preferences durable and scoped"
status: To Do
assignee: bernardopg
parent: UI-000
priority: Medium
tags: [epic, settings, interface, partial]
whitepaper: Section 6.4
last_updated: 2026-12-21
milestone: M3
sprint: S11
---

## Outcome

Identify which preferences apply to the device, library and individual view. Show persistence failures.

Resume from the evidence below. This work was partially complete in S10 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Change settings across two libraries and restart. A failed write restores the last saved value without changing the other library.

## Engineering notes and existing criteria

## Description

Current state: the native Settings window and General, Appearance, Library, Indexer, Services, Privacy, Advanced, and About pages render. Device/data settings are backend-backed; full persistence, sync, updater, encryption, and cross-device coverage remain unverified or incomplete.

Build comprehensive settings pages for configuring libraries, appearance, sync, privacy, and advanced options.

## Pages

- General (app preferences, updates)
- Libraries (manage libraries, encryption)
- Locations (indexed locations, rules)
- Appearance (theme, color scheme, layout)
- Sync (device pairing, sync rules)
- Privacy (telemetry, data sharing)
- Advanced (developer options, debug)
- About (version, credits, licenses)

## Implementation Notes

- Settings stored per-library and globally
- Real-time sync of settings changes
- Form validation with react-hook-form + zod
- Settings categories with sidebar navigation

## Acceptance Criteria

- [x] Settings modal/page opens from menu (`packages/interface/src/routes/settings/index.tsx`)
- [x] Sidebar navigation between categories (`packages/interface/src/Settings/pages/`)
- [x] General settings (language, updates)
      (Settings > General has the updates section (`UpdatesSection.tsx`); the language is in
      Settings > Appearance (`AppearanceSettings.tsx`))
- [x] Library management (create, delete, encrypt)
- [x] Appearance settings (theme, colors): 12 themes in `AppearanceSettings.tsx` (#201)
- [x] Sync configuration UI
- [x] Privacy controls
- [x] Advanced/debug options
      (Settings > Advanced: the debug job log switch (`AdvancedSettings.tsx`); the daemon log level
      comes from `RUST_LOG`)
- [x] All settings persist correctly
- [x] Settings sync across devices

## Verification on 2026-12-21

The core test failed_settings_write_preserves_each_library_after_reopen forced a failed rename and reopened two separate libraries with their original settings. Component tests cover library switching, history retention and typed confirmation before deleting an inactive library. Two isolated profiles shared a theme and language through a folder, merged independent edits and stopped on conflicting changes. A restart retained the common version. A running Linux desktop switched from Nord in Portuguese to Light in English after the shared file changed. This covers portable preferences only. Device paths, secrets, history and library policies stay local. On Linux, five concurrent app updates initially produced invalid JSON. After serializing updates and replacing the file atomically, the regression in core/tests/app_config_action_test.rs reopened all five patches after shutdown. Run cargo test -p wing-core --test app_config_action_test --test config_persistence_test. The desktop background suite covers login, tray, updates, terminal and write failures. The viewPreferences-store test rehydrates two views and sync opt-out. The Explorer context test first reopened a column view as a grid. It now restores the view, dimensions, hidden files, sort field and direction in the active tab. See PR #756. Live account authorization and cloud delivery are outside this persistence test.
