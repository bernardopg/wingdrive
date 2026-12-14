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
last_updated: 2026-12-14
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

- [ ] Create the GitHub App "Wingbot" (name, avatar, description, homepage wingdrive.org) with the smallest permissions: contents write (registry publish), pull requests and issues write, checks write, metadata read; no organization or account permissions
- [ ] Store the App ID as a variable and the private key as a secret in a protected environment of each repository; record the key backup in the author's password manager
- [ ] Shared action `wingbot/act` in the registry repository that mints the token and posts or updates one comment per pull request
- [x] Slash commands in pull request comments from maintainers only: `/wingbot recheck`, `/wingbot publish`, `/wingbot reject <reason>` (`.github/workflows/commands.yml` in the registry (bernardopg/wingdrive-adapters#6))
- [ ] Same identity used by the app repository for release notes and dependency summaries where it helps

## Acceptance Criteria

- [ ] A registry pull request shows Wingbot's report comment and labels set by `wingbot[bot]`
- [ ] A non-maintainer's `/wingbot publish` is ignored and answered with an explanation
- [ ] Rotating the App private key is documented and tested once
