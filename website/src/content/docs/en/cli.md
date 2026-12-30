---
title: The wing CLI
description: Drive the WingDrive daemon from your terminal and scripts.
order: 9
group: Advanced
---

`wing` is the command-line client for the WingDrive daemon. It talks to the same daemon as the desktop app, so a script and a window always see the same library.

## Daemon

```bash
wing start               # start the daemon in the background
wing start --foreground  # run in the foreground with logs
wing status              # daemon, library and network status
wing stop
wing restart
wing logs                # view and follow logs
```

## Libraries and locations

```bash
wing library create "Personal"
wing library list
wing library switch <library>

wing location add ~/Pictures --name "Pictures"
wing location list
wing location rescan <location>
wing location remove <location>
```

In builds after 3.20.0, use `wing location accept-disk <location-id>` to compare the index with a replacement disk. This checks paths and sizes only. Review the differences before adding `--apply`. Files missing from the new disk leave the index along with their tags. If a scan fails to start, WingDrive has already accepted the disk. Run `wing location rescan <location-id>` for each location in the warning.

Use `wing library create Archive --password` for a new library with encrypted databases.
After the daemon restarts, run `wing library open /path/to/Archive.winglibrary --password`.
Enter the password at the hidden prompt. WingDrive cannot recover it.
Original files, previews and configuration remain outside these databases.
Other clients can use the library while the daemon has it open. `wing library lock` closes it, and the next `open` needs the password again.

A library with a password shares nothing until you choose a policy:

```bash
wing library sharing                  # show the policy and the lock state
wing library sharing paired-devices   # copies, Wingdrop and sync with your paired devices
wing library sharing unrestricted     # also cloud services and unencrypted exports
wing library sharing off
```

```bash
wing library export ~/Backups/archive              # back up an open library to a new folder
wing library restore ~/Backups/archive --password  # restore it as a new library, offline
```

A restore never overwrites a library, and refuses a damaged backup or a wrong password. The backup holds the index, tags and job history, not your files. Back those up separately.

## Indexing and search

```bash
wing index start ~/Projects
wing index verify <location>     # compare the index with the disk
wing search files "invoice 2026"
wing search files "invoice 2026" --background
wing search results <query-id> --wait
wing search cancel <query-id>
```

Use the query ID returned by `--background`. Keep the same library open. Run `wing search results <query-id>` without `--wait` to inspect progress. Results expire after two minutes or sooner if newer searches fill the cache.

For indexed filenames, use `wing search files invoice --mode normal --sort-field relevance` to rank by topic. A name like `invoice-pagamento.txt` has a payment clue. The query still requires a keyword match. Use `--mode fast` to skip topic scoring. In Explorer, open Filters and select By filename topic.

Use `wing search files invoice --mode semantic` to find related files even when the name has no matching keyword. In Explorer, select **Similar names and text** under Filters. Indexed names work in shallow mode. Deep indexing also lets the first search read supported local text files and reuse extracted text. Later searches reuse vectors in the library. Add `--background` for a large location.

## Files

```bash
wing file list ~/Downloads
wing file info ./report.pdf
wing file copy ./a.txt --destination ~/Backup/
wing file rename ./old.txt new.txt
wing file mkdir ~/Projects new
wing file delete ./tmp.log
wing file undo                   # reverse the last copy, move, rename, trash or creation
wing file history                # what can still be undone
```

When the daemon finds a conflict, `wing file copy` asks whether to overwrite, rename or cancel. You can use a destination from `wing location list`, such as `--destination local://studio/home/ana/Backup`. Add `--dry-run` to preview the copy.

## Jobs

```bash
wing job list
wing job monitor                 # live progress
wing job pause <job>
wing job resume <job>
wing job cancel <job>
```

## Network, devices and volumes

The `wing access` commands require a build after 3.20.0 on both devices. See [library access](/docs/devices/#what-a-paired-device-may-see).

```bash
wing network status
wing network pair generate
wing network pair join "<12 words>"
wing network devices
wing network wingdrop send "iPhone" ./file
wing network wingdrop send "iPhone" ./file --wait   # ends with the drop, with an exit code for scripts
wing network nearby receive --bind 192.168.1.20 --output ./file
wing network nearby send --bind 192.168.1.10 "<invite>" ./file
wing settings set --network-transport tailscale --tailscale-peers 100.64.0.2
wing network sync libraries "iPhone"      # libraries a paired device has
wing network sync setup "iPhone"          # share the current library with it
wing access list                          # what each paired device may see
wing access grant "iPhone" --library Photos --role viewer
wing access revoke "iPhone"               # nothing, only Wingdrop
wing devices rename "Office desktop"
wing volume list
wing cloud                       # interactive cloud setup
```

For scripts, `wing --format json access list` returns the `devices` and `requests` arrays. Add a device name after `list` to filter both.

If a device has access to everything, changing access to one library stops automatic sharing of future libraries. The CLI asks before making that change. Use `--yes` to confirm in a script.

## Settings, trash and more

```bash
wing settings show                       # the daemon's settings
wing settings set --theme dark
wing trash list
wing trash restore <trash-id>
wing trash restore --path local://studio/home/ana/report.pdf
wing tag files <tag>
wing file favorite ./report.pdf
wing file chmod 755 ./run.sh
wing volume track <fingerprint>
wing media thumbnail ./photo.jpg
wing archive compress ./a ./b --name bundle
wing sources list
```

Restore uses this device's trash. If two devices share the name `studio`, use `local://local/home/ana/report.pdf` to select this one.

## Multiple instances

Run isolated daemons side by side, for testing or to keep libraries apart:

```bash
wing --instance test start
wing --instance test library create "Test"
wing --instance test stop
```

## Updates

```bash
wing update    # check for a newer release and print how to install it
```

Every command has `--help`.
