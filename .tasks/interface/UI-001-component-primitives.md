---
id: UI-001
title: "Standardize keyboard and focus behavior of shared controls"
status: To Do
assignee: bernardopg
parent: UI-000
priority: Medium
tags: [ui, components, design-system, partial]
whitepaper: N/A
last_updated: 2026-12-21
milestone: M3
sprint: S11
---

## Outcome

Start with dialogs and menus used in destructive actions. Document disabled and pending states.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Test tab order, Escape, focus restoration and double submission using the production components with long translations.

## Engineering notes and existing criteria

## Description

Build a complete set of reusable UI primitives in @wingdrive/primitives that follow the V2 design system. These are platform-agnostic, accessible components used throughout the interface.

## Components

**Completed:**
- DropdownMenu (expanding, not overlay)
- Button variants

**In Progress:**
- Dialog/Modal
- Tooltip
- Input variants
- Checkbox/Radio
- Slider

**Planned:**
- Tabs
- Accordion
- Select
- Combobox
- Progress
- Badge
- Avatar

## Implementation Notes

- Built on Radix UI for accessibility
- Minimal styling in primitives (styled via className prop)
- Semantic color system support
- Framer Motion for animations
- Platform-agnostic (works on all platforms)

## Acceptance Criteria

- [x] DropdownMenu with expanding animation
- [x] Button with variants (primary, secondary, danger)
- [x] Dialog with backdrop blur
- [x] Tooltip with proper positioning
- [x] Input with validation states
- [x] Form components (checkbox, radio, slider)
- [ ] All components keyboard accessible
- [ ] All components follow V2 rounded style
- [x] Documented in Storybook or docs

## Verification on 2026-12-21

The Dialog, controls and overlays suites exercise translated labels, pending submit, focus restoration, Escape, labelled switches, radio controls and slider keys. Usage guidance is in docs/ci/desktop-audit.md. A full component inventory still needs a keyboard and visual review.
