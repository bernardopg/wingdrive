---
title: Devices and sync
description: Pair your own devices, sync the library between them and send files with Wingdrop.
order: 6
group: Using WingDrive
---

WingDrive connects devices you own directly to each other. There is no WingDrive server in the middle: connections run over Iroh/QUIC, end-to-end encrypted.

**Upgrading from 3.20.0 or earlier?** The library access questions appear starting in 3.21.0. Update the devices together and [choose a manager](#after-an-update-from-version-320-or-older) before resuming sync.

## Pair two devices

Pairing uses a one-time code. One device **generates** it, the other **joins** with it.

- **12 words** (a BIP39 mnemonic): easy to read and type, works on the same local network.
- **QR code**: carries the same words plus the device's node ID, so it works across networks and the internet, with relay fallback.

Codes are valid for five minutes and never reused.

In the desktop app:

<ol class="steps">
<li>On the first device, open the Overview and click <strong>Pair</strong> in the top bar, then <strong>Generate Pairing Code</strong>.</li>
<li>On the second device, click <strong>Pair → Join with Code</strong> and scan the QR code or type the 12 words. On another network, also paste the Node ID shown under <em>For cross-network pairing</em>.</li>
<li>Both devices ask <strong>What may this device see?</strong>. Choose an answer on each one. Pairing alone gives no access.</li>
<li>Both devices show up under <em>Devices</em> in the sidebar. Next, click <strong>Setup Sync</strong> to share the library.</li>
</ol>

<figure class="shot">
<a href="/img/docs/pair-device.webp"><img src="/img/docs/pair-device.webp" width="1960" height="1410" loading="lazy" alt="Device Pairing dialog with a QR code, the 12-word code and the Node ID"></a>
<figcaption><strong>Generate Pairing Code</strong> shows a QR code, the 12 words and this device's Node ID.</figcaption>
</figure>

From the CLI:

```bash
# On the first device
wing network pair generate

# On the second device
wing network pair join "brave lion sunset river eagle mountain forest ocean thunder crystal diamond phoenix"

# Follow progress
wing network pair status
```

### Security

- **Authentication**: devices prove their identity with Ed25519 signatures.
- **Confidentiality**: all traffic is encrypted with session keys.
- **Integrity**: a challenge-response proves the joiner knows the code.
- **Forward secrecy**: new keys for every session.

Paired devices send their current name, type, operating system and app version every time they connect, so a renamed or reinstalled device shows up with its new description.

### If the devices find each other but do not connect

"Found the other device on the local network but could not connect to it" means the packets do not come back. Two common causes:

- A VPN on the phone that routes your home network, such as Tailscale with a subnet router for your LAN. Exclude WingDrive from the VPN, or turn off the VPN's subnet routes at home. Generating the code on the phone and entering it on the computer also works.
- A firewall on the computer that drops incoming UDP when the computer has more than one connection to the network (cable and Wi-Fi). Allow UDP from your local network.

## What the state of a device means

Each device has one state, the same in the sidebar, the Overview, the Wingdrop window, the phone app and `wing network devices`. Hold the pointer over it to read why.

| State | Examples | What to do |
|---|---|---|
| Error | The other device lost the pairing, or it cannot save files in its folder | Pair again, or choose another folder on that device |
| Offline | Computer off, phone asleep | Nothing |
| Warning | Connected only through a relay, little free space, the last files did not arrive | Transfers work, with that limit |
| Connected | Shows the route: local network, direct or Tailscale | Nothing |

A device that shuts down goes offline at once. One that loses its network does so within 40 seconds.

## Remove a pairing

```bash
wing network devices
wing network revoke <device>
```

Revoking tells the other device, which drops the pairing too. A device that is offline drops it when it connects again.

If only one of two devices remembers a pairing, WingDrive marks that device and offers **Pair Again**. Pairing once more repairs it. The device then has to ask again before it sends you files.

## What a paired device may see

Pairing proves which device is speaking. It gives no access: a paired device sees no library, file or name until you choose what it may see. It can still offer you a Wingdrop.

In the desktop app and in the browser, WingDrive asks at the end of a pairing:

- **Everything. This is my device.** All your libraries, also ones you create later. The device can add, change and delete.
- **Only what I choose.** You pick the libraries, and **Can view** or **Can edit** for each one.
- **Nothing, only Wingdrop.** The device sees none of your libraries.

If you close the question, the device gets nothing. To change the answer later, open the menu next to the device in the sidebar and choose **What may this device see?**. Settings > Library shows who may use one library, and has a switch for **Every paired device**.

Two things are easy to get wrong. A device keeps what it already copied after you take its access away. And **Only what I choose** does not take away what **Every paired device** gives.

One computer manages each library, and only that computer changes who may use it. If it breaks, everybody keeps the access they have and nobody can change it. WingDrive cannot hand a library to another computer yet.

On the command line:

```bash
wing access list                            # each paired device, and questions that wait
wing access grant "Laptop" --everything     # every library, also later ones
wing access grant "Tablet" --library Photos --role viewer
wing access revoke "Tablet"                 # nothing, only Wingdrop
```

On the phone, WingDrive asks **What may this device see?** when a pairing ends. Choose **Everything. This is my device.**, **Only what I choose** or **Nothing, only Wingdrop**. If you close the question, the device gets nothing more. You can change the answer later in the details of the device on the **Network** tab. **Settings → Library → Who may use this library** shows who manages the library and which devices use it.

A device keeps what it already copied, also after you take its access back.

A **viewer** reads. An **editor** also adds, changes and deletes. Sharing a library with a device makes it an editor.

### After an update from version 3.20 or older

If a device still runs 3.20.0 or earlier, it won't ask you to confirm a manager. It keeps allowing every paired device to access its libraries. Update it before relying on the new access rules to protect files on that device.

A library that is on several devices waits for two answers. Until then the devices do not sync and do not open files of each other. Nothing is lost, and the changes of that time travel afterwards.

1. Open WingDrive on one computer that you keep and use often. It asks **Who manages “Photos”?**, with the name of the library. Choose **Use this computer**. Then pick the devices that you know, or press **These are all mine**.
2. Open WingDrive on each of the other devices. It says that the first computer wants to manage the library and shows a number. If the first computer shows the same number, accept.

If you closed a question, you find it under **Waiting for your answer** in the sidebar. A device that is not paired with the first computer has to be paired first.

A server without a screen answers with commands. On the computer that manages the library, run `wing access manage <library> --all`. On each of the others, compare the code and run `wing access accept`.

A phone needs no command line for this. When a computer wants to manage the library, the phone shows its name and twelve digits. Accept only when the computer shows the same digits. To manage the library on the phone instead, open **Waiting for your answer** on the overview, choose **Manage it on this phone** and select the devices that are yours. Your files stay readable on the phone while the library waits. A computer that is often on is the better manager: if the only manager breaks or is lost, the access stays as it is and nobody can change it.

## Library sync

Library sync shares the **index**, tags and metadata between paired devices, so every device can browse and search what the others have. File contents stay where they are.

Click **Setup Sync** in the Overview and choose the device. You can share this library, which gives the other device **Can edit**, or join a library that the other device lets you use. If the other device has to ask first, the window says so and goes on after the answer.

On the command line:

```bash
wing library sync-setup setup --action share-local   # on the device that has the library
wing library sync-setup setup --action join-remote   # on the device that joins
```

To join a library, the device that has it must give access first.

The setup offers three actions: `share-local` (share this library), `join-remote` (join a library from the other device) and `merge`.

## Wingdrop

Wingdrop sends files to a paired device:

```bash
wing network wingdrop send "iPhone" ./photo.jpg
```

Add `--wait` to end the command with the transfer. The [exit code](https://github.com/bernardopg/wingdrive/blob/main/docs/cli/overview.mdx#wingdrop-in-scripts) says whether the files arrived. When two devices have the same name, the command lists their IDs. Use the ID instead of the name.

### Send from the desktop or the browser

Open Wingdrop from the paper plane in the sidebar and choose a device. You can also drop files on the window first and then choose the device. The menu next to each device sends files, shows its files, opens the settings, repairs the pairing or ends it. The sidebar and the Overview have the same menu.

In the browser, Wingdrop sends files that are on the server. It does not upload files from the computer you are using. The browser shows an offer only while a WingDrive page is open. The desktop app also posts a system notification.

### Receive from a paired device

Keep WingDrive open on the receiving phone. The sender waits for your answer before sending file contents. Check the name, file count and size. Accept or decline within five minutes. If you miss the prompt, bring the app to the foreground and check incoming transfers. After expiry, start a new offer.

On desktop and web, press Esc to dismiss the prompt without declining. Select **Review** in Arriving files before the offer expires.

For a headless receiver, list the offers and accept only the matching ID.

```bash
wing network wingdrop pending
wing network wingdrop accept <drop-id>
wing network wingdrop accept <drop-id> --to ~/Invoices   # this transfer only
wing network wingdrop incoming
```

### When the connection breaks

An accepted transfer continues by itself after a network change, a crash or a restart of either device. Files that arrived are not sent again, and nobody has to accept again. Until the other device is back, both show the transfer as paused. You can still stop it on either side.

WingDrive keeps a paused transfer for 24 hours, then removes its partial files. If a file changes on the sending device meanwhile, the transfer stops and asks you to send the files again. Both devices need a version after 3.17.

### See past transfers

The Wingdrop window lists the transfers that ended, in both directions, with the result of every file. On the phone, open **Wingdrop history** in Network. The list stays on that device and is not synced. It keeps the last 500 transfers of up to 90 days. Clearing it does not remove any file.

When a transfer failed halfway, the files that arrived stay on the other device. Choose **Send missing files** to send only the rest. The other person accepts once more, and the files join the ones that are there. A transfer that someone stopped removes what it wrote.

```bash
wing network wingdrop history
wing network wingdrop history <drop-id>
wing network wingdrop retry <drop-id>
```

### Trust one sender

On the **receiving** device, enable automatic acceptance only for devices you control. Anyone using that sender can then save files without a prompt. Every other sender keeps asking. Check the current policy, grant permission, or revoke it with the corresponding command.

```bash
wing network wingdrop peers
wing network wingdrop trust "iPhone"
wing network wingdrop untrust "iPhone"
```

Versions up to 3.17 also had an option to accept files from every paired device. Later versions remove it and trust nobody in its place. If you had it on, WingDrive tells you once, and each device asks until you trust it.

Revocation applies to future offers. Cancel an active transfer separately. Pairing a device again requires a new grant. One-time LAN invitations still require confirmation.

### Send one file without pairing

Open Wingdrop from the paper plane in the desktop sidebar. Connect both computers to the same private IPv4 network and select it on each computer.

1. On the receiving computer, select **Receive** and choose a new file name and location. Copy the invitation and share it privately. It expires in 90 seconds.
2. On the sending computer, select **Send**, paste the invitation and choose a file. Tell the recipient the 16-character code shown on your screen.
3. Check the file name and size on the receiving computer. Enter the sender’s code and select **Confirm and save**, or decline the offer.

For devices you already paired, use the **Paired** tab.

#### From the command line

On the receiver, choose an unused output path. Replace the example addresses with
the private IPv4 address of each computer on your LAN.

```bash
wing network nearby receive --bind 192.168.1.20 --output ./photo.jpg
```

Share the invitation directly with the sender. On the sender, run

```bash
wing network nearby send --bind 192.168.1.10 "INVITATION" ./photo.jpg
```

Check the name and size, then enter the 16-character code from the sender’s screen
on the receiver. Type `decline` to refuse. The invitation expires after 90 seconds.
Each retry requires a new invitation. Neither computer joins a library.

## Private networking

In Settings, Services, choose Tailscale and enter the other devices’ Tailscale IPv4
addresses on each device. Allow UDP 47691, restart WingDrive and pair by QR code.
This mode disables public discovery and iroh relays. If Tailscale stops, restart it
or explicitly switch to Automatic and restart WingDrive.
