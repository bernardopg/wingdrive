# Local registry fixture

An extra registry for the store tests, signed with its own throwaway key (`local.pub`), not with the
official registry keys or `../test.pub`.

- `text-notes-0.1.0.tar.gz`: the Python template adapter (`templates/python` of
  bernardopg/wingdrive-adapters at `ac9e0bf`), packed with `wingreg.pack(<folder>, "text-notes")`.
- `text-notes.svg`: its icon.
- `index.json`: sequence 3. Archive and icon URLs are relative to the index. It also lists an entry
  and a revocation for `sample`, an id the official fixture index publishes, which the store must
  ignore.

The secret key was not kept. To change the index, generate a new key and sign again:

```bash
minisign -G -W -p local.pub -s /tmp/local.key
minisign -S -s /tmp/local.key -m index.json -t "wingdrive-adapters index 3"
```
