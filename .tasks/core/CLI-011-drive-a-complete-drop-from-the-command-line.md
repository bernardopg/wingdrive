---
id: CLI-011
title: "Drive a complete drop from the command line"
status: To Do
assignee: bernardopg
parent: NET-008
priority: Medium
milestone: M10
sprint: S09
tags: [cli, wingdrop, automation]
last_updated: 2026-12-22
whitepaper: Section 6.4
depends_on: [NET-010, NET-011, NET-014]
---

## Outcome

A script sends to a device by name, waits for the result and reads a stable exit code. A server owner answers and trusts devices from a shell.

Prerequisites: [NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md), [NET-014](NET-014-keep-a-private-history-of-drops-with-their-results.md).

## Acceptance test

- [ ] `wing network wingdrop send --wait` ends with different documented exit codes for success, declined, expired, cancelled and failed.
- [ ] An ambiguous device name is refused with the candidates. A device ID always works.
- [ ] JSON output of every subcommand is covered by contract tests, and progress goes to stderr.
- [ ] Interrupting a waiting command says whether the drop continues in the daemon, and `--cancel-on-interrupt` stops it.

## Current state

`wing network wingdrop` has `send`, `pending`, `accept`, `decline` and `cancel` in 3.17.0. `send` takes a device ID only, returns
a job ID and does not wait. There is no command for trust or history.

## Technical design

Proposed surface, compatible with the current one:

```text
wing network wingdrop send <device> <path>... [--wait] [--timeout 5m]
wing network wingdrop list [--active] [--limit 50]
wing network wingdrop trust <device> | untrust <device> | trusted
wing network wingdrop accept <drop> [--to <folder>]
wing network wingdrop retry <drop>
```

`trust` prints its effect and asks for confirmation on a terminal. Without a terminal it needs `--yes`. `accept --to` checks the
folder in the daemon, because the CLI may run on another machine.

## Implementation steps

- [ ] Resolve names through the paired-device list, and handle the collisions of [NET-006](NET-006-paired-device-slug-collisions.md)
- [ ] Add the waiting mode over job and drop events, with polling as a fallback
- [ ] Add list, trust, untrust, trusted and retry
- [ ] Document the exit codes and a scripting example in `docs/cli/overview.mdx`
- [ ] Test against an isolated daemon
