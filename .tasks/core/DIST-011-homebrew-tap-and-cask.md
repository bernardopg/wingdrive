---
id: DIST-011
title: "Offer a verified Homebrew installation path"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S12
tags: [macos, homebrew, distribution]
related_tasks: [REL-002]
last_updated: 2026-12-21
whitepaper: Section 6.4
---

## Outcome

Separate the project tap from an official cask submission. Gate the latter on notarization in REL-002.

## Acceptance test

- [ ] Resolve the correct Intel and Apple silicon artifacts, check both digests and perform install, upgrade and uninstall on supported hosts.

## Engineering notes and existing criteria

## Description

Homebrew disabled official casks that fail Gatekeeper on 2026-09-01. The macOS `.dmg` is ad hoc
signed and not notarized, so homebrew/cask would refuse it until REL-002 adds a Developer ID and
notarization (USD 99 a year). A tap owned by the project has no such rule.

## Implementation Steps

- [x] Create `bernardopg/homebrew-wingdrive` with a `wingdrive` cask for the arm64 `.dmg` and a caveat about the first-run Gatekeeper prompt
- [ ] Update the cask from the release workflow (version and sha256) on stable tags
- [ ] After notarization, submit the cask to homebrew/cask if the repository meets its notability rules

## Acceptance Criteria

- [x] `brew install --cask bernardopg/wingdrive/wingdrive` installs the latest release

## 2026-12-21

[Tap revision 545e460](https://github.com/bernardopg/homebrew-wingdrive/commit/545e460)
verified both 3.16.1 DMG checksums and app layouts. The first macOS run
rejected the obsolete Catalina constraint. After its removal the
[install job](https://github.com/bernardopg/homebrew-wingdrive/actions/runs/50942606673)
installed the cask, found the app executable and uninstalled it. The
tap checks stable versions daily. A native Intel launch, upgrade and
notarization remain unverified.
