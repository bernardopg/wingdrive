---
id: UI-000
title: "Make shared desktop controls predictable"
status: To Do
assignee: bernardopg
priority: Medium
tags: [epic, interface, react, partial]
last_updated: 2026-12-14
milestone: M3
sprint: S11
whitepaper: Section 6.4
---

## Outcome

Exercise the same navigation and file operation paths in Tauri and the browser client.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Record keyboard-only selection, focus return, visible failure and retry in both locales. Keep platform-only actions hidden where unavailable.

## Engineering notes and existing criteria

## Description

Complete rewrite of the WingDrive interface using React 19, TypeScript, and a clean component architecture. The interface is platform-agnostic and works across Tauri (desktop), web, and mobile.

## Key Principles

- Platform agnostic architecture
- Type-safe client with auto-generated types from Rust
- Semantic color system with Tailwind
- Clean separation: @wingdrive/interface (features) + @wingdrive/primitives (primitives) + @wingdrive/ts-client (state)
- Accessible, performant, production-ready

## Implementation Notes

- Built with React 19, TanStack Query, Framer Motion
- Uses native macOS traffic lights (no CSS fakes)
- V2 design is more rounded than V1 (rounded-lg vs rounded-md)
- All colors use semantic Tailwind classes, never `var()` directly

## Acceptance Criteria

- [x] Type-safe client with auto-generated types
- [x] Native macOS traffic lights working
- [x] V2 color system as CSS variables
- [x] TanStack Query integration
- [ ] Complete Explorer with file operations
- [ ] Settings pages functional
- [ ] Multi-window support
- [ ] Mobile app integration
