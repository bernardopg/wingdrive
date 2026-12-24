---
id: CLI-011
title: "Drive a complete drop from the command line"
status: Done
assignee: bernardopg
parent: NET-008
priority: Medium
milestone: M10
sprint: S09
tags: [cli, wingdrop, automation]
last_updated: 2026-12-24
whitepaper: Section 6.4
depends_on: [NET-010, NET-011, NET-014]
---

## Outcome

A script sends to a device by name, waits for the result and reads a stable exit code. A server owner answers and trusts devices from a shell.

Prerequisites: [NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md), [NET-011](NET-011-report-what-a-drop-is-waiting-for-and-let-either-side-stop.md), [NET-014](NET-014-keep-a-private-history-of-drops-with-their-results.md).

## Acceptance test

- [x] `wing network wingdrop send --wait` ends with different documented exit codes for success, declined, expired, cancelled and failed.
- [x] An ambiguous device name is refused with the candidates. A device ID always works.
- [x] JSON output of every subcommand is covered by contract tests, and progress goes to stderr.
- [x] Interrupting a waiting command says whether the drop continues in the daemon, and `--cancel-on-interrupt` stops it.

## Current state

Done on 2026-12-24.

- `send --wait` and `retry --wait` follow the drop and end with one code per ending: 0 completed, 3 declined, 4 expired, 5 cancelled,
  6 failed, 7 for `--timeout`, 130 and 143 for signals, and 1 for an error. The table is in `docs/cli/overview.mdx`.
- Every command takes a device name or a device ID. A name that two devices share is refused with both IDs.
- `list` shows both directions and what ended. `cancel` also stops a drop that this device sends. `accept --to` picks the folder of
  one drop, and the daemon checks it before the offer is answered.
- `trust` says where files will be saved and asks. Without a terminal it needs `--yes`, also when stdin has an answer.
- Progress goes to stderr. With `--format json`, stdout is one document.

Events of the daemon wake the wait, and it looks once a second without one, because progress has no events. A daemon that restarts
during the wait has one minute to come back. The ending is then read from the history.

### Evidence for the acceptance test

| Case | Test |
| --- | --- |
| A code for each ending | `waiting_ends_with_a_code_for_each_ending`, and against two paired daemons `a_script_sends_a_drop_and_reads_how_it_ended` |
| Ambiguous name refused with the candidates, ID works | `a_name_two_devices_share_is_refused_with_the_candidates` |
| JSON of every subcommand, progress on stderr | `every_subcommand_prints_one_json_document` |
| Ctrl+C, termination and timeout, with and without `--cancel-on-interrupt` | `a_script_sends_a_drop_and_reads_how_it_ended`, `a_wait_that_runs_out_of_time_leaves_the_drop_alone_unless_told` |
| Daemon restarts during a wait | `a_wait_finds_a_drop_that_ended_while_the_daemon_restarted` |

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

- [x] Resolve names through the paired-device list, and handle the collisions of [NET-006](NET-006-paired-device-slug-collisions.md)
- [x] Add the waiting mode over job and drop events, with polling as a fallback
- [x] Add list, trust, untrust, trusted and retry
- [x] Document the exit codes and a scripting example in `docs/cli/overview.mdx`
- [x] Test against an isolated daemon
