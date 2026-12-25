---
id: CUSTOM-000
title: Give WingDrive one look and let people change it
status: Done
assignee: bernardopg
priority: High
milestone: M11
sprint: S08
tags: [epic, themes, brand]
last_updated: 2026-12-24
---

## Description

WingDrive has a brand palette on its website and logo, but the app used a generic blue and its documentation images did not match each other. This epic gives every client the brand themes, makes each color editable and keeps documentation images consistent by rule.

## Implementation Steps

- [x] Ship the brand themes and the contrast test (CUSTOM-001, CUSTOM-002, CUSTOM-003).
- [x] Ship custom themes with an editor, icon colors and theme files (CUSTOM-004 to CUSTOM-007).
- [x] Brand the documentation images and enforce the rule (CUSTOM-008, CUSTOM-009).
- [x] Bring the phones to the same state (CUSTOM-010, CUSTOM-011, CUSTOM-013), show it in new films (CUSTOM-014) and sync custom themes (CUSTOM-012).

## Acceptance Criteria

- [x] Every child task is Done
- [x] A new install of each client opens in WingDrive Dark
- [x] CI fails for an unreadable built-in theme and for a documentation image without branding
