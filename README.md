<p align="center">
  <img src=".github/logo.svg" alt="WingDrive" width="96" height="96" />
</p>

<h1 align="center">WingDrive</h1>

<p align="center">
  <strong>Every drive you own, in one fast file manager.</strong><br/>
  Local-first. Indexed. Yours.
</p>

<p align="center">
  <a href="https://github.com/bernardopg/wingdrive/releases/latest"><img src="https://img.shields.io/github/v/release/bernardopg/wingdrive?label=release&color=7c3aed" alt="Latest release"/></a>
  <a href="https://github.com/bernardopg/wingdrive/actions/workflows/ci.yml"><img src="https://github.com/bernardopg/wingdrive/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"/></a>
  <a href="./COVERAGE.md"><img src="https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fbernardopg%2Fwingdrive%2Fbadges%2Fcoverage.json" alt="Coverage"/></a>
  <a href="https://github.com/bernardopg/wingdrive/actions/workflows/codeql.yml"><img src="https://github.com/bernardopg/wingdrive/actions/workflows/codeql.yml/badge.svg?branch=main" alt="CodeQL"/></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-0f172a" alt="Apache-2.0"/></a>
</p>

<p align="center">
  <a href="https://aur.archlinux.org/packages/wingdrive-bin/"><img src="https://img.shields.io/aur/version/wingdrive-bin?logo=archlinux&logoColor=white&label=AUR&color=1793d1" alt="AUR"/></a>
  <img src="https://img.shields.io/badge/Linux-supported-2ea44f?logo=linux&logoColor=white" alt="Linux: supported"/>
  <img src="https://img.shields.io/badge/macOS-preview-d97706?logo=apple&logoColor=white" alt="macOS: preview"/>
  <img src="https://img.shields.io/badge/Windows-supported-2ea44f?logo=windows&logoColor=white" alt="Windows: supported"/>
  <img src="https://img.shields.io/badge/Android-supported-2ea44f?logo=android&logoColor=white" alt="Android: supported"/>
  <img src="https://img.shields.io/badge/iOS-preview-d97706?logo=apple&logoColor=white" alt="iOS: preview"/>
  <a href="https://github.com/sponsors/bernardopg"><img src="https://img.shields.io/badge/sponsor-%E2%99%A5-db2777?logo=githubsponsors&logoColor=white" alt="Sponsor"/></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#first-steps">First steps</a> ·
  <a href="#highlights">Highlights</a> ·
  <a href="#documentation">Docs</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="#support-the-project">Support</a> ·
  <a href="./README.pt.md">Português</a>
</p>

<p align="center">
  <a href="https://wingdrive.org/#film"><img src="website/public/video/wingdrive-loop.webp" alt="Files move between a phone, a laptop, a home server and a drive that run WingDrive" width="900"/></a><br/>
  <strong>One photo, every device you own.</strong><br/>
  <a href="website/public/video/wingdrive-hero.mp4">Watch the film · 42 s</a> · <a href="website/public/video/wingdrive-wingdrop.mp4">Wingdrop</a> · <a href="website/public/video/wingdrive-themes.mp4">Themes</a> · <a href="website/public/video/wingdrive-vertical.mp4">Vertical cut</a> · <a href="media-kit/">Media kit</a>
</p>

WingDrive brings folders, external drives and cloud volumes into one library. The index records file information while your originals stay in place. You can search and organize local files without a WingDrive account.

## Latest release, 3.20.0

You can copy entire folders between devices, including empty files and folders. The receiving
device asks before replacing a file. Pair with the twelve words even when discovery is blocked.
On iPhone, open received files in WingDrive, share them or save photos to your photo library.
Update both ends of a transfer. Older receivers cannot answer a conflict prompt or receive a folder.

[Release notes](https://github.com/bernardopg/wingdrive/releases/tag/v3.20.0) · [Changelog](CHANGELOG.md)

## Changes since 3.20.0

These changes are in development. They are absent from the 3.20.0 downloads.

- **Library access.** Pairing alone no longer opens a library. Choose a manager and confirm the same code on the other devices. Keep the manager available. If you lose it, you cannot change access yet. Read the [upgrade steps](docs/core/library-access.mdx) before updating.
- **File protection.** Preview a second copy on an independent disk. WingDrive verifies it and updates the index before it counts. An unfinished copy does not count. See [redundancy](docs/core/redundancy.mdx).
- **Disks and search.** Review a replacement disk before moving the index to it. Editing a file invalidates its old content hash. Folder listings and live events distinguish devices with matching paths.
- **Interrupted work.** You can pause cloud copies and resume them. Cancelling a replacement restores the old item where the storage service supports it. See [copy operations](docs/core/file-copy-operations.mdx) and [jobs](docs/core/jobs.mdx).
- **Shared data folders.** Stop all instances that use the same library folder, update them together and then restart them. Use the same version of the daemon, CLI, server and desktop app.

> **Alpha.** Linux, Windows and Android are supported. macOS and iPhone are previews. See the installation and signing notes below.

## Install

| Where | How |
|---|---|
| Arch Linux and derivatives | `yay -S wingdrive-bin` (stable), or `yay -S wingdrive-nightly` for every release including alpha, beta and rc |
| Any Linux (x86_64) | AppImage, `.deb` or Flatpak bundle from [Releases](https://github.com/bernardopg/wingdrive/releases/latest) |
| Windows 10 and 11 (x64) | `.exe` or `.msi` from [Releases](https://github.com/bernardopg/wingdrive/releases/latest). SmartScreen may warn when a build ships without Authenticode signing |
| macOS (Apple silicon or Intel), preview | `brew install --cask bernardopg/wingdrive/wingdrive` or download the [DMG](https://github.com/bernardopg/wingdrive/releases/latest). Gatekeeper may block launch until Apple notarization. |
| Android (ARM64) | APK from [Releases](https://github.com/bernardopg/wingdrive/releases/latest) |
| iPhone (iOS 18 or later), preview | Unsigned `.ipa` from [Releases](https://github.com/bernardopg/wingdrive/releases/latest), signed on the phone by [SideStore](https://sidestore.io) or AltStore with a free Apple ID ([guide](https://wingdrive.org/docs/installation/)) |
| Headless server | `docker run -d -p 8080:8080 -v wingdrive-data:/data ghcr.io/bernardopg/wingdrive/server`, or the `wing-server` archive for Linux x86_64 from [Releases](https://github.com/bernardopg/wingdrive/releases/latest) |
| Command line | `wing` ships with every desktop package and in the `wing-server` archive; Windows also gets `wing-<version>-windows-x64.zip` with `wing.exe` and `wing-daemon.exe` |
| From source | `just setup && just dev-desktop` ([guide](./docs/readme/installation.md)) |

Every release lists one `SHA256SUMS` for all files: `sha256sum -c SHA256SUMS --ignore-missing`.

After installing, WingDrive can open folders for `xdg-open` and for "Show in folder" in other apps,
start with your session and stay in the tray.

## First steps

1. **Add your folders.** On the Overview, click **Add Storage**, then **Local Folder**. WingDrive
   indexes the folder in place; nothing is moved or copied.
2. **Browse and search.** Pick a view (grid, list, columns, media, size), press <kbd>Space</kbd> for
   Quick Preview and <kbd>F3</kbd> for two panes. <kbd>Ctrl</kbd>+<kbd>Z</kbd> undoes the last
   file operation.
3. **Connect the rest.** **Settings → Integrations** signs in to Google Drive and Google Photos;
   **Pair** links your other computers.
4. **Bring in your apps.** **Sources → +** opens the adapter store: install Obsidian or GitHub and
   their notes and repositories show up in search.

The [user guide on wingdrive.org](https://wingdrive.org/docs/) walks through each step with screenshots.

## Highlights

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingListView.webp" alt="List view of a project with expanded folders and Git emblems"/>
      <p><strong>Work where your code lives.</strong> Git emblems on files and folders, expandable
      folders in the list, and a terminal docked under the view (F4) that follows you around.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingSearch.webp" alt="Search with kind, extension, size and date filters"/>
      <p><strong>Find it in seconds.</strong> Search refines by kind, extension, size, date and hidden
      files, with counts over the whole result.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingMediaView.webp" alt="Media view of a photo folder"/>
      <p><strong>See folders your way.</strong> Grid, list, columns, media and size views, sections by
      kind or date, and Quick Preview for images, video, audio, PDF, text and code.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingContextMenu.webp" alt="Context menu with compress options"/>
      <p><strong>Everything a file manager should do.</strong> Copy To and Move To, compress and
      extract, templates, Dolphin service menus, permissions, SHA-256 checksums, and undo.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingIntegrations.webp" alt="Settings, Integrations with Google accounts and cloud sync"/>
      <p><strong>Your clouds, like local folders.</strong> Sign in to Google Drive and Google Photos
      from Settings, with several accounts. Copy, move, edit in your own apps and keep folders in
      sync both ways.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingOverview.webp" alt="Overview with storage, devices, locations and volumes"/>
      <p><strong>Every drive at a glance.</strong> The Overview sums up storage, indexed files,
      devices, locations and volumes, and is where you add storage, pair devices and set up sync.</p>
    </td>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/public/WingAdapterStore.webp" alt="Obsidian's details in the adapter store: the paths it reads, no network, and the access enforced on this computer"/>
      <p><strong>Bring your other apps in.</strong> The adapter store installs adapters for Obsidian
      and GitHub, with the files, hosts and secrets each one needs shown before you install. On Linux
      they run isolated in a sandbox.</p>
    </td>
    <td width="50%" valign="top">
      <img src="docs/public/WingAdapterSource.webp" alt="A synced Obsidian vault: six notes with their paths and text"/>
      <p><strong>Search them with your files.</strong> Notes, repositories, issues and pull requests
      become sources you browse and search; every sync reads only what changed.</p>
    </td>
  </tr>
</table>

**Also in the box**

- Every file gets a BLAKE3 content identity, so the same file on two devices is one file.
- Pair your own devices over Iroh/QUIC to sync the library and send files with Wingdrop.
- Google Drive and Google Photos with several accounts: browse, copy, edit in local apps, sync folders
  and upload photos. OneDrive with your own Microsoft app registration. S3, Dropbox, Azure Blob and
  GCS as volumes through OpenDAL.
- An adapter store with signed, reviewed adapters (Obsidian, GitHub) that show their permissions
  before install, run isolated with bubblewrap on Linux and update with a badge when a new version
  is out. Write your own in Python or any language: [registry](https://github.com/bernardopg/wingdrive-adapters).
- `wing` CLI and `wing-server` for scripts and headless machines, both on the same daemon.
- English and Brazilian Portuguese, and themes such as Catppuccin, Gruvbox, Dracula and Tokyo Night.

## Documentation

| Topic | Start here |
|---|---|
| User guide, with screenshots | [wingdrive.org/docs](https://wingdrive.org/docs/): [First run](https://wingdrive.org/docs/first-run/) · [Explorer](https://wingdrive.org/docs/explorer/) · [Cloud volumes](https://wingdrive.org/docs/cloud/) · [Adapters](https://wingdrive.org/docs/adapters/) · [Devices](https://wingdrive.org/docs/devices/) |
| Adapters | [User guide](https://wingdrive.org/docs/adapters/) · [Catalog](https://wingdrive.org/adapters/) · [Adapter contract](./docs/core/adapters.mdx) · [Store design](./docs/design/adapter-store.md) · [Publish one](https://github.com/bernardopg/wingdrive-adapters/blob/main/CONTRIBUTING.md) |
| Install and first run | [Installation](./docs/readme/installation.md) · [Get started](./docs/overview/get-started.mdx) |
| Libraries and locations | [Manage libraries](./docs/overview/manage-libraries.mdx) · [Add locations](./docs/overview/add-index-locations.mdx) |
| Server and CLI | [Self-hosting](./docs/overview/self-hosting.mdx) · [Linux deployment](./docs/cli/linux-deployment.mdx) · [CLI](./docs/cli/overview.mdx) |
| Devices and sync | [Pairing](./docs/core/pairing.mdx) · [Library sync](./docs/core/library-sync.mdx) · [Cloud](./docs/core/cloud-integration.mdx) · [Integrations](./docs/core/integrations.mdx) |
| How it works | [Architecture](./docs/readme/architecture.md) · [Core architecture](./docs/core/architecture.mdx) · [Indexing](./docs/core/indexing.mdx) |
| Extensions | [Extension SDK](./docs/extensions/introduction.mdx) |
| Contributing | [CONTRIBUTING](./CONTRIBUTING.md) · [AGENTS](./AGENTS.md) · [Dev environment](./docs/core/development-environment.mdx) · [Testing](./docs/core/testing.mdx) |
| Project | [Changelog](./CHANGELOG.md) · [Coverage](./COVERAGE.md) · [Roadmap](./.tasks/ROADMAP.md) · [Security](./SECURITY.md) · [Credits](./CREDITS.md) |

## How it works

One `wing-daemon` owns all state. The desktop app (Tauri 2 + React 19), the `wing` CLI and
`wing-server` with its web interface are thin clients that speak JSON-RPC to it; the mobile app
embeds the same Rust core. Stack: Rust, Tokio, SQLite (SeaORM), Iroh/QUIC, BLAKE3, OpenDAL.

Privacy by design: indexing, thumbnails and search run on your machine, traffic between paired
devices is encrypted, and destructive operations are guarded (secure delete refuses copy-on-write
filesystems, copies refuse to write into their own source, system mounts are never ejected).
Adapters are separate processes: on Linux each runs in bubblewrap with only the paths it declares
and no network unless it declares hosts, and it never sees WingDrive's own tokens.

## Roadmap

| Milestone | What it brings |
|---|---|
| **M1** · done | A reliable desktop file manager on Linux, from a production bundle |
| **M2** · done | Default file manager integration on Linux and dual-pane Explorer (F3). Desktop coverage follow-up remains open |
| **M3** · now | Installation, upgrades, signing and native tests per platform |
| **M4** · done | Verified file recovery, folder mirrors and synchronization |
| **M5** · done | Resource limits for indexing, incremental and semantic search |
| **M6** · in progress | Verify an independent second copy and test recovery on physical disks |
| **M7** · in progress | Control paired device access, recover management and limit guest access |
| **M8** · later | Verify storage providers and the freshness of imported sources |
| **M9** · later | Previews, permission-limited extensions and optional local assistance |

The live plan, sprint by sprint, is in [`.tasks/`](./.tasks/ROADMAP.md).

## Support the project

WingDrive is built in the open by one developer. If it saves you time, consider
[sponsoring on GitHub](https://github.com/sponsors/bernardopg). Bug reports, ideas and pull
requests help just as much: [Issues](https://github.com/bernardopg/wingdrive/issues/new/choose) ·
[Discussions](https://github.com/bernardopg/wingdrive/discussions).

## Contact

- Website: [wingdrive.org](https://wingdrive.org)
- Discord: [WingDrive server](https://discord.gg/n8uwvrYMCh)

**Bernardo Gomes**, author and maintainer

- Email: [bernardo.gomes@bebitterbebetter.com.br](mailto:bernardo.gomes@bebitterbebetter.com.br)
- Personal site: [bebitterbebetter.com.br](https://bebitterbebetter.com.br)
- Instagram: [@be.pgomes](https://instagram.com/be.pgomes)

Report security issues privately through [GitHub Security Advisories](https://github.com/bernardopg/wingdrive/security/advisories/new) ([SECURITY.md](./SECURITY.md)), not in public issues.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org). Only programs that GitHub Actions builds from this
repository are signed, and each signing request is approved by hand.

- Committers and reviewers: [Bernardo Gomes](https://github.com/bernardopg). Pull requests from
  other contributors are reviewed before they are merged.
- Approvers: [Bernardo Gomes](https://github.com/bernardopg).
- Privacy: this program will not transfer any information to other networked systems unless
  specifically requested by the user or the person installing or operating it. The checks it can
  make on its own, and how to turn each one off, are in the
  [privacy policy](https://wingdrive.org/privacy/).

The full policy is at [wingdrive.org/code-signing](https://wingdrive.org/code-signing/).

## License

[Apache-2.0](./LICENSE). WingDrive started from the Spacedrive codebase; that origin and every
third-party notice are in [CREDITS.md](./CREDITS.md). File-kind icons in `packages/assets/icons` stay
under GPL-3.0-only.
