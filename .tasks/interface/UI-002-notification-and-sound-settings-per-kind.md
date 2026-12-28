---
id: UI-002
title: Notification and sound settings per kind of task
status: To Do
assignee: bernardopg
priority: High
milestone: M3
sprint: S08
tags: [partial]
last_updated: 2026-12-27
---

## Description

The desktop app played its completion sound for every job, including rescans the daemon started every few minutes, and nothing could turn it off. Each device now stores which kinds of task notify and which play a sound. Desktop, web, Android, iOS and the CLI use the same settings. The same investigation found the causes of the repeated rescans and full syncs: a recovery check that overlapped with a sync, and a volume watermark that stopped at 2026-11-27 because the owner never renewed `last_seen_at`.

## Implementation Steps

- [x] Store the notification settings in the app config and expose them through config.app and wing settings
- [x] Share the alert rules between desktop and mobile in packages/ts-client
- [x] Add Settings > Notifications to desktop, web and mobile
- [x] Show native notifications on Android and iOS
- [x] Renew and publish mounted volumes every hour; stop recovery checks from rescanning during a sync

## Acceptance Criteria

- [x] A job the core started by itself ends without a sound or notification by default (#778: an automatic rescan in the web client)
- [x] Turning off one category's sound or notification leaves the other categories unchanged (`packages/ts-client/src/jobAlerts.test.ts`)
- [ ] A mounted volume's last_seen_at moves without an unmount, and peers receive it (the first half passed in a running `wing-server` in #778)
- [ ] The Notifications page works in a running web UI and desktop app
- [ ] An Android emulator shows a notification for a job that ends in the background
- [ ] An iOS simulator shows a notification for a job that ends in the background

## Evidence

Merged in #778 and released in 3.18.0. On Linux with a recording notification server, the desktop app sent one notification in the background, and none when it was focused or switched off. In the web client the sounds followed the switches.

On 2026-12-27 a real iPhone XS with 3.19.0 showed a notification for a Wingdrop offer while the app was in the background for 8 seconds ([NET-017](../core/NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md)). An offer is not a job that ends, so the last criterion stays open.

Still open: a job that ends in the background on Android and on iOS, the Notifications page in the running desktop app, and the renewed volume on a paired device.
