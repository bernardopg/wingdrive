---
id: ADAPT-017
title: "Make adapter release notices idempotent"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Low
milestone: M8
sprint: S19
tags: [adapters, discord, automation, partial]
depends_on: [ADAPT-007]
related_tasks: [ADAPT-016]
last_updated: 2026-12-26
whitepaper: Section 6.8
---

## Outcome

Validate the existing notification path against release metadata and permission changes. Use a local receiver.

Prerequisites: [ADAPT-007](../adapters/ADAPT-007-registry-review-bots.md).

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Replay a tag and simulate a delivery failure. Capture one correctly localized payload per version without posting to a live channel.

## Engineering notes and existing criteria

## Description

The `#adapters` channel in the DEVELOPMENT category of the WingDrive Discord server (created on
2026-11-24) receives one post per published adapter and per adapter update, sent by Wingbot from the
registry's publish workflow.

## Implementation Steps

- [x] Webhook for `#adapters` stored as a secret in the registry's publish environment (`DISCORD_ADAPTERS_WEBHOOK`; since 2026-12-26 in its own `discord` environment, read only by the `announce` job)
- [x] Embed with icon, name, version, two-line summary, author, trust level, permissions, changelog excerpt and links to the store page and the source (bernardopg/wingdrive-adapters#20: commit subjects or a compare link, and access in words; the footer has the index number instead of a source link)
- [x] Separate wording for a new adapter, an update, a security fix and a revocation (`wingreg announce`)
- [x] A failed delivery retries, does not fail the publish and can run again alone, because `announce` is a separate job that reads both indexes from the releases (bernardopg/wingdrive-adapters#20)
- [ ] Running `announce` again after a successful delivery does not post twice
- [x] Channel set so only Wingbot and maintainers post; members can react and open threads (@everyone denied Send Messages, allowed reactions, history, public threads and messages in threads, 2026-11-25)

## Acceptance Criteria

- [x] A test publish posts the expected embed in `#adapters` (index-5 to index-8 posted as Wingbot with avatar, PNG thumbnail, author, footer)
- [x] A revocation posts a warning that names the affected versions (unit test in `tests/test_wingreg.py`)
