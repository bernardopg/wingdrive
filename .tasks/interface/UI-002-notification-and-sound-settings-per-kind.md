---
id: UI-002
title: Notification and sound settings per kind of task
status: In Progress
assignee: bernardopg
priority: High
milestone: M3
tags: []
last_updated: 2026-12-23
---

## Description

The desktop app played its completion sound for every job, including rescans the daemon started every few minutes, and nothing could turn it off. Each device now stores which kinds of task notify and which play a sound. Desktop, web, Android, iOS and the CLI use the same settings. The same investigation found the causes of the repeated rescans and full syncs: a recovery check that overlapped with a sync, and a volume watermark that stopped at 2026-11-27 because the owner never renewed `last_seen_at`.

## Implementation Steps

- [ ] Store the notification settings in the app config and expose them through config.app and wing settings
- [ ] Share the alert rules between desktop and mobile in packages/ts-client
- [ ] Add Settings > Notifications to desktop, web and mobile
- [ ] Show native notifications on Android and iOS
- [ ] Renew and publish mounted volumes every hour; stop recovery checks from rescanning during a sync

## Acceptance Criteria

- [ ] A job the core started by itself ends without a sound or notification by default
- [ ] Turning off one category's sound or notification leaves the other categories unchanged
- [ ] A mounted volume's last_seen_at moves without an unmount, and peers receive it
- [ ] The Notifications page works in a running web UI and desktop app
- [ ] An Android emulator shows a notification for a job that ends in the background
- [ ] An iOS simulator shows a notification for a job that ends in the background
