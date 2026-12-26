# SEC-011 restore verification on Linux

A password-protected library is backed up on one profile and restored on another with no
network. [Backup and Restore](../core/library.mdx) lists what a backup holds and its limits.

## Run the checks

```sh
cargo build --bin wing-daemon
python3 scripts/tests/library_restore_smoke.py
cargo test -p wing-core --test library_restore_test -- --test-threads=1
```

The smoke test needs Python 3 and util-linux `unshare`. It starts two daemons with separate
homes and data folders. The second runs in a network namespace that has only the loopback
interface. The password is random and goes to the second half through a pipe. The script
deletes its temporary tree at the end.

## Observations on December 26, 2026

| Probe | Observed result |
| --- | --- |
| Back up an open protected library | `library.json`, `library.db`, `jobs.db` and `sync.db`, each with its size and digest in `backup.json`. No database had a plain SQLite header. |
| Network during the restore | Only `lo` existed. A connection to an outside address failed with "Network is unreachable". |
| Missing and wrong password | Refused. The digests of the source, backup, original files and existing libraries stayed equal. |
| `library.db`, `jobs.db`, `library.json` and `backup.json` cut in half | Refused, with the same digests. |
| Restore with the correct password | Same library UUID. File, content, tag, location and job references were equal over RPC. |
| Search the temporary tree, with debug logs, for the password | No match. This does not measure process memory. |
| Rust suite | Every column of 11 index tables was equal, search vectors included. It also covers a changed byte, a tampered page, crafted paths, a newer schema, repeated and simultaneous restores. |

## Boundaries

The original files are not in the backup and need their own. The run used small libraries on
one Linux machine. It did not cover a power loss during the final rename, Windows, macOS,
mobile, or cloud accounts and paired devices after a restore.
