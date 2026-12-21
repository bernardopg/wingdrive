---
id: TAURI-004
title: "Explain Wingbot availability before use"
status: In Progress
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

The fallback must reject mutations and explain how to enable a compatible runtime.

## Acceptance Criteria

- [x] Build exposes whether the real Wingbot client is available
- [x] Wingbot entry point is hidden or shows an unavailable screen without it
- [x] Fallback mutations reject with an actionable error
- [x] Memories, Dream, and Schedule stay hidden until implemented
- [x] Real-runtime contract test covers conversations and tasks

## Validation

- The unavailable build renders an explicit screen and does not mount Wingbot queries or mutations.
- Every fallback mutation rejects with the same actionable error; the focused Bun test covers all seven mutation methods.
- Placeholder routes for Memories, Autonomy, and Schedule are no longer registered.
- Typecheck and the production Vite build pass without the private repository.

## Contract verification on 2026-12-21

The [live probe](../../docs/ci/wingbot-contract.md) passed against the
upstream v0.5.0 Linux binary and real TypeScript client. With no provider
the service returned 404 for conversations. A local provider address
activated the main agent without a key. The isolated runner seeded a task
and conversation, verified both lists, then removed the profile. Eight
offline tests passed separately. No model generation was tested.
