---
id: NET-019
title: "Pair with an iPhone by the words alone"
status: To Do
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

- [ ] Declare the local network use in `Info.plist` with a text in English and Portuguese
- [ ] Choose the way: ask Apple for the multicast entitlement, announce through Bonjour (`NWListener`), or find the session through the relay
- [ ] Until then, say on the phone and in the documentation that an iPhone needs the QR code or the node ID, and show the node ID to copy

## Acceptance Criteria

- [ ] The twelve words of an iPhone pair a computer on the same network, or the screen gives everything that is needed
- [ ] The error on the computer says what to do next
