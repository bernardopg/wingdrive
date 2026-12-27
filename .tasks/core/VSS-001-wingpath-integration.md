---
id: VSS-001
title: "Verify sidecar addressing across clients"
status: Done
assignee: bernardopg
parent: CORE-008
priority: High
tags: [vss, addressing, wingpath, core]
whitepaper: Section 4.1
last_updated: 2026-12-27
related_tasks: [CORE-002, CORE-008]
milestone: M9
sprint: S18
---

## Outcome

Audit the existing WingPath sidecar variant before changing serialization. Cover content, kind, variant and format.

## Acceptance test

- [x] Round-trip supported references in Rust and generated clients. Reject missing identities and unauthorized reads without exposing local paths.

## Verification scope

The original record reports the variant and parser as implemented. Confirm that
generated clients, the preview route and library permission checks still agree
with the [address type](../../core/src/domain/addressing.rs).

- [x] Test escaped segments, missing derivatives, remote references, absent session credentials and invalid variants.
- [x] Confirm that pending generation returns a recoverable state and cancellation releases held file handles.

## Previously recorded results

- [x] `WingPath::Sidecar` variant exists with all required fields
- [x] Can parse `sidecar://uuid/kind/variant.ext` strings
- [x] Display format matches specification
- [x] Helper methods work ergonomically
- [x] Resolution integrates with SidecarManager (`get_or_enqueue` only, see the evidence)
- [x] Missing sidecars trigger generation in async mode
- [x] Remote sidecars return device references
- [x] All unit tests pass
- [x] Documentation updated in `docs/core/addressing.mdx`

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/VSS-001-wingpath-integration.md)

## Evidence (2026-12-26)

Merged in #815 at 0eb321505. Checked on Linux (Ubuntu 24.04), branch merged with `main` at f646d62; the core, server and TypeScript suites again at bd0f8e8fc.

The core, the TypeScript client, `wing-server` and the desktop preview server built these addresses on their own and did not agree. `packages/ts-client/src/__fixtures__/sidecar-addresses.json` now lists each kind and format as an address, a URI, a route and a file, and the tests of all four read it. The serialized format did not change.

| Item | Proof |
|---|---|
| Round trip in Rust and in the TypeScript client | `cargo test -p wing-core --test sidecar_address_contract_test -- --test-threads=1` (8 tests), and `sidecarUrl.test.ts` and `ServerContext.test.tsx` with `bun test` |
| Missing identity, no permission or no login | The same core suite, `cargo test -p wing-server`, and `cargo test -p wingdrive -- server:: files::`. No answer shows a local path |
| Escaped segments, invalid variants, missing derivatives, remote references | The same suites. A database row stands for the peer |
| Pending generation can be requested again, and cancelling closes the files | `a_cancelled_generation_closes_its_files_and_can_be_requested_again`, checked in `/proc/self/fd` |

On the old code 4 core, 3 server, 2 desktop and 2 interface tests fail, and the test of the cancelled proxy.

Three of the earlier results hold only for `SidecarManager`. A `sidecar://` address is still refused by every file operation, and `get_or_enqueue` has no caller outside the tests.

Limits: Windows, macOS, a Tauri window, phones and two real devices were not tested. Only thumbnails start a job on request. Thumbnails, transcripts and splats are still written straight to the final path, so a reader can see a partial file for a short time, and after a restart two jobs can generate the same sidecar. Both belong to [VSS-002](VSS-002-job-system-integration.md).

Checked on 2026-12-27 with 3.19.0: a paired computer gets 404 for the thumbnail of a file that is on the other one.
