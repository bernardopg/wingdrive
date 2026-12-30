---
id: ADAPT-034
title: "Give the safety screening a real classifier"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Medium
milestone: M8
sprint: S19
tags: [adapters, archive, security, search]
related_tasks: [ADAPT-031, ADAPT-033]
last_updated: 2026-12-30
---

## Description

Found during #861. The safety screening reads the text of every source, stores a verdict and hides quarantined items from the search. The classifier behind it is a stub (`SafetyModel` in `crates/archive/src/safety.rs`): it finds every text safe, so nothing is ever quarantined. The website speaks of quarantined items as if this worked.

The embeddings are a stub too (`crates/archive/src/embed.rs`). Records are marked as embedded although nothing is stored (`crates/archive/src/engine.rs`), so a real model would skip all of them.

## Implementation Steps

- [x] Compare classifiers that run on the device: license, size, speed on 20,000 notes, results in English and Portuguese, and use on the phones
- [ ] Decide between a model that people download when they want it, rules without a model, or taking the feature away. Record the decision
- [x] Until then, say on the website that nothing is quarantined yet
- [ ] Screen the records again that have a verdict of the stub, by its version
- [ ] Mark a record as embedded only when its embedding is stored

## Acceptance Criteria

- [ ] A set of known attacks and harmless texts in both languages has a measured rate of misses and false alarms, and the documentation shows it
- [ ] A source of 3.20 gets verdicts of the new classifier without a new import
- [ ] An item that was quarantined by mistake can be released by the person
- [ ] No text of a source leaves the device for the screening

## Evidence (2026-12-30)

[PR #876](https://github.com/bernardopg/wingdrive/pull/876) merged as `c0853598b`. The comparison in [the design note](../../docs/design/safety-screening.md) came from #875 (5cf444d05). It covers local options, costs and English and Portuguese examples. The site now states the limit. The owner has yet to choose a classifier or decide to remove screening. No production classifier or automatic quarantine shipped.
