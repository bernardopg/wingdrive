---
id: ADAPT-008
title: "Developer guidelines, template repository and `wing adapter` CLI"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: High
milestone: M5
sprint: S06
tags: [adapters, store, docs, cli]
depends_on: [ADAPT-003]
related_tasks: [ADAPT-007]
last_updated: 2026-12-04
---

## Description

Third parties need one path to publish an adapter: start from a template, follow written rules,
check locally what the bots will check, and open a pull request to the registry.

## Implementation Steps

- [x] Two templates in the registry repository, `templates/python` and `templates/rust`, each with manifest, fixtures, tests, a CI workflow that runs the harness, an icon placeholder and a README; `wing adapter init --lang python|rust` copies one into a new folder or repository
- [x] `wing adapter init|validate|test|pack` (validate runs the same checks as the bots)
      (2026-11-28: `test` and `validate` exist; `validate` runs the registry's `wingreg check`, see
      ADAPT-007. Left: `init` and `pack`.)
- [x] Guidelines in `docs/core/adapter-guidelines.mdx` and on wingdrive.org: naming, privacy (read only, no telemetry, local first), permissions, secrets, tests, review rules and reasons for rejection
- [x] Submission flow: issue form or pull request template in the registry with the checklist
      (`.github/pull_request_template.md` in the registry has the checklist: contract and
      permissions, README sections, icon, tests, tag and version)

## Acceptance Criteria

- [x] An adapter created from the template passes `wing adapter validate` and the bots without edits
      (2026-11-28: a copy of `templates/python` from registry `main` passes Structure, Code scan,
      Adapter tests and Contract harness under `wing adapter validate`, after the template gained its
      `LICENSE` in bernardopg/wingdrive-adapters#15; the same copy without `LICENSE` and with an
      undeclared host fails. The registry's tests check the template the same way on every pull
      request.)
- [x] Guidelines reviewed against the bot checks so every rule is either automated or marked as a human check

## Done (2026-12-04)

- Templates: `templates/python` (already in the registry) and `templates/rust`, added in
  bernardopg/wingdrive-adapters#16: the same text-notes adapter as a compiled program, with
  manifest, fixtures, process tests, an icon, a README and `.github/workflows/test.yml`, which builds
  it and runs `wing-adapter-test`. The same PR gives the Python template a workflow that runs its
  unit tests and the harness. The registry still refuses compiled
  adapters until ADAPT-029 enables the build workflow; the Rust README says so.
- `wing adapter init <folder> [--lang python|rust] [--name] [--registry]` copies a template from the
  registry checkout `validate` uses, names the adapter after the folder (checked against the
  schema's id pattern) and renames it in `adapter.toml`, the READMEs and, for Rust, `Cargo.toml`,
  `Cargo.lock`, the workflow and the tests.
- `wing adapter pack [dir] -o <registry folder>` writes a reproducible `<id>-<version>.tar.gz`
  (`crates/archive/src/store/pack.rs`, the same layout as `wingreg.pack`), the icon and an
  `index.json` entry with relative URLs and `community` trust, and raises the sequence; it prints the
  `minisign` command and `wing adapters registry add` (ADAPT-001).
- Guidelines: `docs/core/adapter-guidelines.mdx` (naming, privacy, permissions, secrets, code, tests,
  store page, review and reasons for rejection) and `website/src/content/docs/{en,pt}/writing-adapters.md`
  on wingdrive.org. Its last table lists every rule with the check that enforces it: Structure, Code
  scan, Adapter tests, Contract harness (Wingbot, `tools/wingreg`), the Linux sandbox, or the
  maintainer's review for the rules no check covers (read only, no telemetry, data minimization,
  secrets never printed, obfuscated code, committed binaries, impersonating names).
- Real check on Linux, 2026-12-04: `wing adapter init my-notes` from the registry checkout, then
  `wing adapter test .` (2 of 2 cases) and `wing adapter validate .` (Structure, Code scan, Adapter
  tests, Contract harness: pass) without edits; `wing adapter pack . -o registry`, signed with a test
  key, served on loopback and added to an isolated daemon with `wing adapters registry add`:
  `browse` listed "My notes (my-notes) [community, from mine]", install asked for consent, and
  `lock`, `remove`, `restore` reinstalled 0.1.0. `wing adapter init mail-dir --lang rust` built,
  passed its `cargo test` and 2 of 2 harness cases.
- Tests: `apps/cli/src/domains/adapter/mod.rs` (id rules, init for both templates, pack installs
  through `Store::install` and packs the same bytes twice) and `pack_refuses_what_the_store_cannot_install`
  in `crates/archive/tests/store_test.rs`.

