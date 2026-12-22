---
id: MOB-023
title: "Recover drops when the app leaves and returns to the foreground"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [mobile, android, ios, background, notifications, wingdrop]
last_updated: 2026-12-22
whitepaper: Section 6.4
depends_on: [MOB-022, MOB-021]
---

## Outcome

Locking the phone or switching apps does not lose an offer without a trace. Returning to the app shows the true state within seconds.

Prerequisites: [MOB-022](MOB-022-send-accept-and-decline-drops-on-android-and-ios.md), [MOB-021](MOB-021-android-background-sync.md).

## Acceptance test

- [ ] Send an offer while the app is in background, then open it before the deadline. The offer is there with the right time left. After the deadline, the app says that it expired.
- [ ] Background and return ten times during a drop on each phone. No drop is stuck and none is duplicated, and the devices reconnect within 5 s of returning on the local network.
- [ ] On Android with background sync on, an offer posts a notification with the screen off, and tapping it opens the offer.
- [ ] The app states the iOS limit where the user meets it, and the sender sees that the phone may be asleep.

## Current state

[MOB-021](MOB-021-android-background-sync.md) keeps the Android core alive through a `connectedDevice` foreground service when the user turns it on. iOS has no
equivalent in the app: the system suspends it soon after it leaves the screen, and the connections go with it. No push service
exists, and none is planned here.

## Technical design

- On return: verify that the core answers, rebind or reconnect the endpoint, refetch drops and devices once, then rely on
  events. Do it in one place, triggered by `AppState`.
- Android: a notification channel for drops, with accept and decline actions only when the device is unlocked.
- iOS: request background time to finish a running file, then pause cleanly for [NET-013](../core/NET-013-continue-an-accepted-drop-after-a-network-change-or-restart.md). A local notification is possible only
  while the app still runs.
- Keep the screen awake only while a transfer is visible, and release it at every ending.

## Implementation steps

- [ ] Log the foreground and background transitions with the core and connection state on both phones
- [ ] Implement the single return path and remove duplicate refetches
- [ ] Add the Android channel, permission request and deep link to the offer
- [ ] Add the iOS background task and the pause on expiry
- [ ] Test with the screen locked, battery saver, airplane mode and a forced close

## Limits

Receiving on an iPhone with the app closed is not promised. Remote push would need a hosted service and a separate decision.
