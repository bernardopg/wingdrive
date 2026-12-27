---
id: NET-019
title: "Pair with an iPhone by the words alone"
status: In Progress
assignee: bernardopg
priority: Medium
milestone: M10
sprint: S11
tags: [networking, pairing, ios, bug]
related_tasks: [NET-017, MOB-030]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0 on an iPhone XS with iOS 18.7.12.

The pairing screen offers a QR code and twelve words. On the same network, `wing network pair join "<words>"` failed after 5 seconds (one try):

```
Connection failed: mDNS discovery timeout - initiator not found on local network
```

With the node ID, which the QR code carries, the same session paired in 1.2 seconds.

The phone sent no mDNS packet in 20 seconds of capture while it showed a code, and other devices of the network did. The app declares no `NSLocalNetworkUsageDescription` and no `NSBonjourServices`, and it does not have the entitlement `com.apple.developer.networking.multicast`. iOS drops multicast traffic without it. Apple grants that entitlement on request, and a free account cannot have it.

`docs/core/pairing.mdx` says that the words are enough on a local network.

## Implementation Steps

- [x] Declare the local network use in `Info.plist` with a text in English and Portuguese
- [x] Choose the way: ask Apple for the multicast entitlement, announce through Bonjour (`NWListener`), or find the session through the relay. Chosen: a signed record under a key made from the words, on the lookup service that iroh already uses
- [x] Say in the documentation which version the words alone need

## Acceptance Criteria

- [x] The twelve words of an iPhone pair a computer on the same network, or the screen gives everything that is needed
- [x] The error on the computer says what to do next

## Evidence

2026-12-27, iPhone XS with iOS 18.7.12 and a build of this change: `wing network pair join` with only the twelve words of the phone paired in 2.2 seconds on the same network. "Unpair" on the phone removed the pairing on both sides.
