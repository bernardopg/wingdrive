---
title: Writing adapters
description: Build an adapter from the template, test it the way the registry does, and publish it in the adapter store.
order: 11.5
group: Advanced
---

Anyone can write an adapter and publish it in the [adapter store](/adapters/). An adapter is a small program, usually Python with only the standard library, that reads one source and prints its records. WingDrive runs it, keeps the records in your library and shows them in search.

## Start

```bash
wing adapter init my-notes   # a new folder from the Python template
cd my-notes
wing adapter test .          # runs every fixtures/<case> the way WingDrive does
wing adapter validate .      # the checks the registry runs on a pull request
```

The template makes one note per `.txt` file in a folder. Change its texts, config, models and `sync.py`. To try the adapter in the app before publishing, `wing adapter pack . --out ../my-registry` writes an archive and an index you can sign and add as an extra registry (`wing adapters registry add`).

## The rules

- **Read only.** An adapter reads its source. It never writes, moves or deletes anything there.
- **No telemetry.** It contacts only the hosts it needs to read its source. Nothing else.
- **Local first.** Data goes from the source to your library and nowhere else.
- **Declared access.** `adapter.toml` lists every path it reads, host it contacts, secret it needs and program it runs. The store shows that list before you install. On Linux, undeclared paths and hosts do not exist for the adapter.
- **Secrets stay secret.** Tokens are secret config fields, kept in the system keyring, never printed or committed.
- **Tested.** At least one harness case in `fixtures/` and unit tests in `tests/`, all passing without network.
- **Readable code.** Public repository, a license, no obfuscated code, no binaries, nothing loaded at run time.

A version that breaks these rules after it was published is revoked: WingDrive disables it and shows why.

## Publish

Open a pull request to [bernardopg/wingdrive-adapters](https://github.com/bernardopg/wingdrive-adapters) that adds `registry/<id>.json` with your repository, tag and commit. Wingbot checks every push and comments with the result. A maintainer reads the code and publishes it, and it reaches every WingDrive at the next index refresh.

The full guidelines, with each rule and the check that enforces it, are in `docs/core/adapter-guidelines.mdx` in the WingDrive repository.
