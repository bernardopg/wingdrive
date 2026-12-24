---
id: CUSTOM-008
title: Brand every documentation image by rule
status: To Do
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

- [ ] Write one tool that frames a capture with the brand background, the logo and the name.
- [ ] Record each published image with its size and digest.
- [ ] State the rule in `AGENTS.md`, which every agent and contributor reads.
- [ ] Fail CI for an image that did not go through the tool.

## Acceptance Criteria

- [ ] One command brands a capture for the README, the docs and the website
- [ ] CI fails for a new or changed documentation image without a record
- [ ] The rule covers the theme, the sample data, the frame and the languages, and no assistant is named in it
