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

## Boundaries

The original files are readable before and after, and so are the previews in `sidecars/` of the
library folder. The test does not create any. `server_process` covers them: it checks that the
server refuses them while the library is locked. The search covers files, not the memory of the
process or deleted blocks on the disk. Windows, macOS, mobile, a real cloud account and two
physical devices were not tested.
