---
id: DEV-009
title: "Show the task board from the home server, read-only"
status: To Do
assignee: bernardopg
parent: DEV-000
priority: Medium
milestone: M3
sprint: S08
tags: [dev, planning, homelab, docker]
last_updated: 2026-12-22
whitepaper: Section 6.3
depends_on: [DEV-007]
---

## Outcome

The owner opens the current plan from any device at home. Agents find how it is deployed and refreshed without searching.

Prerequisites: [DEV-007](DEV-007-task-board-ui-and-mcp-server.md).

## Acceptance test

- [ ] The page opens from a phone on the local network and over the private network, and shows the same counts as `just board-check` on the revision it names.
- [x] Every write request is refused by the server, and the container cannot write to its files.
- [ ] The page shows the revision and time of its data, and warns when the data is older than the refresh interval allows.
- [ ] The container recovers after a host restart, and its health check fails when the data cannot be read.

## Current state

The private infrastructure repository documents a read-only Node container using the board parser and UI.
The server CPU cannot run the Bun build. A private-network smoke test on 2026-12-22 showed 413 tasks from
the baseline and rejected POST, PUT, PATCH and DELETE with 405. The UI also loaded in a narrow browser.
A timer checks main every ten minutes. Local snapshots carry their own source label. A physical phone check,
a host restart and a post-merge comparison remain open.

## Technical design

- Serve a read-only build. Editing stays with `just board` and the MCP server on a development machine.
- Publish on the private interfaces only, never through a public tunnel.
- Run without root, with a read-only file system, no capabilities and a memory limit.
- Take the data from `main`. If a local snapshot is also shown, label it as unmerged.
- Deployment details belong to the private repository. Keep addresses and host names out of this one.

## Implementation steps

- [x] Add the read-only mode to `tools/board`, or document why the deployment builds its own server
- [x] Deploy the container and the refresh job, and link it from the home dashboard
- [x] Record update, rollback and troubleshooting in the home server documentation
- [ ] Compare the counts after one merged change
