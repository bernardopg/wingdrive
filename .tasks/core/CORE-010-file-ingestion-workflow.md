---
id: CORE-010
title: "Preview incoming batches before ingestion"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: Medium
tags: [core, vdfs, ingestion, workflow]
whitepaper: Section 4.4
milestone: M8
sprint: S19
last_updated: 2026-12-14
depends_on: [ADAPT-030]
---

## Outcome

Separate provider reads, duplicate detection, destination approval and durable cursor advancement.

Prerequisites: [ADAPT-030](../adapters/ADAPT-030-source-search-follow-ups.md).

## Acceptance test

- [ ] Cancel midway and retry an import containing duplicates. Every accepted record has one provenance link and failed records remain retryable.

## Engineering notes and existing criteria

## Description

Implement the "Ingest Location" workflow, which provides a quarantine zone for new file uploads. This will allow for user-configurable processing of new files before they are added to the main library.

## Implementation Steps

1.  Design the concept of an "Ingest Location", a special type of location where new files are placed.
2.  Implement a workflow engine that can apply a series of processing steps to files in the Ingest Location.
3.  Develop a set of default processing steps (e.g., virus scanning, metadata extraction, AI analysis).
4.  Allow users to configure the processing steps for each Ingest Location.

## Acceptance Criteria

- [ ] A user can configure an Ingest Location.
- [ ] New files uploaded to the Ingest Location are processed according to the configured workflow.
- [ ] Processed files are moved to their final destination in the library.
