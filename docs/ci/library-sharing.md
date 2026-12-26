# SEC-007 sharing policy and lock verification on Linux

A protected library shares nothing until its owner chooses a policy, and it can be locked
while the daemon runs. [Sharing Policy](../core/library.mdx) lists every route that sends
content out of a library, what the policy allows and the limits.

## Run the checks

```sh
cargo test -p wing-core --test library_sharing_test -- --test-threads=1
cargo test -p wing-core --test library_lock_test -- --test-threads=1
cargo test -p wing-server --test server_process previews
(cd packages/interface && bun test src/Settings/pages/LibrarySharing.test.tsx)
```

`library_lock_test` starts the real `wing-daemon` with its own home, data folder and temporary
folder. `server_process` does the same with `wing-server`. No test needs a network.

## What the lock test searches for

The test gives the library six texts that exist nowhere else: the password, the content of a
file, the content of a file inside an archive, a file name, a tag and a search query. It reads
them back through the daemon, so each one was in memory and in the encrypted databases. After
the lock, after a restart and after a `SIGKILL` it reads every file below the home, data and
temporary folders and the output of the process, and compares names and bytes with each text.

The log level is the default one. File names can still get into the daemon log when an operation
fails, when a file goes to another device, and with `RUST_LOG=debug`.

## Observations on December 26, 2026

Ubuntu 24.04, debug build, disposable passwords.

| Probe | Observed result |
| --- | --- |
| Copy, Wingdrop, cloud sync and Google Photos from a protected library without a policy | Refused. The error names the library, the policy `off` and that nobody chose it |
| The same files sent from another library, and by jobs started without their action | Refused with the same error |
| Files pulled by a paired device, library sync in both directions, library list, state and joining | Refused. The other device reads the policy, never the library name |
| `paired_devices`, then `unrestricted`, then `off` | Each route opened and closed with the policy it needs |
| A tag created while sharing was off | Nothing was sent. The other device got it from the log after the owner chose `paired_devices` |
| Six clients that read without a pause while the library is locked | Reads were answered until the lock. Every request that began after it was refused |
| A connection that holds the database, and a 40 MiB pull in progress | The lock did not wait for them. The pull ended with "Access denied" before the end of the file |
| Requests after the lock, after a restart and after `SIGKILL` | Refused with "is locked". A missing and a wrong password were refused too |
| An archive member opened before the lock or the kill | Its readable copy was gone after the lock and after the next start |
| Search for the six texts after creating, indexing, tagging, searching, copying, renaming and deleting | No match in any file name or content, nor in the output of the daemon |
| A 32 MiB preview download in progress on `wing-server` | New requests got 423 after the lock and after a restart, and 200 after unlocking. Responses carried `no-store` |
| Memory of the daemon after the lock | Nothing held the library or its password any more. The test counts references, it does not search the memory |
| Settings > Library in Chromium | The arrow key chose the next policy. No horizontal overflow at 420 px. **Lock now** switched to the other library |

## Boundaries

The original files are readable before and after, and so are the previews in `sidecars/` of the
library folder. The test does not create any. `server_process` covers them: it checks that the
server refuses them while the library is locked. The search covers files, not the memory of the
process or deleted blocks on the disk. Windows, macOS, mobile, a real cloud account and two
physical devices were not tested.
