---
id: TAURI-000
title: "Close native desktop release gaps"
status: In Progress
assignee: bernardopg
parent: UI-000
priority: Medium
milestone: M3
tags: [epic, tauri, desktop, quality, partial]
last_updated: 2026-12-21
sprint: S11
whitepaper: Section 6.4
---

## Outcome

Track platform-specific shell behavior, installer trust and update evidence independently.

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Publish a support matrix with launch, update, file association and rollback results per tested platform and package.

## Engineering notes and existing criteria

## Description

Make the Tauri desktop app honest and release-ready. Every visible action must execute a real backend or platform operation, report an explicit unavailable state, or stay hidden.

## Current Evidence

- Earlier TypeScript typecheck and Tauri Rust check passed. See the linked package matrix for the limits of those checks.
- Native Linux window starts and connects to the daemon.
- Overview, File Kinds, Sources, Redundancy, Settings, tabs, sidebar, inspector, and auxiliary windows render against real runtime state.
- Favorites use persisted state and are covered by TAURI-002.
- Wingbot is hidden or explicitly unavailable when the companion client is absent. TAURI-004 verified the live conversation and task list contract.
- Windows (TAURI-016, Done 2026-11-05): build, tests and installers in CI; `v3.0.0` published the `.exe` and `.msi`.

## Desktop evidence on 2026-12-21

The [support matrix](../../docs/ci/desktop-support.md) separates observed
launch and upgrade results from unverified association and rollback cases.
TAURI-012 recorded the native Windows and macOS rounds. TAURI-018 closed
with #759. Explorer smoke is a required check and path filters can skip
the expensive job. See [the ten runs](../../docs/ci/m3-m4-audit.md).
TAURI-017 still depends on REL-002 for the Windows publisher identity.

## Acceptance Criteria

- [x] Audit visible routes and native window entry points
- [x] Remove confirmed no-op controls from the default desktop UI
- [x] Wire the file context-menu Quick Look action to Quick Preview
- [x] Wire Sources search to the loaded source list
- [x] Complete TAURI-002 through TAURI-007, except TAURI-004 (tracked independently in M3)
- [x] Run the desktop regression matrix on Linux (TAURI-006)
- [x] Run it on macOS and Windows (TAURI-012, M3)
- [x] Explorer smoke runs on every pull request (TAURI-018)
- [x] Installed apps update themselves from signed releases (REL-001)
      (REL-001 Done on 2026-12-02; the AppImage and the Windows installers update from signed
      releases since v3.4.0)
- [x] Verify a production bundle, not only the dev executable (TAURI-011, TAURI-015)
