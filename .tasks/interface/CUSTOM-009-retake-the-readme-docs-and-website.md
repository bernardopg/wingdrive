---
id: CUSTOM-009
title: "Retake the README, docs and website images"
status: Done
assignee: bernardopg
parent: CUSTOM-000
priority: High
milestone: M11
sprint: S08
tags: [docs, brand, website]
last_updated: 2026-12-24
---

## Description

Replace every documentation image with a branded capture of WingDrive Dark with neutral sample data.

## Implementation Steps

- [x] Prepare sample files, devices and sources with neutral names.
- [x] Script the captures so that they can be repeated.
- [x] Replace the images of the README files, `docs/public` and the website.
- [x] Look at each image and correct its alternative text.

## Acceptance Criteria

- [x] Every desktop and web image shows WingDrive Dark, the brand frame and neutral data
- [x] No image shows a real user, host, address or account
- [x] Images of the same kind have the same size
- [x] The website builds and its pages show the new images

## Evidence

- `demo-server.sh`, `demo-home.mjs` and `capture.mjs` in `scripts/doc-images` repeat every capture from sample data.
- Each image was looked at after the last run. Sizes: 1960 px wide for windows and panels, 960 px for phones.
- The website builds 87 pages. The installation, themes, adapters and home pages load every image.
