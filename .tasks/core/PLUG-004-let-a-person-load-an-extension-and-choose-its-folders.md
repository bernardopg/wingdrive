---
id: PLUG-004
title: "Let a person load an extension and choose its folders"
status: To Do
assignee: bernardopg
parent: PLUG-000
priority: Medium
milestone: M9
sprint: S18
tags: [plugins, wasm, interface, cli, security]
related_tasks: [PLUG-002, PLUG-003, CORE-032]
last_updated: 2026-12-26
---

## Description

PLUG-002 gives an extension access to folders through `PluginManager::grant_access`, and CORE-032 runs its jobs. Only Rust code can call them. No command, setting or screen loads an extension, shows what it asks for or grants it a folder, and nothing loads one at startup.

Left out by PLUG-002: `ai.ocr`, `credentials.store` and `vdfs.write_sidecar`, so an extension cannot write anything. The manifest fields `rate_limits.concurrent_jobs` and `network_access` are read and not enforced. The WASM suites ran on Linux only.

## Implementation Steps

- [ ] Add operations to list, load and unload an extension, and to grant and revoke folders
- [ ] Show in the interface and in `wing` what the manifest asks for, and which folders it has
- [ ] Decide with the owner whether a grant survives a restart, and where it is stored
- [ ] Decide which writing call comes first, and tie it to a grant like the reading ones
- [ ] Enforce the two manifest fields or remove them
- [ ] Run the WASM suites on Windows and macOS

## Acceptance Criteria

- [ ] A person loads the test extension, gives it one folder, runs its job and takes the folder back, without Rust code
- [ ] An extension that was never granted a folder reads nothing, also after a restart
- [ ] The access tests of PLUG-002 pass on Windows and macOS
