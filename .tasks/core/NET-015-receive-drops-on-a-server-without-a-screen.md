---
id: NET-015
title: "Receive drops on a server without a screen"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S09
tags: [networking, wingdrop, server, docker, homelab]
last_updated: 2026-12-22
whitepaper: Section 4.5
depends_on: [NET-010, NET-011]
---

## Outcome

A `wing-server` in a container receives into a persistent folder, from trusted devices or after an answer in the web UI or CLI.

Prerequisites: [NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md).

## Acceptance test

- [ ] With no destination set, the container refuses to receive with an actionable message, or uses a documented folder inside a mounted volume. Recreating the container keeps the files.
- [ ] A trusted phone sends with nobody signed in. An untrusted one waits, and is answered once from the web UI and once from `docker exec ... wing`.
- [ ] A read-only or full destination fails before the transfer, with the reason shown on the sender.
- [ ] A client without web credentials cannot list, accept or configure drops.

## Current state

The running 3.17.0 server resolved an unset destination to its home directory outside every mount.
On 2026-12-22 the operator set the destination to a subdirectory of the persistent data mount, kept manual
acceptance on, then verified a 50-byte receipt against the file on the host. The original test files were removed.
The candidate Dockerfile sets the XDG downloads directory under the mounted volume. The container was not recreated. The upgrade and full-disk checks remain open.

## Technical design

- Resolve the destination at startup and expose it, with free space and write permission, in the server status.
- Add an environment variable for the destination and document it in both Compose files.
- Reserve space from the offer before accepting and keep a safety margin.
- Trust is granted from the web UI or CLI of that server. No environment variable trusts every device.

## Implementation steps

- [ ] Reproduce the fallback in a disposable container and record where the file lands
- [ ] Add the destination setting, the startup check and the free-space check
- [ ] Check the prompt, trust list and history in the web UI over Basic authentication
- [ ] Document a Compose example with a writable drop folder, and the CLI equivalents
- [ ] Extend the server image check with one drop between two isolated cores
