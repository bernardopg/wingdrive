---
title: Installation
description: Install WingDrive on Linux, Windows, macOS, Android, a server, or build it from source.
order: 2
group: Start
---

Get prebuilt packages from the [download page](/download/) or from [GitHub Releases](https://github.com/bernardopg/wingdrive/releases/latest). Every release ships one `SHA256SUMS` file to verify any download.

## Linux

Linux (x86_64) is the supported platform.

### AppImage

Runs on any distribution without installing anything system-wide:

```bash
chmod +x WingDrive-*-x86_64.AppImage
./WingDrive-*-x86_64.AppImage
```

### Debian, Ubuntu and derivatives

```bash
sudo apt install ./WingDrive-*-amd64.deb
```

### Flatpak

The release also ships a Flatpak bundle on the GNOME 51 runtime:

```bash
flatpak install --user WingDrive-*-x86_64.flatpak
flatpak run com.wingdrive.desktop
```

The sandbox sees fewer mounts than a native install, so the `.deb`, the AppImage and the AUR packages remain the recommended Linux installs.

### Arch Linux and derivatives (AUR)

Two packages install the same release AppImage, and they conflict with each other:

- `wingdrive-bin` follows stable releases only.
- `wingdrive-nightly` follows every release, alpha, beta and rc included. A stable release updates it too, so it is never behind `wingdrive-bin`.

```bash
yay -S wingdrive-bin        # or: yay -S wingdrive-nightly
```

Without an AUR helper:

```bash
git clone https://aur.archlinux.org/wingdrive-bin.git
cd wingdrive-bin
makepkg -si
```

## Windows 10 and 11

Download the NSIS installer (`.exe`) or the `.msi` for x64. SmartScreen may warn on builds without Authenticode signing. Check the file against `SHA256SUMS`:

```powershell
Get-FileHash .\WingDrive-*-x64-setup.exe -Algorithm SHA256
```

## Android

Download the ARM64 APK from the [download page](/download/) and compare its SHA-256 digest with `SHA256SUMS`. Open the APK on your phone to install it. Android may ask you to allow installation from the app that opened the file.

On first start, allow **All files access** so WingDrive can list, copy, move and index the folders you choose. To see your computer's locations on the phone, open **Network → Generate Code** on one device and scan the QR code (or type the words) on the other. In builds after 3.20.0, each device asks what the other one may see: answer on the computer to [give the phone access](/docs/devices/#what-a-paired-device-may-see). To keep syncing and receiving files with the screen off, turn on **Settings → Background → Keep running in the background**: WingDrive shows a notification while it runs and asks for unrestricted battery use when the phone limits it.

<div class="shots">
<figure class="shot">
<a href="/img/docs/android-overview-en.webp"><img src="/img/docs/android-overview-en.webp" width="540" height="793" loading="lazy" alt="Overview of the library on Android: total storage, indexed files, devices and library size"></a>
<figcaption>The library at a glance.</figcaption>
</figure>
<figure class="shot">
<a href="/img/docs/android-file-actions-en.webp"><img src="/img/docs/android-file-actions-en.webp" width="540" height="793" loading="lazy" alt="Actions for a file: favorites and tags, open with, share, copy, move, rename and move to trash"></a>
<figcaption>Copy, move, rename or trash any file.</figcaption>
</figure>
<figure class="shot">
<a href="/img/docs/android-pair-en.webp"><img src="/img/docs/android-pair-en.webp" width="540" height="793" loading="lazy" alt="Pairing screen with a QR code and the twelve words to type on the other device"></a>
<figcaption>Pair with a QR code or twelve words.</figcaption>
</figure>
</div>

A Google Play release is in preparation. Until then, the APK on GitHub is the way to install and update.

## Updates

The AppImage and the Windows installers update themselves. In **Settings → General → Updates** you see the channel, check on demand and install with a restart; WingDrive can also check once after it starts and notify you. Every update is signed with the WingDrive updater key and checked before it installs.

The AUR packages and the `.deb` update through your package manager (`yay`, `pacman` or `apt`), so WingDrive never writes over files the package manager owns.

Self-updating starts with 3.4.0. If you run an older AppImage or Windows installer, download 3.4.0 by hand once.

## macOS (preview)

Homebrew selects the correct image for your Mac. Install the preview with the first command and use the second for later updates.

```sh
brew install --cask bernardopg/wingdrive/wingdrive
brew upgrade --cask wingdrive
```

Download `WingDrive-*-aarch64.dmg` for Macs with Apple silicon or `WingDrive-*-x86_64.dmg` for Macs with Intel processors, open it and drag WingDrive to Applications. The app is signed ad hoc and not notarized yet, so clear the quarantine once before the first launch:

```bash
xattr -dr com.apple.quarantine /Applications/WingDrive.app
```

The macOS app does not update itself yet: download each new `.dmg` from the [download page](/download/). Notarized builds are planned for milestone M3. Intel builds ship with the releases after 3.13.1; for an older version, build from source (below).

## iPhone (preview)

There is no App Store build yet. Each release has an unsigned `WingDrive-*-ios-unsigned.ipa` for iOS 18 or later, which [SideStore](https://sidestore.io) or AltStore sign on the phone with a free Apple ID. A free signature lasts 7 days, so refresh the app in SideStore before it expires.

To get updates, add this source in SideStore > Sources:

```text
https://github.com/bernardopg/wingdrive/releases/latest/download/sidestore-source.json
```

## Headless server

Run the daemon with its web interface on a NAS, home server or VPS:

```bash
curl -O https://raw.githubusercontent.com/bernardopg/wingdrive/main/apps/server/docker-compose.yml
WING_AUTH='me:a-long-password' docker compose up -d
```

Without Docker, use the `wing-server-*-linux-x86_64` archive (`.tar.gz`, `.tar.xz` or `.zip`): it holds `wing-server`, the `wing` CLI and the media libraries they load. See [Self-hosting](/docs/self-hosting/) for the archive, Compose, systemd and reverse proxy setups.

On Windows, `wing-*-windows-x64.zip` holds `wing.exe` and `wing-daemon.exe` for scripts and servers without the desktop app.

## Build from source

You need the Rust toolchain pinned in `rust-toolchain.toml` (installed by [rustup](https://rustup.rs/)), [Bun](https://bun.sh) 1.4.3+, [just](https://github.com/casey/just) and Python 3.9+ (for adapters).

```bash
git clone https://github.com/bernardopg/wingdrive
cd wingdrive

just setup        # native dependencies + cargo config
just dev-desktop  # desktop app; starts the daemon for you
```

Other useful recipes:

```bash
just dev-daemon   # daemon only, with ffmpeg and HEIF support
just dev-server   # headless server + web UI
just cli status   # run the wing CLI from source
just test         # run the workspace tests
```

## Verify a download

```bash
sha256sum -c SHA256SUMS --ignore-missing
```
