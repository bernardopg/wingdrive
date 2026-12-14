---
id: REL-002
title: "Verify publisher identity for Windows and macOS"
status: To Do
assignee: bernardopg
parent: TAURI-000
priority: High
milestone: M3
sprint: S12
tags: [release, signing, windows, macos, blocked]
related_tasks: [REL-001, TAURI-016]
last_updated: 2026-12-14
whitepaper: Section 6.4
---

## Outcome

Separate updater signatures from executable signing and Apple notarization. Keep credentials external and document owner prerequisites.

## Acceptance test

- [ ] On clean hosts verify the installer chain and stapled ticket, exercise an update and reject a modified package. Keep preview labels until verified.

## Engineering notes and existing criteria

## Description

REL-001 requires WingDrive-owned signing credentials. Apple notarization/signing and Microsoft Authenticode certificates are not available in the current development environment. Record as S08 blocker.

## Acceptance Criteria

- [ ] Apple Developer ID / notarization credentials configured for macOS release signing.
- [ ] Microsoft Authenticode certificate configured for Windows release signing.
- [ ] CI secrets documented and release pipeline validates signed artifacts.

## Note (2026-11-28)

Azure Artifact Signing, which the REL-001 plan uses, is open to organizations in the USA, Canada,
EU and UK and to individuals in the USA and Canada only. As an individual in Brazil, plan for an OV
certificate from a CA such as Certum, Sectigo or SSL.com instead. The Microsoft Store (DIST-010)
and the official Homebrew cask (DIST-011) wait on this task. See
`docs/design/app-store-distribution.md`.
