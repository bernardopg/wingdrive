---
id: DEV-011
title: "Keep the desktop connected to D-Bus after an unknown header field"
status: To Do
assignee: bernardopg
parent: DEV-000
priority: Medium
milestone: M3
sprint: S11
tags: [dependencies, security, linux, partial]
related_tasks: [DEV-010]
last_updated: 2026-12-27
---

## Description

`cargo-deny` failed on 2026-12-27 because of RUSTSEC-2026-0724: zbus before 6.9 stops its connection when a message carries an unknown header field. Any program of the same user can send one on the session bus. The desktop app then loses the file chooser portal, `FileManager1`, notifications and the single-instance call until it restarts.

## Implementation Steps

- [x] Move the desktop app to zbus 6.9, and leave the yanked `field-offset` 0.3.7 (#845)
- [x] Accept the advisory for the zbus 5 copies of `keyring` 4.2 and `tauri-plugin-single-instance` 2.5, with the reason in `.cargo/audit.toml` (#845)
- [ ] Remove the exception when both have a stable release on zbus 6 (`zbus-secret-service-keyring-store` 2.0 already is)

## Acceptance Criteria

- [x] `cargo deny check advisories` passes, and the tests of the desktop crate that use a private bus pass (381 passed on 2026-12-27)
- [ ] No zbus older than 6.9 is left in `Cargo.lock`

## Waiting for

A stable `keyring` and `tauri-plugin-single-instance` on zbus 6. WingDrive itself moved in #845. Look again with every round of dependency updates ([DEV-010](DEV-010-update-what-the-cooldown-held-back.md)).
