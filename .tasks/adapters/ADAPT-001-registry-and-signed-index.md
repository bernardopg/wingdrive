---
id: ADAPT-001
title: "Registry repository and signed index format"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: High
milestone: M5
sprint: S06
tags: [adapters, store, registry, security]
related_tasks: [ADAPT-004, ADAPT-007]
last_updated: 2026-12-04
---

## Description

Create the official registry `bernardopg/wingdrive-adapters` and the format of its index. It lives under the author's personal account, next to the app repository. Each
entry points at an adapter repository and pins what gets installed, so an install is reproducible
and a later push to the adapter repository changes nothing until the registry moves the pin.

## Implementation Steps

- [x] Entry schema (JSON Schema in the registry): `id`, `name`, `summary` (at most two lines, 140 characters), `description`, `icon`, `repository`, `commit`, `version`, `archive_sha256`, `author`, `license`, `platforms`, `runtime` (`python3` script or compiled `binary`), `artifacts` (one archive and SHA-256 per target for compiled adapters), `permissions`, `trust` (`official`, `verified`, `community`), `categories`, `homepage`
- [x] Repository layout: `registry/<id>.json` (one entry per adapter), `adapters/<id>/` (official adapters, reviewed like any other), `templates/`, `drafts/`, `schema/`, `.github/workflows/`; Wingbot builds `index.json` from `registry/`
- [x] An entry points either at a folder of this repository (official adapters) or at a third-party repository and tag
- [x] Archive built from the pinned commit (`git archive`) and its SHA-256 recorded at publish time
- [x] Index signed with an Ed25519 key in minisign format. The private key lives only in a protected GitHub environment (`registry-publish`) of the registry repository that needs the maintainer's approval for every run, with an offline backup in the author's password manager; nobody else and no other workflow can read it
- [x] WingDrive bundles two public keys, the active one and a standby one, so a lost or leaked key is replaced by a registry release plus an app release without breaking installed apps
- [x] Index published as a release asset and on wingdrive.org (`/adapters/index.json` and `.minisig`)
- [x] Support for extra registries by URL with their own public key, off by default
- [x] Key rotation and revocation procedure written down: promote the standby key, generate a new standby, ship it in the next app release, and add a revocation list to the index for compromised adapter versions

## Acceptance Criteria

- [x] Schema and an example entry merged in the registry repository
- [x] The publish workflow produces `index.json` and a signature that `minisign -V` accepts
- [x] A tampered index or archive fails verification in a unit test of the daemon (ADAPT-004)
- [x] Docs in `docs/core/adapter-store.mdx` describe the format, trust levels and signing

## State (2026-12-02)

The registry publishes the signed index as a release asset (`index-17`: `index.json`,
`index.json.minisig` and the three adapters). `https://wingdrive.org/adapters/index.json` still
answers 404, so the criterion stays open.

## Extra registries and the site mirror (2026-12-04)

- Extra registries: `crates/archive/src/store/registries.rs`. None by default; the user adds one
  with a name, the URL of its `index.json` (https, or http on loopback) and its minisign key
  (`wing adapters registry add <name> <url> --key @file.pub`, or
  `action:adapters.store.registries.add`). Its index is verified with its own key only, its
  sequence is tracked apart, and the merge (`merge_indexes`) shows its adapters as `community`,
  ignores ids the official registry publishes and drops its revocations of adapters it does not
  publish. Installed adapters remember their registry: updates come only from it and the registry
  cannot be removed while one remains. Archive and icon URLs may be relative to the index, so a
  registry can be a static folder. Tests: five new cases in `crates/archive/tests/store_test.rs`
  and the local registry integration test of ADAPT-004.
- Docs: `docs/core/adapter-store.mdx` already described the format, trust levels, signing,
  checks, revocation, consent and updates; it now also has "Lock and restore" and "Extra
  registries".
- Site mirror: `website/src/pages/adapters/index.json.ts` and `index.json.minisig.ts` copy the
  latest index and the signature of the same sequence (from the `index-<sequence>` release) into
  the build, and `website.yml` checks that the trusted comment names the index's sequence. A local
  build wrote `dist/adapters/index.json` (sequence 17) and its signature, and
  `minisign -V -p crates/archive/keys/active.pub` verified them. The criterion closes when the
  deployed `https://wingdrive.org/adapters/index.json` answers.

## Closed 2026-12-04

After #676 merged, the Website workflow deployed `main` (11:09 UTC). `https://wingdrive.org/adapters/index.json`
answers 200 `application/json` and `/adapters/index.json.minisig` 200; `minisign -V -p
crates/archive/keys/active.pub` verifies the pair ("Trusted comment: wingdrive-adapters index 17").

