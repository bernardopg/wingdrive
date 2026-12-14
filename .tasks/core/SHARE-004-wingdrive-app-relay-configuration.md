---
id: SHARE-004
title: "Validate a user-configured relay endpoint"
status: To Do
assignee: bernardopg
parent: SHARE-000
priority: Medium
tags: [sharing, networking, iroh, relay, cloud]
related_tasks: [CLOUD-002, NET-001]
milestone: M7
sprint: S15
last_updated: 2026-12-14
whitepaper: Section 5.6
---

## Outcome

Keep relay configuration isolated per profile. Explain which data reaches the service and require authenticated transport.

## Acceptance test

- [ ] Use a local test relay, then replace it with an unreachable one. Verify explicit failure without silently switching to a public relay.

## Engineering notes and existing criteria

## Description

Replace Iroh's default relay with wingdrive.app-operated relays for hosted WingDrive clients. Self-hosted users retain the option to point at Iroh defaults or their own relay.

## Implementation Steps

1. Add `relay_config` to networking settings:
   - `Default` — Iroh network defaults
   - `WingDriveApp` — wingdrive.app relay pool URLs (default for hosted builds)
   - `Custom(Vec<RelayUrl>)`
2. Plumb config through `NetworkingService` Iroh `Endpoint` construction
3. Document wingdrive.app relay endpoint URLs + region selection
4. Surface current relay URL in `NetworkStatus` output (already partially exposed in `core/src/ops/network/status/output.rs`)
5. CLI setting + interface setting under network preferences
6. wingdrive.app relay infrastructure itself is built in the separate wingdrive.app repo; this task is purely the core-side configuration

## Acceptance Criteria

- [ ] Default desktop builds use wingdrive.app relays
- [ ] Users can override via settings without recompiling
- [ ] Existing pairing and file transfer flows continue to work over wingdrive.app relays
- [ ] Relay URL change takes effect without app restart where Iroh permits

## Notes

`CLOUD-002` is re-scoped: rather than building a store-and-forward relay, wingdrive.app operates standard Iroh relays. The asynchronous coordination need is satisfied at the share-registry layer instead (see SHARE-008).
