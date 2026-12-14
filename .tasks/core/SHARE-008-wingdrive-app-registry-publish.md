---
id: SHARE-008
title: "Publish minimal grant metadata to an optional registry"
status: To Do
assignee: bernardopg
parent: SHARE-000
priority: Medium
tags: [sharing, cloud, sync]
related_tasks: [CLOUD-002]
milestone: M7
sprint: S15
last_updated: 2026-12-14
whitepaper: Section 5.6
depends_on: [SHARE-005, SHARE-011]
---

## Outcome

Separate local link creation from explicit publication. Document ownership, removal and retry semantics.

Prerequisites: [SHARE-005](../core/SHARE-005-guest-access-protocol.md), [SHARE-011](../core/SHARE-011-wingdrive-app-account-linking.md).

## Acceptance test

- [ ] With a stub registry, retry a failed publish and revoke while offline. Reconnect without restoring a revoked link or exposing local paths.

## Engineering notes and existing criteria

## Description

Core publishes share metadata to wingdrive.app's registry so `wingdrive.app/s/{token}` can resolve to a dial target. Re-publishes on relay address changes; revokes on lifecycle changes.

## Implementation Steps

1. Cloud client module `core/src/service/cloud/share_registry.rs`:
   - `publish(share)` — signed POST with `{token, node_id, relay_url, public_metadata}`
   - `refresh(token)` — heartbeat (e.g., every 10 minutes) so the registry has a fresh address
   - `revoke(token)`
2. Authentication: per-device key signs requests (see SHARE-011 for account binding)
3. Retry with backoff; queue in local DB so transient cloud outages do not drop publishes
4. On core startup: reconcile by re-publishing any active local shares whose `last_published_at` is stale or whose relay URL has changed
5. Wire the publish/revoke calls into `CreateShareAction`, `UpdateShareAction`, `RevokeShareAction`

## Acceptance Criteria

- [ ] Created shares appear in the wingdrive.app registry within seconds (online case)
- [ ] Relay URL changes are reflected in the registry on next heartbeat
- [ ] Revocations are pushed immediately
- [ ] Cloud outages do not block local share creation; queued publishes drain when cloud returns

## Notes

This is the only piece of the original "asynchronous relay" idea (CLOUD-002) we actually need: store-and-forward at the metadata layer, not the data layer.
