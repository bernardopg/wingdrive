---
id: AI-001
title: "Preview local recommendations before execution"
status: To Do
assignee: bernardopg
parent: AI-000
priority: Low
tags: [ai, agent, core]
whitepaper: Section 4.6
milestone: M9
sprint: S18
last_updated: 2026-12-14
depends_on: [AI-002, ACT-002]
---

## Outcome

Generate one reversible suggestion from an approved fixture. Explain inputs, uncertainty and the proposed action.

Prerequisites: [AI-002](../core/AI-002-create-finetuning-dataset.md), [ACT-002](../core/ACT-002-verified-recovery.md).

## Acceptance test

- [ ] Reject a suggestion and compare the entire tree. Accept another through the action system, undo it and verify restoration.

## Engineering notes and existing criteria

## Description

Implement the core AI agent that observes user behavior and proactively suggests helpful actions. The agent will use the VDFS index as its "world model" and the Action System as its method for interacting with the user's data.

## Implementation Steps

1.  Create a service that analyzes the `audit_log` table to identify user patterns (e.g., frequently moving certain file types to specific folders).
2.  Develop a mechanism for the agent to generate a structured `Action` (e.g., a `FileCopyAction`) based on its analysis.
3.  Implement a suggestion system where the agent's proposed action is presented to the user as a pre-visualized preview for one-click approval.
4.  Integrate with local models via `Ollama` for privacy-first analysis.

## Acceptance Criteria

- [ ] The agent can detect when a user repeatedly performs the same organizational task.
- [ ] The agent can propose a valid, pre-visualized `Action` to automate that task.
- [ ] The user can approve or deny the suggestion.
