---
id: TAURI-004
title: "Explain Wingbot availability before use"
status: To Do
assignee: bernardopg
parent: TAURI-000
priority: Medium
milestone: M3
sprint: S11
tags: [tauri, wingbot, integration, partial]
last_updated: 2026-12-21
whitepaper: Section 6.4
---

## Outcome

Resolve whether Wingbot can run in the current build, library and user configuration.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Test missing runtime, disabled setting and enabled service. An unavailable action explains how to recover without sending content.

## Engineering notes and existing criteria

## Description

The tracked fallback `@wingbot/api-client` returns empty data and successful no-op mutations when the private Wingbot repository is absent. The desktop UI must never report a successful chat, task update, cancellation, or deletion in that mode.

## Acceptance Criteria

- [x] Build exposes whether the real Wingbot client is available
- [x] Wingbot entry point is hidden or shows an unavailable screen without it
- [x] Fallback mutations reject with an actionable error
- [x] Memories, Dream, and Schedule stay hidden until implemented
- [ ] Real-runtime contract test covers conversations and tasks

## Validation

- The unavailable build renders an explicit screen and does not mount Wingbot queries or mutations.
- Every fallback mutation rejects with the same actionable error; the focused Bun test covers all seven mutation methods.
- Placeholder routes for Memories, Autonomy, and Schedule are no longer registered.
- Typecheck and the production Vite build pass without the private repository.
- The private `wingbot/packages/api-client` repository is absent on this system, so the real-runtime contract remains pending.
- All criteria implementable without the private repository are complete (commit 6ccd013bb). The remaining contract test is blocked on access to `wingbot/packages/api-client`; reassign or unblock to finish.

## Verification on 2026-12-21

Six provider tests cover missing runtime, no library, disabled configuration, offline recovery and conversation flows. The fallback rejects all seven mutations. WINGBOT_LIVE=1 bun test apps/tauri/src/stubs/wingbot-live.test.js queries conversations and tasks only when the private client is present. This host skipped that test because the client is absent.
