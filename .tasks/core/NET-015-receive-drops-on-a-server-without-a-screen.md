---
id: NET-015
title: "Receive drops on a server without a screen"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S09
tags: [networking, wingdrop, server, docker, homelab]
last_updated: 2026-12-24
whitepaper: Section 4.5
depends_on: [NET-010, NET-011]
---

## Outcome

A `wing-server` in a container receives into a persistent folder, from trusted devices or after an answer in the web UI or CLI.

Prerequisites: [NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md).

## Acceptance test

- [x] With no destination set, the container refuses to receive with an actionable message, or uses a documented folder inside a mounted volume. Recreating the container keeps the files.
- [x] A trusted phone sends with nobody signed in. An untrusted one waits, and is answered once from the web UI and once from `docker exec ... wing`.
- [x] A read-only or full destination fails before the transfer, with the reason shown on the sender.
- [x] A client without web credentials cannot list, accept or configure drops.

## Current state

The running 3.17.0 server resolved an unset destination to its home directory outside every mount.
On 2026-12-22 the operator set the destination to a subdirectory of the persistent data mount, kept manual
acceptance on, then verified a 50-byte receipt against the file on the host. The original test files were removed.
Done on 2026-12-24, checked in disposable containers. The operator's own container still runs 3.17.0: it gets the folder in the
image with its next update, and keeps the one set by hand.

- The image sets `WING_WINGDROP_DIR=/data/Wingdrop`. A folder in the settings wins over the variable, and the variable over Downloads.
- The daemon checks the folder at startup and before each offer: a write permission check, and room for the offer plus every
  drop already accepted, with the 256 MiB margin. An offer that cannot be stored ends as `not_writable` or `no_space` on the sender, and nobody is asked.
- `wing status`, Settings > Services and `core.status` show the folder, its free space and its state. They warn about a folder in the
  container's own layer.
- `scripts/check-server-wingdrop.sh IMAGE` runs a drop between two containers. The server workflow runs it on each image.

### The old fallback

`ghcr.io/bernardopg/wingdrive/server:v3.17.0` in a disposable container with one volume at `/data`: the settings had no destination,
the effective one was `/home/wingdrive`, and an accepted `x.txt` landed in `/home/wingdrive/x.txt`. No mount holds that folder, so
the file is lost with the container.

### Evidence for the acceptance test

| Case | Result |
| --- | --- |
| No folder set, container recreated | Files in `/data/Wingdrop` are still there, with the same digest |
| Trusted device, nobody signed in | Arrives. The trust survives a new container |
| Device that is not trusted | Waits. Answered once over the web server's RPC and once with `docker exec ... wing` |
| Read-only folder | `not_writable` on the sender before a prompt, state `not_writable` in `wing status` |
| 300 MiB tmpfs, drop larger than the room | `no_space` on the sender before a prompt, state `low_space` |
| Folder in the container's own layer | Reported as lost with the container |
| No credentials, or wrong ones | 401 for the pages, `/rpc` and `/events`, tested for every Wingdrop method |
| Web UI over Basic authentication, English and Portuguese | Prompt, received files, trust, and the folder ready, locked and free again |

The list of past drops in the web UI holds the drops since the last start. [NET-014](NET-014-keep-a-private-history-of-drops-with-their-results.md) keeps it longer.

### Found on the way

- `wing` in the container asked port 6969 while Compose moved the daemon to 6979. Both now read `WING_DAEMON_PORT`.
- An offer to a server that had been killed and recreated failed for 30 seconds. Offers now use the same dial as the file transfer.
- Free space was wrong on tmpfs, because the list of disks leaves it out. Linux now asks `statvfs`.

## Technical design

- Resolve the destination at startup and expose it, with free space and write permission, in the server status.
- Add an environment variable for the destination and document it in both Compose files.
- Reserve space from the offer before accepting and keep a safety margin.
- Trust is granted from the web UI or CLI of that server. No environment variable trusts every device.

## Implementation steps

- [x] Reproduce the fallback in a disposable container and record where the file lands
- [x] Add the destination setting, the startup check and the free-space check
- [x] Check the prompt, trust list and history in the web UI over Basic authentication
- [x] Document a Compose example with a writable drop folder, and the CLI equivalents
- [x] Extend the server image check with one drop between two isolated cores
