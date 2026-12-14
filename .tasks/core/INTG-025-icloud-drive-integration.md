---
id: INTG-025
title: "Assess supported iCloud Drive access"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Low
milestone: M8
sprint: S17
tags: [integrations, icloud, apple, macos, windows]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Separate OS-managed local placeholders from supported provider APIs and document platform constraints before any write path.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] On an authorized host test evicted, downloaded and unavailable files. No placeholder may be indexed as an empty file.

## Engineering notes and existing criteria

## Description

Apple offers no public iCloud Drive API for third-party apps outside Apple platforms. On macOS iCloud Drive is a local folder backed by File Provider (`~/Library/Mobile Documents/com~apple~CloudDocs`); on Windows, iCloud for Windows creates a local iCloud Drive folder. Linux has only unofficial, reverse-engineered clients that break with 2FA changes.

## Implementation Steps

1. macOS: detect the iCloud Drive folder and add it as a location with cloud status (downloaded, cloud-only) from file attributes; offer "Download now" and "Remove download".
2. Windows: detect the iCloud Drive folder of iCloud for Windows the same way.
3. Linux: record the decision (not supported, or an opt-in experimental client) in an ADR.
4. iCloud Photos: research the same constraints.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
