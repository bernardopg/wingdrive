---
id: ADAPT-004
title: "Store backend in the daemon: install, update, remove and lockfile"
status: Done
assignee: bernardopg
parent: ADAPT-000
priority: High
milestone: M5
sprint: S06
tags: [adapters, store, core, security]
depends_on: [ADAPT-001, ADAPT-003]
related_tasks: [ADAPT-005, ADAPT-009]
last_updated: 2026-12-04
---

## Description

The daemon fetches the signed index, verifies it, and installs adapters into the data directory, so
every library can use them. Installs are pinned and recorded in a lockfile, like
`dms plugins lock`, so a library restored on another device gets the same revisions.

## Implementation Steps

- [x] Fetch and cache the index; verify the signature with the bundled public key before parsing; keep the last good index for offline use
- [x] Install: download the archive, check its SHA-256 against the index, unpack into a staging directory, validate the manifest and contract version, then move it into place atomically
- [x] Update when the index pins a new commit; remove; reinstall from the lockfile
- [x] Show the permissions an adapter asks for and require consent before install and when an update asks for more
- [x] Operations `adapters.store.list`, `adapters.store.install`, `adapters.store.update`, `adapters.store.remove` and `adapters.store.refresh`, with TypeScript types generated
- [x] `wing adapters browse|install|update|remove|lock|restore`
- [x] Report a missing runtime (no `python3`) on the card instead of failing a sync

## Acceptance Criteria

- [x] Unit tests: bad signature, bad checksum, unknown contract version, path traversal in the archive, interrupted install
- [x] Integration test installs the template adapter from a local registry and syncs it
- [x] Installed AUR package installs and updates an adapter from the official registry on the author's machine
      2026-11-28, install half done: `wingdrive-bin` 3.8.2 on the laptop (isolated instance) ran
      `wing adapters browse` (index 9) and `wing adapters install obsidian`. Declining the
      permission question aborts and `--yes` installs 1.1.2 with a lockfile entry (commit 2a80a59,
      SHA-256, accepted permissions). A source made with it synced a two-note vault (2 items). The
      update half waits for a newer published version.
      Update half done the same day: after index 13 published Obsidian 1.1.3, `wing adapters outdated`
      listed "installed 1.1.2, update to 1.1.3", `wing adapters update obsidian --yes` printed "Updated
      obsidian from 1.1.2 to 1.1.3", the lockfile records 1.1.3 at 910dc81 and sequence 13, and the
      existing vault source synced again ("0 upserted, 0 deleted").

## Lock, restore and the integration test (2026-12-04)

- Update and remove were already in place (2026-11-28 above). An update is offered when the index
  publishes a higher version; the registry refuses a changed archive without a version bump
  (`_archive_changed` in `wingreg`), so a new pinned commit always comes with a new version.
  Consent: `adapters.store.install` refuses without `accept_permissions` when an adapter declares
  permissions or an update adds any (`update_needs_consent` on the card), and the CLI and the store
  sheet ask first.
- Reinstall from the lockfile: `query:adapters.store.lock` returns `adapters.lock.json`, and
  `action:adapters.store.restore` installs it elsewhere (`dry_run`, `accept_permissions`,
  `allow_newer`). The decision per adapter is `plan_restore` in
  `crates/archive/src/store/restore.rs`: already installed is left alone, the locked version is
  installed only when the registry serves the same SHA-256, a newer version needs `allow_newer`,
  and revoked versions, changed archives and ids from another registry are refused with a reason.
- CLI: `wing adapters lock [-o FILE]` and `wing adapters restore FILE [--dry-run] [--allow-newer]
  [-y]`, which shows the permissions from a dry run and asks once.
- Integration test
  `adapter_store_installs_from_a_local_registry_syncs_and_restores_the_lockfile` in
  `core/tests/library_ops_rpc_test.rs`: a loopback HTTP server serves
  `crates/archive/tests/fixtures/store/local/` (the Python template adapter `text-notes` from the
  registry, packed with `wingreg.pack`, and an index signed with its own key, with relative archive
  and icon URLs). The test adds it as an extra registry (ADAPT-001), refreshes while the official
  index answers 404, installs `text-notes` after consent, creates a source on a folder with two
  `.txt` files and a `.md`, syncs it and gets the notes `groceries` and `todo`. It then exports the
  lockfile, removes the adapter, restores it (dry run, refusal without consent, install, then
  `already_installed`) and finds it loaded in the open library. Passed locally:
  `cargo test -p wing-core --test library_ops_rpc_test adapter_store -- --test-threads=1` (2 passed).
- Unit tests: `crates/archive/tests/store_test.rs` covers the lockfile round trip and every
  restore case; `apps/cli/src/tests/rpc/adapters.rs` covers the payloads of `lock` and `restore`.

