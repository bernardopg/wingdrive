# Desktop package verification, 2026-12-21

This matrix records the last observed result per channel. A package build,
an uninstall or a signed download alone cannot prove recovery of a library.
“Open” means the check still needs evidence for that package.

| Platform and package | Launch | Update | File association | Rollback |
|---|---|---|---|---|
| Linux AppImage | Window and daemon passed the packaged smoke in TAURI-011 | Signed feed available. In-place library check open | Open | Open |
| Debian and Ubuntu .deb | Build passed TAURI-011. Installed window open | Managed by apt. Upgrade open | Open | Open |
| Arch wingdrive-bin | Arch desktop smoke passed TAURI-015. Installed 3.16.1-1 CLI reports 3.16.1 | Managed by pacman. Upgrade open | XDG and GIO selected wingdrive.desktop for folders on 3.16.1-1 in an isolated profile | Open |
| Linux Flatpak | CI checks installed libraries and daemon status. Window open | Bundle replacement open | Sandbox portal open | Open |
| Windows 11 x64 NSIS | 3.11.0 install, window and uninstall passed | 3.11.0 upgraded with a running daemon. Library comparison open | Open | Open |
| Windows 11 x64 MSI | 3.11.0 install, window and uninstall passed | Signed updater available. MSI upgrade open | Open | Open |
| macOS Intel DMG, preview | 3.16.1 launched on 26.7.3. Reopening from the Dock failed on that build. Retest the #759 fix | Manual replacement open | Open | Open |
| macOS Apple silicon DMG, preview | CI startup probe defined. Device run open | Manual replacement open | Open | Open |

## Evidence

- [Linux production smoke](../../.tasks/interface/TAURI-011-linux-production-bundle.md)
  and [Arch package](../../.tasks/interface/TAURI-015-linux-package-host-isolation.md).
- [Native Windows and macOS runs](../../.tasks/interface/TAURI-012-cross-platform-runtime-matrix.md),
  [desktop audit](desktop-audit.md) and [Explorer checks](m3-m4-audit.md).
- [Release channels and signed updater](../core/releases.mdx).
  The Windows 3.16.1 administrator helper reported NotSigned. The Apple
  preview is ad hoc signed. Keep publisher verification separate from
  updater integrity.
- For the Arch association check, copy the installed wingdrive.desktop to
  a temporary XDG data directory under applications. Set inode/directory
  to wingdrive.desktop in a temporary XDG config directory's mimeapps.list.
  Run `xdg-mime query default inode/directory` and `gio mime inode/directory`
  with those directories and a disposable HOME. Both returned wingdrive.desktop.
  This checks resolution. [DESK-000](../../.tasks/interface/DESK-000-default-linux-file-manager.md)
  covers launching a folder.

## Repeat before certifying a channel

1. Install the previous package in a clean profile. Launch it, index a
   disposable folder, record the library UUID, file list and SHA-256
   digests, then stop the daemon and back up the profile and data.
2. Upgrade through the indicated channel. Reopen the same library, compare
   all three records and open a folder from the system file manager.
3. In a separate profile, restore the previous package and its matching
   backup. Repeat the comparison twice. Never open a migrated database
   with an older daemon. Record the package hashes, OS, results and logs.
