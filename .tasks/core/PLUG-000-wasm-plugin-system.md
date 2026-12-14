---
id: PLUG-000
title: "Bound extension access to user data"
status: To Do
assignee: bernardopg
priority: Medium
milestone: M9
sprint: S18
tags: [epic, plugins, wasm, extensibility, extensions, partial]
whitepaper: Section 6.7
last_updated: 2026-12-14
---

## Outcome

Build on the existing WASM runtime. Define supported operations, permission prompts and revocation across upgrades.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Install a fixture with limited access and revoke it during use. Verify denied operations leave no side effects and the daemon remains usable.

## Engineering notes and existing criteria

## Description

This epic covers the implementation of the WebAssembly (WASM) based extension system. Extensions can define custom data models, create AI agents, and integrate seamlessly with WingDrive's sync, search, and action systems.

**Architecture Clarification (Nov 5, 2025):** Extensions get BOTH:
- Their own database tables for domain models (managed by core, auto-sync)
- Location declarations (user chooses where extension files go)
- Files written to locations are automatically indexed by core VDFS
- Query via core entries table with sidecar filters (no custom query caches)

## Current Status

**Infrastructure:** Core WASM runtime is integrated and compiling. Extension SDK with `#[extension]` and `#[job]` macros is functional. Test extensions exist and compile to WASM.

**In Progress:**
- Location declaration and management system
- Core VDFS query API for extensions (sidecar filters)
- Complete host function bridge
- Production extensions (Photos, Ledger, Email Archive)

**Reference:**
- `core/src/infra/extension/README.md` - Implementation details
- `workbench/sdk/EXTENSION_SDK_SPECIFICATION_V2.md` - Complete SDK spec
- `workbench/core/extensions/EXTENSION_DATA_STORAGE_PHILOSOPHY.md` - Storage model
