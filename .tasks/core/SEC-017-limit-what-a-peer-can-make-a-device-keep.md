---
id: SEC-017
title: "Limit what a peer can make a device keep"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: Medium
milestone: M7
sprint: S10
tags: [security, network]
related_tasks: [SEC-012, SEC-014]
last_updated: 2026-12-28
---

## Description

SEC-012 limits the size of one message. The review of #850 found what stays open after it:

- A device without a pairing can send a message of 16 MiB. It is parsed before the pairing is looked up (`core/src/service/network/protocol/messaging.rs`).
- A device that subscribed to jobs can add any number of job IDs to the memory of the other one (`remote_job_cache`).
- A delete of a file that came from another device is logged under an empty device ID, with `eprintln!` (`file_delete.rs`).

## Implementation Steps

- [ ] Look up the pairing from the connection before a message is parsed, and give a device without one a small limit
- [ ] Give the cache of remote jobs a limit for each device
- [ ] Name the device that asked for a delete, and use `tracing`

## Acceptance Criteria

- [ ] A device without a pairing cannot make the daemon parse more than a pairing message needs
- [ ] 100,000 job IDs from one device leave the memory of the daemon within a fixed limit
- [ ] The audit log names the device that asked for a delete
