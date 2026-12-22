---
id: CLOUD-002
title: "Prototype bounded offline relay delivery"
status: To Do
assignee: bernardopg
parent: CLOUD-000
priority: Low
tags: [cloud, networking, relay, sharing]
whitepaper: Section 5.3
milestone: M7
sprint: S15
last_updated: 2026-12-22
depends_on: [CLOUD-001]
---

## Outcome

Specify encrypted envelopes, quotas, acknowledgement and deletion deadlines for a local prototype.

Prerequisites: [CLOUD-001](../core/CLOUD-001-design-cloud-core-infra.md).

## Acceptance test

- [ ] Deliver out of order and duplicate messages across restart. Verify idempotence, expiry and a bounded queue without logging payloads.

## Engineering notes and existing criteria

## Description

Implement the relay server functionality that enables asynchronous communication between WingDrive peers. This is critical for features like shareable links and asynchronous Wingdrop transfers, where peers may not be online at the same time.

## Implementation Steps

1.  Develop a standalone relay server application.
2.  The relay server should be able to store and forward messages for offline peers.
3.  Integrate the relay server with the core networking service.
4.  Implement the logic for clients to connect to and use the relay server when direct P2P connection is not possible.

## Acceptance Criteria

- [ ] The relay server can be deployed and run as a standalone service.
- [ ] Two peers can communicate asynchronously through the relay server.
- [ ] The system gracefully falls back to using the relay when direct connection fails.

## Planning review, 2026-12-22

Corrected the product name. Wingdrop (M10) needs both devices online and does not depend on this task.
