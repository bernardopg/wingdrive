---
id: ADAPT-002
title: "Resolve the Windows Python runtime for adapters"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, windows, runtime]
related_tasks: [ADAPT-004]
last_updated: 2026-12-14
whitepaper: Section 6.8
---

## Outcome

Detect a usable interpreter independently of shell aliases. Explain installation or recovery without changing the global environment.

## Acceptance test

- [ ] Test a clean Windows profile, paths containing spaces, a missing interpreter and a supported runtime. Surface errors without changing the source cursor.

## Engineering notes and existing criteria

## Description

Python adapters need an interpreter. Windows has none by default, so the store hides Python
adapters there; compiled adapters (ADAPT-003) work without one. Choose between shipping an
embeddable Python with the installer and finding a user-installed interpreter (`py -3`), and
implement it.

## Implementation Steps

- [ ] Measure installer size with the embeddable Python
- [ ] Decide and record the choice in this task
- [ ] Implement the chosen runtime and the interpreter lookup

## Acceptance Criteria

- [ ] An adapter installed from the store syncs on a real Windows machine
