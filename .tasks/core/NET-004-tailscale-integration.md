---
id: NET-004
title: "Verify private-network peer routing"
status: In Progress
assignee: bernardopg
parent: NET-000
priority: Medium
tags: [networking, tailscale, p2p, discovery]
milestone: M4
sprint: S09
last_updated: 2026-12-20
whitepaper: Section 4.5
depends_on: [FSYNC-007]
---

## Outcome

Compare direct discovery and explicitly configured tailnet peers using the same library and device identities.

Prerequisites: [FSYNC-007](../core/FSYNC-007-two-host-fetch.md).

## Acceptance test

- [x] Switch routes during a fetch. Verify one peer identity and one digest. Removing the route must surface offline state without silently publishing a service.

## Engineering notes and existing criteria

## Description

Add first-class Tailscale support to the WingDrive networking layer. While iroh's QUIC transport already works transparently over Tailscale's WireGuard tunnel, explicit support would improve discovery, reduce unnecessary relay traffic, and provide a better experience for users who already have Tailscale deployed across their devices.

## Context

WingDrive's P2P stack (`core/src/service/network/core/mod.rs`) currently initializes an iroh `Endpoint` with:
- `RelayMode::Default` — uses iroh's hosted relay servers as fallback
- `MdnsDiscovery` — local network peer discovery
- `PkarrPublisher::n0_dns()` / `DnsDiscovery::n0_dns()` — remote discovery via `dns.iroh.link`

When two nodes are on the same Tailscale network, direct UDP connectivity already exists via the `100.x.y.z` address space. iroh will use this path naturally, but it still:
1. Publishes to and queries iroh's DNS infrastructure unnecessarily
2. Maintains relay server connections that will never be used
3. Requires the standard mDNS or pkarr discovery flow instead of instant Tailscale peer resolution

## Implementation Steps

### Phase 1: Configurable Relay Mode

1. Add a `network_transport` setting to library/app config with options: `"auto"` (default), `"tailscale"`, `"relay-only"`, `"local-only"`.
2. When set to `"tailscale"`:
   - Set `relay_mode(iroh::RelayMode::Disabled)` on the endpoint builder
   - Skip `PkarrPublisher` and `DnsDiscovery` registration
   - Keep mDNS active (works over Tailscale interface)
3. Wire the setting through to the endpoint initialization in `core/src/service/network/core/mod.rs`.
4. Expose the setting in the P2P/network settings UI.

### Phase 2: Tailscale-Aware Discovery

1. Implement a `TailscaleDiscovery` struct that conforms to iroh's `Discovery` trait.
2. Query the Tailscale local API (`GET http://127.0.0.1:41112/localapi/v0/status`) to enumerate peers on the tailnet.
3. For each Tailscale peer, attempt a direct QUIC connection on a known WingDrive port to check if it's running WingDrive.
4. Register discovered WingDrive peers with the iroh endpoint via `add_node_addr`.
5. Optionally use Tailscale's DNS (MagicDNS) to resolve device names to IPs.

### Phase 3: Bind to Tailscale Interface (Optional)

1. Detect the Tailscale interface IP (typically `100.x.y.z` on the `utun` interface).
2. Add option to bind the iroh endpoint specifically to this interface instead of `UNSPECIFIED`.
3. This ensures all P2P traffic is exclusively routed through the WireGuard tunnel.

## Key Files

- `core/src/service/network/core/mod.rs` — Endpoint initialization, discovery setup
- `core/src/service/network/core/event_loop.rs` — Connection handling, ALPN routing
- `core/src/service/network/utils/connection.rs` — Connection caching
- `core/src/config/app_config.rs` — App configuration (add network_transport setting)

## Acceptance Criteria

- [x] A `network_transport` config option exists with `auto`, `tailscale`, `local-only`, and `relay-only` modes.
- [x] In `tailscale` mode, iroh relay servers are disabled and pkarr/DNS discovery is skipped.
- [x] A `TailscaleDiscovery` implementation queries the Tailscale local API for peers.
- [x] Two WingDrive nodes on the same tailnet can discover and connect to each other using Tailscale discovery without iroh relays.
- [x] The network settings UI exposes the transport mode option.
- [x] Pairing works correctly in tailscale mode (mDNS or Tailscale discovery path).
- [x] Graceful fallback: if Tailscale is not running, warn the user and suggest switching to `auto` mode.

## Verification, 2026-12-20

Use Linux debug builds and `python3 scripts/tests/two_host_fetch.py HOST --private`
on two physical hosts sharing a LAN and a tailnet. Use isolated profiles and enable
volume detection so the indexer can attach its source location.

At 460eccd47 the hosts paired from a QR invitation using only their configured
Tailscale addresses on UDP 47691. Neither endpoint reported an iroh relay.
The receiver kept both indexed entries while offline and refused the write.
Stopping the source during a 256 MiB fetch left no partial file. Restarting in
local-only mode preserved both endpoint IDs and the library ID. The retry copied
268435456 bytes and a repeat copied zero. The same renamed file on both routes
had SHA-256 ba2059062f75157053aeb2a642b1103fca9a7b01e7c40a88195295f6a36eb38e.

A missing Tailscale client exposed a second networking startup attempt that
terminated the daemon before local RPC started. Revision 5e6b43ee9 skips that retry.
The replay hides the executable only from the test instance. It does not stop the
host VPN. The transport changes on restart and an interrupted job requires a retry.

The settings suite passed 11 tests, including Portuguese transport selection,
peer deduplication and the offline warning. Inspected static renders at 390 and
540 pixels. The two-host replay covers Linux IPv4, not other operating systems.

The full replay passed again at 5e6b43ee9. With the Tailscale client hidden,
local RPC still returned the saved transport and reported networking stopped,
no addresses and no relay. The 256 MiB retry matched SHA-256
a6d72ac7690f53be6ae46ba88506bd97302a093f7108472bd9efc3cefda06484.
