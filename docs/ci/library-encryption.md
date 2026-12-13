# SEC-002 verification on Linux

The encrypted library uses SQLCipher for the index, job queue, peer log, archive registry
and each archive source. The SQLx pool hook calls `sqlite3_key` on each connection.
The SQLCipher header holds a separate salt for each database. The key derivation test
queries `cipher_kdf_algorithm` on two simultaneous connections.

## Run the checks

From the repository root on Linux, build the CLI and daemon together. The smoke test
needs Python 3, SQLite and util-linux `setsid`. It creates a temporary home, a named
daemon instance and two libraries with one randomly generated password. It removes
the temporary tree after stopping the daemon.

```sh
cargo build --bin wing --bin wing-daemon
python3 scripts/tests/library_encryption_smoke.py
cargo test -p wing-core --test library_encryption_test --test library_test --test library_manager_test
cargo test -p wing-cli --bin wing library
cargo clippy -p wing-core --lib --test library_encryption_test -p wing-cli --bin wing -p wing-archive -- -D warnings
cargo deny --all-features --locked check
(cd packages/interface && bun test src/components/modals/modals.test.tsx)
bun run typecheck
```

## Observations on December 13, 2026

![Successful reads and unlocks by credential](../images/library-unlock.svg)

| Probe | Observed result |
| --- | --- |
| Create via RPC and via CLI | Both libraries created. The CLI asked twice and did not echo the secret. |
| Read the index, job queue and sync log from each library with Python SQLite | All six schema reads failed with “not a database”. All six 16-byte headers differed. |
| Restart the daemon and open via RPC | Missing and wrong passwords failed separately. The correct password returned the original UUID. |
| Reopen the second library via CLI | One hidden prompt, exit code 0. |
| Search temporary files including debug logs for the generated password | Zero exact matches. This check does not measure process memory. |
| Rust library suites | 18 passed (2 encryption, 5 manager, 11 lifecycle). Two simultaneous connections read the marker and reported PBKDF2-HMAC-SHA512. A fresh library handle read the marker and reopened an archive source after migration checks. |
| CLI library filter | 61 tests passed. The separate terminal probe exercised both hidden prompts against a live daemon. |
| Modal suite | 17 tests passed, including mismatched passwords, opening and web visibility. |
| Desktop dialog in Chromium | Create, restart the daemon and unlock through a local RPC bridge. The capture contained 362 frames over 6.02 seconds at 60 fps with no dropped frames according to `sim-fps`. |

![Desktop creation and unlock dialogs](../images/library-encryption.png)

The recording used the Portuguese React component, an emulated desktop platform and
a real Linux daemon. The bridge supplied the creation event. The recording measures
capture cadence on Xvfb. It does not establish frame rates in packaged Tauri builds.
Earlier captures with simulated replies dropped one or two frames.

## Boundaries

The password is supplied to the local daemon for each unlock. Clients that can access
the running daemon can use an open library. The tests address local database files at rest.
They do not establish transport security, protection of original files, previews, vector
indexes, exports or configuration, or encryption of remote replicas. They do not cover
in-place conversion, password rotation, recovery of a lost password or other platforms.
