---
id: CUSTOM-008
title: Brand every documentation image by rule
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [docs, brand, ci]
last_updated: 2026-12-24
---

## Description

The images in the README files, docs and website had different sizes, themes and data, and some showed a real host name and home folder.

## Implementation Steps

- [x] Write one tool that frames a capture with the brand background, the logo and the name.
- [x] Record each published image with its size and digest.
- [x] State the rule in `AGENTS.md`, which every agent and contributor reads.
- [x] Fail CI for an image that did not go through the tool.

## Acceptance Criteria

- [x] One command brands a capture for the README, the docs and the website
- [x] CI fails for a new or changed documentation image without a record
- [x] The rule covers the theme, the sample data, the frame and the languages, and no assistant is named in it

## Evidence

- `scripts/doc-images/brand.mjs` frames, records and checks. CI runs `brand.mjs check`, which fails for an image without a record or with another digest.
- The rule is in `AGENTS.md`, "Themes and Colors" and "Documentation Images", and the other instruction files point to it.
- 166 images carry the frame, store screenshots included.
