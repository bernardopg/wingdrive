---
id: VSS-001
title: "Verify sidecar addressing across clients"
status: To Do
assignee: bernardopg
parent: CORE-008
priority: High
tags: [vss, addressing, wingpath, core]
whitepaper: Section 4.1
last_updated: 2026-12-14
related_tasks: [CORE-002, CORE-008]
milestone: M9
sprint: S18
---

## Outcome

Audit the existing WingPath sidecar variant before changing serialization. Cover content, kind, variant and format.

## Acceptance test

- [ ] Round-trip supported references in Rust and generated clients. Reject missing identities and unauthorized reads without exposing local paths.

## Verification scope

The original record reports the variant and parser as implemented. Confirm that
generated clients, the preview route and library permission checks still agree
with the [address type](../../core/src/domain/addressing.rs).

- [ ] Test escaped segments, missing derivatives, remote references, absent session credentials and invalid variants.
- [ ] Confirm that pending generation returns a recoverable state and cancellation releases held file handles.

## Previously recorded results

- [x] `WingPath::Sidecar` variant exists with all required fields
- [x] Can parse `sidecar://uuid/kind/variant.ext` strings
- [x] Display format matches specification
- [x] Helper methods work ergonomically
- [x] Resolution integrates with SidecarManager
- [x] Missing sidecars trigger generation in async mode
- [x] Remote sidecars return device references
- [x] All unit tests pass
- [x] Documentation updated in `docs/core/addressing.mdx`

[Earlier design and evidence](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/core/VSS-001-wingpath-integration.md)
