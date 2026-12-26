---
id: ADAPT-016
title: "Scope Wingbot registry automation"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, automation, github, bot, partial]
related_tasks: [ADAPT-007, ADAPT-017]
last_updated: 2026-12-26
whitepaper: Section 6.8
---

## Outcome

Document the minimum GitHub App permissions and installation scope for its intended registry workflows.

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Use a test repository to replay a webhook and revoke installation. Verify idempotence and absence of credentials in job logs.

## Engineering notes and existing criteria

## Description

Wingbot already posts on Discord. On GitHub it becomes a GitHub App owned by the author's account,
installed on `bernardopg/wingdrive` and `bernardopg/wingdrive-adapters`. Workflows mint a short-lived
installation token with `actions/create-github-app-token`, so review comments, labels, publish
commits and release notes come from `wingbot[bot]` with its own avatar instead of
`github-actions[bot]`. The logic stays in GitHub Actions, which costs nothing on public repositories;
there is no server to run.

## Implementation Steps

- [x] Create the GitHub App "Wingbot" with the smallest permissions: pull requests and issues write, contents and metadata read, no organization or account permission, no webhook. It has no contents write: merges and releases stay with the workflow token, so the App key cannot publish an index (2026-12-26). Replaced the same day, see "Contents write added" below
- [x] Installed on `bernardopg/wingdrive` and `bernardopg/wingdrive-adapters` only (confirmed with an installation token, 2026-12-26)
- [x] App ID as a variable, private key as a secret. In `wingdrive` both live in the `wingbot` environment, which only accepts `main`
- [x] A backup of the key is in the author's password manager (compared by hash, 2026-12-26)
- [x] Contents write added: Wingbot merges, and releases the registry's index and the app. The signing job has no write access, so the App's key alone still cannot sign an index. No workflows permission (bernardopg/wingdrive-adapters#25, #837)
- [x] Code review of pull requests in both repositories (`wingbot-review.yml`, `scripts/wingbot/review.py`; #837)
- [x] One comment per pull request, posted or updated by `review.yml` in the registry
- [x] Slash commands in pull request comments from maintainers only: `/wingbot recheck`, `/wingbot publish`, `/wingbot reject <reason>` (`.github/workflows/commands.yml` in the registry (bernardopg/wingdrive-adapters#6))
- [x] Same identity for the labels of pull requests in the app repository (`.github/workflows/labeler.yml`), with `github-actions[bot]` as the fallback
- [x] `/wingbot help` for everyone, a greeting for first contributions and labels in the registry (bernardopg/wingdrive-adapters#20)

## Acceptance Criteria

- [x] A registry pull request shows Wingbot's report comment and labels set by `wingdrive-wingbot[bot]` (bernardopg/wingdrive-adapters#20)
- [ ] A non-maintainer's `/wingbot publish` is ignored and answered with an explanation
- [ ] Rotating the App private key is documented and tested once
