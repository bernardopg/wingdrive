# Changelog

All notable changes to WingDrive are recorded here. Versions follow the product
version in the workspace manifests and the matching `v*` git tag.

## 3.21.0 — 2026-12-30

Choose which libraries each paired device can use, protect a file on a second disk and resume interrupted transfers. Before updating a shared library, read the migration notes below.

### Added

- Choose which libraries a paired device may view or edit on desktop, web and mobile. After upgrading, choose the computer or phone that manages access and confirm its code on the other devices. Scripts can read pending requests with `wing --format json access list` (#857, #878, #881, #889).
- Preview a second copy on another disk. WingDrive verifies the bytes and updates the index before it counts the new copy (#860).
- Check which disk holds each copy and review the affected locations before accepting a replacement disk. If a scan cannot start, WingDrive names the locations to rescan (#871, #888).
- Choose which video previews and proxies to generate. If a hardware encoder fails its test, WingDrive can use the software encoder (#886).

### Changed

- `wing` ends with exit code 141 and no message when the reader of its output stops, as in `wing location list | head -1` (#854).
- If several computers, servers or containers share one libraries folder, stop WingDrive on all of them, update all of them, and only then start the first one again. An older version can still take over a library in use (up to 3.18) or leave half a library behind (3.19 and 3.20) (#855).

### Fixed

- On mobile, saving view access to all libraries again keeps the device read-only. Select “Can edit” to allow changes (#889).
- Changing access to one library with `wing access grant` or `revoke` no longer reports unrelated viewer or editor roles managed on another computer as failed changes (#889).
- A subscription to one library now receives its job updates. Cancelling thumbnail generation waits for the active decoders to release their files (#889).
- When sync replaces a folder at the same address, the listing shows the folder in the current location. Repeated syncs keep a device name from gaining extra numeric suffixes (#889).
- The Media view shows only the photos and videos of the open folder. A change in another folder used to add files and folders to it (#849).
- A folder opens at the top, and Back and Forward return to where you left it, in the grid, list and Media view (#849).
- Scrollbars and native controls follow a light or dark theme, custom themes included. The Media view no longer scrolls sideways where scrollbars take room (#849).
- Checkboxes and radio buttons have the colors of the theme in the desktop app, and the voice overlay is transparent (#852).
- The Media view shows dates in the language of the interface, and the status bar no longer hides its last row (#852).
- A new file takes its place in the sort order in the Media view, in columns and in the folder preview (#852).
- Daemon instances whose names have the same letters, such as `dev` and `ved`, run at the same time, and each client reaches its own. Update `wing`, the server and the desktop app together: an older client still mixes up such names (#854).
- A second daemon for the same data folder or address ends with a clear message before it opens a library (#854).
- `wing` finds the daemon of the desktop app when another installation has port 6969 (#854).
- `wing file info` and the other file commands accept the addresses that `wing location list` prints (#854).
- With an address for this device, `wing file copy` asks before replacing files and `wing trash restore --path` finds the original file (#889).
- A location that was added with an empty name has the name of its folder (#854).
- A folder with names that differ only in case, such as `a.txt` and `A.txt`, keeps every file when it goes to Windows, macOS, a memory card or a phone. One of them used to be lost, and the job said that all went well. The second one gets a name such as `a (1).txt` (#856).
- Replace works between a file and a folder on another device, and the old item comes back when the copy fails (#856).
- A folder that is copied from another device counts all its files, in the progress and in the result. It used to count as one file (#856).
- A change made offline reaches your other devices at the next connection, also when a third device was faster or a computer had a wrong clock. A change that only a newer version understands waits for the update and no longer stops the others (#851).
- A library that another WingDrive has open opens by itself when that one ends. It used to need a restart (#855).
- Two WingDrives on one libraries folder never show half of a library that is being created or deleted. The next start removes what a crash left (#855).
- After you delete a library, nothing works on it any more. The phone app used to fail its statistics every five seconds until you started it again (#855).
- A rescan of a folder whose files were all deleted removes them from the index. An empty folder that a missing disk left behind never empties it, also in the check for changes made offline (#853).
- Files without an extension, such as `Makefile`, no longer appear twice. The update merges existing copies and keeps their tags, notes and favorites (#853).
- Changing a location from names only to content now hashes the files that were already there, and its first scan follows the rules of the library (#853).
- A file that was deleted and created again on one device no longer stops the sync of the others (#853).
- Tag, location and favorite filters work in folders outside the index, and views and searches sort by type (#853).
- Resetting a named instance affects only its own data. The CLI shows the folder before deleting it, and relative paths start in your current directory (#858).
- Moving files into a new folder keeps their tags. Editing a file makes WingDrive check its contents again before counting copies (#872, #887).
- A full sync includes deleted entries and reports what could not be sent. Devices with the same name or folder path no longer share one listing (#862, #873, #882).
- A source keeps your place while new items arrive. Removing a parent link clears it, and the count matches the list (#861, #874).
- A paused job keeps its place and cancelling stops the transfer. If the app misses the result, it asks you to check the files (#859, #885).
- A cloud copy keeps files with matching names and restores the previous item after an interrupted replacement. Moving to a newly mounted disk also works when a rename cannot cross disks (#870, #879, #884).
- A reset leaves libraries in use alone. Starting without a library disk no longer creates an empty library in its place (#863).

### Performance

- Search stays responsive while you import a source, and you can see the progress of the first import (#861).
- A quiet library stops recalculating statistics and small changes in free space send fewer updates (#863, #880).

### Security

- WingDrive refuses a message from a paired device that is larger than any valid one, before it reserves memory for it. A faulty or hostile device could make it reserve 4 GiB with four bytes (#850).
- A copy in progress stays out of the index. On Linux and macOS the temporary file is private while WingDrive streams the data (#883).
- Linux builds use updated D-Bus dependencies (#877).

### Internal

- The source screening comparison documents the available options. Automatic quarantine still needs a classifier (#875, #876).
- Updated build actions, Rust dependencies and the web and desktop packages (#864, #865, #866, #867, #868, #869).

## 3.20.0 — 2026-12-28

Copying between your devices is now safe and complete, and the iPhone app does what the other apps do. A copy to another device used to replace a file of the same name without asking. Update every device: an older version on the other side cannot answer that question or receive a folder.

### Highlights

- A copy to another device asks before it replaces a file, and whole folders arrive (#847).
- The iPhone opens, shares and saves received files, and its own folders can be locations (#847).
- Two devices pair with the twelve words alone, also where the network blocks discovery (#847).

### Added

- On the iPhone, open a file inside the app, share it with other apps and save a photo to your photo library. Received files are in the Wingdrop folder of the Files app, and the ones you already had move there (#847).
- Copy a folder between two devices, with its subfolders, empty folders and empty files. It used to fail with "Is a directory" (#847).
- When a disk comes back under another name or folder, its locations follow it and keep their index and tags. The same goes for the folders of the iPhone app after an update (#847).
- The phone tells you when a copy failed, in part or whole, and why. `wing job info` prints the reason too (#847).

### Changed

- The twelve pairing words find the other device through the lookup service that connections already use, when it is not found on the local network. Both devices need 3.20.0 for that. The QR code works with older versions (#847).
- Deleting a library on the phone also deletes its files, as the dialog says. They used to stay on the phone (#847).

### Fixed

- A copy to another device no longer replaces a file of the same name without asking. Skip, keep both and replace work there as they do on one device (#847).
- Moving a file or folder to another device removes the original once every file arrived. It used to stay without a word, and now it stays only when something was not sent, with the reason (#847).
- A copy where every item failed ends as failed, with the reason. It used to end as completed (#847).
- Wingdrop sends empty files. One of them used to stop the whole transfer (#847).
- A mistake in the pairing words is explained in plain language, with the word that is wrong. Autocorrect leaves the words alone. On the desktop the form no longer stays on "Processing..." after a failed pairing (#847).
- A folder of the iPhone can be added as a location, and a new folder shows up at once (#847).
- A folder on a disk that you just connected belongs to that disk and not to the system disk, and existing locations are corrected. On macOS, an empty folder where a disk was mounted no longer empties the index (#847).
- Connected devices see a new device name at once, and the overview of the phone shows the volumes and locations of a device that you just paired without a restart (#847).
- VoiceOver and TalkBack reach every action of the phone app and say its name. "Join" and "Save" stay above the keyboard and work with the first tap (#847).
- On the phone, a location opens from the overview, libraries keep their order, and computers and servers have their own icons (#847).

### Internal

- Move the desktop app to zbus 6.9, which keeps its connection when a D-Bus message carries an unknown field (RUSTSEC-2026-0724, #845).
- Wingbot turns auto-merge on again when GitHub drops it after a push (#846).

## 3.19.0 — 2026-12-26

WingDrive starts on older 64-bit processors. The desktop app no longer mixes itself up with a WingDrive server on the same computer, says at once why its daemon did not start, and keeps the folder tree in step with large changes on disk. If you have a library with a password, choose its sharing policy after the update: its sync pauses until then.

### Highlights

- Decide what leaves each library. One with a password shares nothing until you choose (#820).
- Back up a whole library with one command, and restore it without a network (#805).
- Unplugging a disk no longer deletes its locations, index and tags (#819).

### Added

- `wing library export` now writes a complete backup of an open library, and `wing library restore` restores it as a new library without a network. Password-protected libraries stay encrypted. A wrong password or a damaged backup changes nothing. Original files need their own backup (#805).
- Search finds items of your sources while you type (`harn` finds `harness`), ranks every source on one scale, and shows when each source last synced or that its last sync failed. Searches in a folder tell how many items match in your sources, and the phone app lists them too (#813).
- Locations can carry a storage class (hot, warm or cold), set in the location inspector or with `wing location set-class`. It records how you use the data and moves no file. Volumes also keep their detected medium while they are disconnected, and a medium the system does not report stays unknown (#814).
- Each library has a sharing policy: off, paired devices or unrestricted. A library with a password shares nothing until you choose one, in Settings > Library or with `wing library sharing`. After this update that also applies to the protected libraries you already have, and their sync pauses until then. `wing library lock` and **Lock now** close a protected library without a restart, and its previews are no longer served while it is locked (#820).
- An item of a source shows the records related to it: the issue of a comment, the comments of an issue, the notes a note links to and the ones that link to it, the tools and files of a coding session. Each one opens in place, and going back restores your search and where you were (#827).
- WingDrive says how sure it is about the type of a disk and why. Click the type of a volume in the overview, or run `wing volume list`, to see the signals, and choose the type yourself when WingDrive is wrong or cannot tell. Your choice stays when you unplug the disk or restart (#834).

### Fixed

- The command line, the server and the desktop app start on processors without SSE4.1, such as the AMD Phenom II. They used to stop at once with an illegal instruction (#796).
- The desktop app opens your own files when a WingDrive server container runs on the same computer with host networking. It used to connect to the daemon of the container and show the folders of the container. Now it recognizes its own daemon and starts it on another port when the usual one is taken (#797).
- When the daemon crashes while it starts, the app says so after about 3 seconds and names the signal, for example 4 (SIGILL). It used to wait 45 seconds and give no reason (#798).
- The sidebar shows the folder you are in when it was created right after thousands of files changed. It used to stay out of the tree until you reloaded the window.
- The photos in the Media view no longer overlap after you resize the window, you can scroll to the last row, and the same photos stay in view (#803).
- A failed or interrupted source sync no longer counts as a refresh, shows a wrong item count or leaves the source syncing forever (#813).
- The desktop app finds video proxies, OCR text, embeddings and 3D splats at the right path, a canceled video proxy no longer leaves a broken file, and previews from the web server stay out of shared caches (#815).
- Unmounting or unplugging a disk no longer deletes the locations on it, their index and tags, here and on your paired devices. The location shows as offline and catches up by itself when the disk returns (#819).
- A folder inside another location, or around one, is no longer indexed twice. Each file has one entry, so its tags, search results and counts are the same whichever folder you add first. The innermost location decides the index mode and exclusions, and removing one location keeps what the other needs (#821).
- Redundancy counts physical disks instead of volumes: two partitions of one disk are one copy, and copies on disconnected disks, on unknown disks and in files without a content hash have their own numbers and lists. On macOS, Windows and phones the disk is unknown for now (#817).
- A thumbnail, video proxy, thumbstrip, transcript or 3D splat that a crash interrupts no longer stays as a broken file, its temporary files go away at the next start, and two requests for the same one run once. You can resume these jobs after a restart, which used to mark them as failed (#822).
- The daemon accepts connections only once it can answer them. The web server and the desktop app could take a daemon that was still starting for a ready one, and their first request was refused (#818).
- Deleting a source with a wrong ID no longer removes another folder. Before, an ID with `../` or a full path deleted that folder from the disk (#827).
- A client of one library can no longer read the source of another by putting a path in the source ID (#827).
- An adapter can delete a record that others belong to. It used to stay in the source for good (#827).
- A library stays locked for as long as the app, daemon or server that opened it runs. After an hour a second one that used the same library folder could open it too, and delete previews that the first one was still making. Between two containers that could happen at once. After a crash the library still opens immediately. If several computers use one library folder, update all of them (#828, #840).
- Jobs of WASM extensions run in the sandbox instead of reporting success without doing anything. They show progress, pause, resume and cancel, and an extension reads only the folders it was given, within limits on memory, time and calls (#831).
- WingDrive no longer writes a 10 MB test file to every disk when it starts or when you plug one in. The speed test runs only when you ask, and never on a read-only volume (#834).

### Internal

- Update Bun to 1.5.0, Expo to 58.1.4, TypeScript to 7.1.2 and 30 Rust crates (#818).
- Update notify to 9.0.1, react-hook-form to 7.94.0 and plist to 5.2.2, override domutils to 4.1.2 for six advisories in code that WingDrive does not reach, and keep Dependabot from moving packages held at an older TypeScript or Babel major (#829, #833).
- Libraries can store grants for public links. A revoked or expired grant stays ended after old sync events, a device that missed the news or a restored backup, and neither the token nor the password is stored. A device that still remembers a revocation after its library was restored tells the others with the next sync (#830, #840).
- Wingbot reviews the code of pull requests, labels and merges them, and publishes releases on GitHub and Discord (#836, #837, #838, #839).

## 3.18.0 — 2026-12-24

WingDrive has its own look, and you can change it. Wingdrop now carries files between all your paired devices, asks before anything arrives and continues after the network drops.

### Highlights

- WingDrive opens in its own dark theme, and a theme editor with a live preview lets you make yours, icons included. Your themes also work on Android and iPhone (#789, #793).
- Send files between desktop, server, Android and iPhone with Wingdrop. Each device decides who may send, and an interrupted transfer continues where it stopped (#776, #779, #785).
- See one clear state for each device, with the reason and a way to repair a lost pairing (#781, #782).

### Added

- Open WingDrive in its own colors. WingDrive Dark is the default on desktop, web, Android and iOS, and WingDrive Light is its light pair. The blue themes are still there as Classic Dark and Classic Light (#789).
- Create your own themes in Settings > Appearance. The editor changes text, backgrounds, sidebar, menus, buttons, status and symbols, and previews each element while you edit. The app keeps its theme until you save (#789).
- Choose the colors of folders, files, drives and symbols, or keep the original drawings (#789).
- See when a color is hard to read on its background, with the measured contrast, and fix it with one click (#789).
- Export a theme to a file and import it on another computer or on a phone (#789).
- Choose WingDrive Light, the system default or one of your own themes on Android and iOS, in Settings > Appearance. The app changes at once, without a restart (#793).
- Carry your own theme to your other computers with the shared appearance folder. A computer with an older version shows the brand theme that yours starts from (#793).
- Review incoming transfers and manage trusted senders on mobile, desktop, web and the command line (#776).
- Open a device profile from Network to check alerts, send files and change how you receive them (#776).
- Choose which tasks notify you and which play a sound in Settings > Notifications, on desktop, web, Android and iOS. Each kind of task has its own switches, and `wing settings set` changes them too (#778).
- See how long the other device still has to accept your files, and why a transfer was not delivered, also after you close and reopen the window. `wing network wingdrop outgoing` lists the same on the command line (#780).
- Get a system notification on desktop, Android and iOS when a task ends or files arrive while WingDrive is in the background. On desktop this now covers every kind of task, not only file operations (#778).
- See when only one of two devices remembers their pairing, and repair it with Pair Again on desktop, web, Android and iOS. `wing network devices` shows it too (#781).
- See one state per device, with every reason for it: a relay as the only route, little space or an unwritable folder on the other side, a failed transfer or a lost pairing. Desktop, web, mobile and `wing network devices` show the same, with the route and the latency (#782).
- Send files with Wingdrop from the browser. The page picks files that are on the server and lists the drops in both directions, like the Wingdrop window on desktop (#783).
- Drop files on the Wingdrop window and then choose the device that gets them (#783).
- Browse the files of a device, open the Wingdrop settings and see its state from one menu in the sidebar, the Overview and the Wingdrop window (#783).
- Continue an accepted Wingdrop transfer after a network change, a crash or a restart of either device, without asking again. Files that arrived stay, and the interrupted one goes on where it stopped. A paused transfer is kept for 24 hours. Both devices need this version (#785).
- Choose where a server saves received files with `WING_WINGDROP_DIR`. The container keeps them on its volume, in `/data/Wingdrop`. `wing status` and Settings > Services show the folder and its free space, with a warning when it cannot receive files or is lost with the container (#786).
- See the Wingdrop transfers that ended, in both directions, with the result of every file, also after a restart. The history stays on the device and can be cleared. Desktop, web, mobile and `wing network wingdrop history` show it (#787).
- Send only the files that did not arrive when a transfer failed halfway. They join the ones that are already on the other device (#787).
- Drive a whole Wingdrop transfer from a script. `wing network wingdrop send --wait` ends with the transfer, with a different exit code when it was declined, expired, was stopped or failed. Devices go by name, `accept --to` picks a folder for one transfer, and `list` shows both directions. `trust` now asks for confirmation, or needs `--yes` in a script (#788).
- Drag either side panel to resize it on desktop and web. Extra sidebar actions remain available on short screens (#776).

### Changed

- WingDrive opens in WingDrive Dark after the update if you used the old Dark theme, and in WingDrive Light if you used Light. Pick Classic Dark or Classic Light in Settings > Appearance to go back (#789).
- Text, links, buttons and symbols reach the contrast limits of WCAG AA in every built-in theme (#789).
- The icons of the phone apps follow the brand colors, like the desktop (#789).
- Open the Wingdrop window on the paired devices and their offers when there is one. It used to open on sending without pairing (#783).
- Every paired device asks before it sends you files, unless you trust that device. The option that accepted files from all of them is gone, and nobody becomes trusted in its place. WingDrive tells you once after the update if you had it on (#779).
- A trusted device now has to ask when its files would leave less than about 1 GB free (#779).
- An offer that cannot be stored is refused at once, and the sender sees whether the folder is not writable or the disk is full. It used to wait for an answer that could only fail (#786).
- A Wingdrop transfer that fails halfway keeps the files that arrived whole on the receiving device. It used to remove them all. Stopping a transfer still removes what it wrote (#787).

### Fixed

- Stopping a transfer now reaches the other device even if it was briefly offline, and both devices show the same reason (#780).
- Keep your paired devices when one of their records cannot be read. The next change to any pairing used to drop such a device for good, and a storage error made this device refuse everyone it was paired with (#781).
- Tell a device that it was unpaired as soon as it connects again, if it was offline at the time (#781).
- Keep a device connected while any of its connections is alive. WingDrive followed only one of them, so it could show a device as offline while files still arrived (#782).
- Show a device as offline at once when WingDrive quits there. Its goodbye message never arrived in a form the other device could read (#782).
- Close the prompt of an offer in every window and on every client when you answer it in one of them (#783).
- Report a pairing as failed when it cannot be stored, instead of losing it at the next start (#781).
- `wing` inside the server container reaches the server started by the compose file, whose daemon has a port of its own. It used to look at the port of a desktop daemon on the same machine (#786).
- Show a pairing code without internet. WingDrive waited for a relay and never showed it, although two devices on the same network can pair without one (#785).
- Keep the network of a device going when another one vanishes while it connects. Everything else waited up to 30 seconds for it, so a device that quit was shown as connected and new connections hung (#786).
- Reach a device again right after it crashed and came back. New connections kept going to its old address, so transfers and sync could fail for minutes (#785).
- Keep each folder view at least 360 px wide when both side panels are open. In the split view the panels could squeeze it to half of that. In a window too narrow for two views and a panel, the panels step aside until there is room, and your widths come back with it (#784).
- Keep every button of the second folder view reachable on macOS. Its bar left room for window buttons that are not there, which pushed the last button out (#784).
- Recover unanswered offers when the app reconnects and keep the device list visible during refreshes (#776).
- Show when a sender is waiting for approval, allow another attempt after a storage error and keep verified files if the final message is lost (#776).
- Keep incoming files on the persistent data volume in new Docker deployments (#776).
- Stop the completion sound from playing every few minutes. Automatic indexing, thumbnail and cloud sync jobs now finish silently (#778).
- Stop rescanning unchanged locations each time a library sync overlaps with a recovery check (#778).
- Stop repeating a full library sync every minute with a device whose volumes have not changed in 25 days (#778).
- Keep the free space and last seen time of permanently mounted volumes current, on this device and on your others. The volume monitor never started, so both stayed at the values of the day the volume was added (#778).
- Mark a removed drive as offline, and add external drives by themselves in libraries with "External Volumes" on. Both depended on the same monitor (#778).
- Play the completion sound once when several WingDrive windows are open (#778).
- Show an iPhone with the icon of a phone. It had the icon of a tablet. Settings names the model (#793).

### Security

- Check the pairing before processing file transfers and restrict each Wingdrop sender to the names, sizes and file counts you approved (#776).

## 3.17.0 — 2026-12-22

Find a file across your library, compare two folders before copying, or send one file over your local network. Android can now scan pairing codes on devices without Google Play Services.

### Highlights

- Expand a folder search to the entire library, filter the results and save a query for later (#739, #743, #748).
- Preview a one-way folder mirror, inspect conflicts and use the receipt to restore previous files (#744, #745, #746).
- Transfer one file through Wingdrop without adding a permanent peer (#750, #752).

### Added

- Install and update the macOS preview through the WingDrive Homebrew tap on Intel and Apple silicon Macs (#772).
- Restore desktop windows on available displays, review transfers between Explorer windows and close them together with Ctrl+Shift+W. Manage libraries and search history in Settings. Automatically sync your theme and language through a shared folder (#756).
- Review which files a location rule will hide before saving. Check local read access and browse past scans in the inspector (#754).
- Send or receive a file from the desktop Wingdrop window without pairing. Share a temporary invitation on your local network and confirm the sender’s code before saving (#752).
- Schedule copies of new files between indexed local folders. Review differing versions and their recovery paths before replacing files (#746).
- Review changes between two indexed local folders in Explorer or the CLI, cancel a copy or restore previous files from generation history (#745).
- Search file names with AND, OR, NOT and quotes in Explorer. Save searches, opt into private history and group files in collections per library (#743).

- Explorer shows index availability before you type and offers a shortcut to keyword search (#739).
- Search the WingDrive blog by article text or topic and share filtered results. New bilingual guides explain indexing, search and file copy benchmarks (#742).
- The local mirror service previews changes and retains previous versions for recovery. Removing target-only files requires separate approval (#744).

### Changed
- Download a smaller Android APK and scan pairing codes locally without Google Play Services (#767).
- Explorer groups search filters, separates saved searches from collections and shows the direction of a folder mirror before you approve changes (#748).

### Fixed
- Keep healthy Linux volumes visible when a disconnected mount causes a partial filesystem scan (#766).

- Keep the device name you chose in mobile Settings when you reopen or update WingDrive (#763).
- Delayed sync messages can no longer overwrite a newer tag edit after devices acknowledge it and remove it from the sync log (#760).
- Use Tab to reach the sidebar folder tree, arrow keys to browse folders and Enter to open one without moving the Explorer selection while browsing (#764).
- Explorer keeps windows reachable after display changes and checks focus before closing a window. On macOS, clicking the Dock icon restores the hidden Explorer when no window is visible. Administrator retries show cancellation in the transfer dialog and ignore repeated clicks while the prompt is open (#759).
- Explorer restores the saved view and sort direction when you reopen a folder. Concurrent settings changes no longer overwrite one another. Use the keyboard to edit numeric controls, open context menus and move between tabs (#756).
- Concurrent volume speed tests use separate files and leave existing temporary folders intact (#754).
- Verified file copies now check the destination after a restart. Interrupted peer transfers report failure and preserve files that appeared during the transfer (#749).
- Renaming an indexed file updates its name on connected peers without waiting for another scan (#749).
- Explorer respects the selected sort order before paging and keeps filter-only searches inside the chosen folder (#743).

- Cancelling a search or changing libraries discards late results and filter counts. Semantic searches now find tagged files beyond the first 5,000 candidates (#739).
- Resuming a directory transfer reuses the original destination and verifies completed files before skipping them. Progress counts each published file once (#740).

### Performance

- Deep scans avoid expanding long lists of duplicate paths. Background indexing and file copies slow down on battery power, under memory or thermal pressure, or after slow searches (#739).
- Directory transfers share a limit of two writers per volume. Battery pacing now takes priority when the device is also hot. Searches with selective tags load fewer vectors (#740).

### Security

- Update parse5 and plist in Bun workspaces to address the two dependency alerts tracked by code scanning (#770).

### Internal

- Move log analysis, media metadata and the Photos extension to the shared timestamp format. Extension authors should use `time::Duration` for SDK duration arguments (#773).
- Share UTC timestamp handling across the core and CLI while keeping SQLite and sync formats compatible. Resolve archive dates in the local time zone (#775).
- Verify coverage artifacts and compare exact line counts before publishing. Exercise daemon handoff, Wingdrop, file associations, search and mirror recovery in regression tests (#735, #760, #771, #774).
- Limit redundant workflow runs, handle stacked pull requests and remove the Windows linker warning for missing debug symbols (#736, #737, #753).
- Document local iOS testing, verify the desktop helper contracts and refresh the Windows bindings (#734, #757, #758, #761, #762).
- Test peer connection tracking, desktop recovery and UTC serialization across restart boundaries (#738, #755, #768).
- Build a confined Snap candidate and test its daemon and removable storage permissions on Ubuntu (#772).

## 3.16.1 — 2026-12-14

This update refreshes the libraries and build tools used across WingDrive.

### Internal

- Updated Tauri, Expo SDK 58 packages, Rust crates, web dependencies, Node.js and CI tools.
  Container builds now pin image digests and the Windows build verifies libclang before use (#732).

## 3.16.0 — 2026-12-14

Explorer and the CLI can find related local files even when the filename lacks the search term.

### Added

- Choose how WingDrive finds peers in Services. Tailscale mode uses the private addresses you specify and stays offline if the VPN is unavailable (#750).
- Send one file between nearby computers with `wing network nearby`. Confirm the sender with a one-time code without pairing or sharing a library (#750).
- Choose Similar names and text in Explorer or use `wing search files invoice --mode semantic` to search indexed names and, with deep indexing, supported text. WingDrive reuses vectors stored in the library (SEARCH-003, #729).

## 3.15.0 — 2026-12-14

WingDrive checks for files added, edited or removed while the app was closed. You can also protect new library databases with a password.
Explorer can show matches while a search is still running and rank indexed filenames by topic.

### Added

- Recover missed changes automatically or on demand from the Services tab of a local location (INDEX-009, #718).
- Preview matches in Explorer, cancel replaced searches and run file searches in the background from the CLI (SEARCH-001, #720).
- Rank indexed filenames by topic in Explorer and the CLI with local English and Portuguese terms or optional word vectors (SEARCH-002, #722).
- Read benchmarks, tests, engineering notes and release articles on the WingDrive blog in English and Brazilian Portuguese, with RSS feeds for each language (#722).

### Fixed

- Remove stale search matches after renaming or deleting files, including changes made while WingDrive was closed (DESK-101, #721).
- Save indexing rules for each location and show its host, scan dates and indexing progress in the desktop app (DESK-102, #721).
- Keep search and filters accessible in small Explorer windows (DESK-103, #721).
- Hide the eject action for fixed Linux drives mounted under `/mnt` (DESK-104, #721).

### Security

- Protect a new library's local databases with a password and unlock them from the desktop app or CLI after a restart (SEC-002, #719).

## 3.14.1 — 2026-12-11

OneDrive uploads that lose the network now continue where they stopped instead of starting over,
and copies to and from Google Drive and OneDrive show real progress while a large file moves. This
release also closes the security alerts open against build tools and the command line.

### Highlights

- OneDrive: an interrupted upload continues from the last byte OneDrive stored (CORE-029, #714).
- Cloud copies show percentage, speed and time left while a large file moves (CORE-031, #715).

### Changed

- Copies to and from Google Drive and OneDrive show their progress by bytes: the percentage, speed
  and time left move while a large file uploads or downloads, instead of staying at 0% until it
  ends, and hold still while the network is away (CORE-031, #715).

### Fixed

- OneDrive: an upload that loses the network continues from the last byte OneDrive stored instead
  of sending the whole file again, and a large file no longer has to fit in memory to upload
  (CORE-029, #714).
- Adapter store: an adapter's access list shows a setting inside a longer path, such as
  `‹opencode_db›-wal`, instead of a broken name (ADAPT-014, #713).
- `wing events` no longer prints the account id of a connected Google or Microsoft account in its
  one-line summary (#713).

### Security

- The `tar` package used while installing build dependencies moves to 8.1.7, which fixes
  CVE-2026-140118, CVE-2026-140119 and CVE-2026-140229 (#713).
- The `css-what` package, which `svgo` uses to read CSS selectors at build time, moves to 8.1.0 in
  the app and in the website, which fixes CVE-2026-141399, CVE-2026-141400 and CVE-2026-141401 (#716).

## 3.14.0 — 2026-12-09

Copies to and from Google Drive, OneDrive and other cloud storage now wait out a dropped
connection and continue after a restart. Personal OneDrive accounts open, and folders can be
created and deleted there. Macs with Intel processors get their own disk image, and the macOS app
starts on Macs without Homebrew. Every dependency moved to its latest release.

### Highlights

- Cloud transfers wait for the network instead of failing, and interrupted copies, cloud sync and
  Google Photos jobs continue after a restart (CORE-029, #709).
- OneDrive: the top of a personal OneDrive opens, and folders are created and deleted without
  error 400 (INTG-022, #707).
- macOS: a disk image for Intel Macs, and the daemon starts on Macs without Homebrew (TAURI-012,
  #703).

### Added

- macOS: each release also ships `WingDrive-<version>-x86_64.dmg` for Macs with Intel processors,
  built and started on an Intel runner like the Apple silicon image (#703).

### Changed

- Dependencies: every dependency moved to its latest release, majors included: Tauri 2.13 (GTK
  0.19 on Linux), React Router 8, TypeScript 7, framer-motion 15, OpenDAL 0.60, redb 5, notify 9,
  resvg 0.51, libheif-rs 3, windows 0.101, Expo 58.1.1, Bun 1.4.5 and Rust 1.100.1, plus the rest
  of the Rust and JavaScript packages, the GitHub Actions and the CI tools. Development uses
  Node.js 26.14.0. Some stay where their platform needs them: the mobile app keeps the versions
  Expo SDK 58 supports (Babel 7 and its native modules), Android keeps Gradle 9.4.1 because React
  Native 0.88 builds with Kotlin 2.2, and Wasmer stays at 7.1.0 until CORE-027. The local glib
  0.18 and react-native-css patches are gone (#698, #710).
- Sync metrics: `total_time_in_state` and `transition_count` report objects (`{state,
  duration_ms}` and `{from, to, count}`) instead of arrays, so the generated Swift client can
  encode them (#710).

### Fixed

- Cloud transfers: copies to and from Google Drive, OneDrive and other cloud storage wait for the
  network instead of failing when the connection drops. A Drive upload continues from the last
  byte Google stored, a download from where it stopped. Copies, cloud sync and Google Photos jobs
  that a restart or a crash interrupted continue by themselves; jobs you paused stay paused
  (CORE-029, #709).
- Delete: a delete that removes nothing now fails and says why ("Could not delete …"), instead of
  reporting success. When only some items fail, the job lists them (CORE-030, #709).
- Explorer: a folder that is still loading, such as a cloud folder, shows "Loading…" instead of an
  empty view with "0 files" (DESK-100, #709).
- Explorer: the Media view of a folder outside every location shows the images and videos of that
  folder. It stayed on "Loading media..." and then showed nothing, because the recursive media
  listing needs an index (TAURI-018, #702).
- OneDrive: the top of a personal OneDrive opens. It failed with "data did not match any variant
  of untagged enum ItemType", because the Personal Vault is neither a file nor a folder; WingDrive
  now skips it and OneNote notebooks and lists the rest. Folders created at the top of OneDrive,
  including the folder a copy goes into, no longer fail with an error 400, and folders move to
  the OneDrive recycle bin; deleting one failed with the same error as listing (INTG-022, #707).
- macOS: the daemon and the `wing` command start on Macs without Homebrew. The 3.13.1 disk image
  linked Homebrew's liblzma, so the daemon stopped at launch with "Library not loaded" on any Mac
  that lacks it. liblzma is now built into the app, and the release check fails on any library
  outside macOS and the app (#703).
- macOS: moving files to the Trash no longer asks to let WingDrive control Finder (#703).
- macOS: Open With marks the app a double click uses, lists it first and the other apps by name,
  shows each app once, and reports a missing file instead of a generic error (CORE-014, #703).
- Jobs: the job list and the desktop notification name copies, moves, renames and deletes after
  their first file ("Copying 'photo.jpg'"). Copies from the Explorer showed "file_copy" and renames
  "File Copy" (#704).

### Internal

- Website: a code signing policy page (EN and PT) for the SignPath Foundation application, and a
  list of the connections WingDrive makes on its own (REL-001, #705).
- CI: the Explorer smoke fails on every failed RPC call, not only on HTTP errors, and no longer
  hangs on an unread answer (TAURI-018, #702, #706).

## 3.13.1 — 2026-12-05

USB drives, SD cards and external disks now show up in the sidebar as soon as they are plugged in
on Linux, and eject the way other file managers do. Adapters get update notices, lock and restore,
extra registries and a starter kit for authors. Smart copy sends only what a folder is missing, and
devices that are offline no longer hold back sync.

### Highlights

- Linux: plugged-in drives mount on their own, show under Volumes and eject with one click, which
  also powers the drive off (DESK-099, #686).
- Adapters: update notices on the desktop, with optional automatic updates, plus lock and restore
  between machines (ADAPT-018, ADAPT-004, #676, #678).
- Files: `wing file diff --copy` copies only the missing or older files (FILE-006, #681).

### Added

- Linux: USB drives, SD cards and external disks mount as soon as they are plugged in and show
  under Volumes within two seconds, with an eject button that unmounts them and powers the drive
  off. Drives that are not mounted (a second disk, a Windows partition) are listed below the
  volumes and mount with a click. Automatic mounting can be turned off in Settings > Services
  (DESK-099, #686).
- Adapters: a config field can declare `pattern`, a regular expression the whole value must match.
  Adding or editing a source refuses a value that does not, naming the field, instead of failing at
  the first sync; the GitHub adapter uses it for the user name (ADAPT-012, #685).
- Files: smart copy. `wing file diff <source> <target> --copy` copies only what the target is
  missing or has older, one copy job per destination folder. The `content` strategy matches files by
  hash and reports renamed files as moved; `hybrid` hashes only same-size files whose date changed
  (FILE-006, #681).
- Adapters: the daemon announces each new adapter version once, shown as a desktop notification,
  a count on Settings > General and a tray entry, and can install updates by itself (off by
  default, never for updates that ask for new permissions). Settings > General > Adapter updates
  and `wing settings set --adapter-update-check|--adapter-update-notify|--adapter-auto-update`
  (ADAPT-018, #678).
- Adapters: `wing adapters lock` exports the installed adapters and `wing adapters restore` installs
  the same versions on another machine, refusing an archive that changed and asking once for the
  permissions (ADAPT-004, #676).
- Adapters: extra registries by URL, each with its own signing key, with `wing adapters registry
  add|list|remove`. None is configured by default, and their adapters always show as community
  adapters (ADAPT-001, #676).
- Adapters: `wing adapter init` starts a new adapter from the Python or Rust template, and
  `wing adapter pack` turns it into a registry folder to sign and install from before submitting
  it. New guidelines for adapter authors in `docs/core/adapter-guidelines.mdx` and on wingdrive.org
  (ADAPT-008, #677).
- Adapters: an index may give archive and icon URLs relative to itself, so a registry can be a plain
  folder of files. wingdrive.org mirrors the signed index at `/adapters/index.json` (ADAPT-001,
  #676, #680).

### Fixed

- Linux: drives mounted under `/run/media/<user>` (by UDisks2, udiskie, GNOME or KDE) were hidden
  from Volumes as system mounts and could not be ejected; Eject ran `umount`, which needs root for
  them, and never powered the drive off (DESK-099, #686).
- App: the adapter update notification, badge refresh and tray entry now react to the daemon's
  announcement; the event hook they used listened for a client event that nothing sent, so they only
  worked in tests (ADAPT-018, ADAPT-010, #684).
- Sources: when a sync ends, the Sources page and the open source refresh on their own; they stayed
  on "syncing" with the old item count until reloaded (ADAPT-010, #684).
- Daemon: a client that subscribes to events while they stream gets each event exactly once and in
  order; an event in the moment of subscribing could arrive twice or not at all (COV-05, #683).
- Daemon: a request whose payload has the wrong shape answers `Invalid input: <field>: <problem>`
  instead of serde's message without the field, and a missing tag, location or device answers
  `Resource not found` instead of an internal error (COV-06, #683).
- Adapters: when an adapter update adds a search field, the first sync after it rebuilds the
  source's search index, so items are found by the new field without adding the source again; before,
  the field was stored and never searched (ADAPT-027, #682).
- Adapters: `wing sources reload-adapter` loads an adapter's edited files again; it always failed
  with a pointer to the store (ADAPT-027, #682).
- Files: `files.diff` rescans both folders on every run, so a diff right after a copy no longer
  shows the copied files as missing; folders match by existence instead of size and date, and the
  `.wing-undo-*` backups that overwrites leave behind are never indexed (FILE-006, #681).
- Indexing: rescanning a folder no longer leaves the previous copy of its tree in memory; the
  in-memory index compacts once removed entries outnumber live ones (FILE-006, #681).
- Sync: a device now gets the locations and files of library devices that are offline through any
  other device that has them; before, it got them only while both were online at the same time
  (CORE-028, #679).
- Devices: removing a device from a library works for a device that owns locations, removes its
  locations, files and volumes on every device of the library, and is available as `wing devices
  remove` (CORE-028, #679).

### Internal

- Coverage: the changed-line check passes when a pull request changes no instrumented line (#675).

## 3.13.0 — 2026-12-04

A quality release. New tests across the daemon, the command line, the server, the shared crates,
the desktop shell and the mobile app found and fixed more than fifty defects: indexing, search,
tags, file operations, sync between devices, media metadata and error reporting all behave as
documented now. JavaScript dependencies with known vulnerabilities were updated.

### Highlights

- Sync between devices no longer stops on a malformed row from a peer, and backfill no longer
  sends rows whose links could not be translated (#660, #671).
- Persistent indexing with `wing index start --persistent` works; it failed on every path
  (#671).
- Deleting a selection that mixes local files with files on another device deletes them; it
  deleted nothing (#663).

### Fixed

- Sync: a synced image, video or audio row, or any synced row, with a field of the wrong type
  stopped the task that applies changes. The change is now rejected with an error that names the
  field (#660, #671).
- Sync: backfill skipped the link of a collection entry, group item, tag or location it could not
  translate but still sent the row with its local id. It now skips the whole row (#660).
- Sync: deleting files on another device failed on every request, and a network fingerprint did
  not verify against its own identity (#670).
- Indexing: `wing index start --persistent` failed with "Location ID required for persistent
  jobs". It now indexes into the location that holds the path and refuses a path outside every
  location (#671).
- Files: deleting a selection that mixed local paths with a path on another device deleted
  nothing (#663).
- Files: changing permissions on a symbolic link failed with an empty error; it now says to use
  the link's target. Copy by content ID found files only at the root of a location (#661).
- Files: the indexed listing never reported more pages, and links sorted before folders. A cloud
  folder listed itself and sibling folders with the same prefix (#661).
- Compare Folders: a merge went on when older copies could not be moved to the trash, and reported
  full success when items failed or were skipped. It now stops, or reports the failed and skipped
  counts (#662).
- Search: the locations filter was ignored, and searching a folder could pick another location
  whose name shares a prefix (#668).
- Tags: creating a tag for files that do not exist left the tag behind, and tag suggestions listed
  each pair twice (#668).
- Devices: the online-only device list included offline devices. SMBIOS chassis type 30 is a
  tablet, not a laptop (#668, #671).
- Media: EXIF flash, bit depth, contrast, saturation, sharpness, date taken, GPS altitude and
  direction are read correctly. Location export keeps all media metadata (#664, #668).
- Media: thumbnail and proxy jobs honour their variants, resolution and regenerate settings. File
  sidecars count as ready, with their real extension (#671).
- Images: converting SVG to PNG failed (#664).
- Explorer: breadcrumbs list the parent folders in tree order (#671).
- Explorer: events after a sort change reach the listing, a moved file leaves the old listing, and
  the column width slider resizes columns (#659).
- Interface: a PDF that failed to load once shows when it loads later, a 59.6 s duration shows as
  `1:00`, 3D previews load in the desktop app, and the View settings controls have accessible
  names (#659).
- Command line: `wing index start --library` indexed into the current library, interactive selects
  could return the wrong device, `wing job monitor --simple` failed on short job ids, and creating
  a library needed one already selected (#669).
- Command line and apps: structured daemon errors showed as "unknown error" (#664).
- Daemon: shutdown could wait forever for a database connection. It now gives up after 5 seconds
  (#667).
- Daemon: the volume monitor stops when asked (#671).
- Mobile: Browse and Overview show an error with a retry when the locations, volumes or jobs query
  fails; the sections disappeared. Library queries no longer run without a selected library
  (#658).

### Security

- JavaScript dependencies updated past known advisories: cross-spawn, glob, minimatch, ws, terser,
  react-router, node-forge and tar (#673).

### Internal

- Coverage rounds 1 to 3 across core, the command line, the server, the shared crates, the desktop
  shell, the interface and the mobile app, with raised coverage floors (#657-#672).
- The coverage defects are recorded in `.tasks/testing/BUGS.md`, each with a regression test.
- Unused copy estimate helpers were removed from core (#663).

## 3.12.0 — 2026-12-02

Windows and Android leave beta. This release fixes what a full hand test of 3.11.0 found on a
clean Windows 11: the daemon starts without the Visual C++ runtime, copies and renames show up in
the listing at once, and many smaller faults in the app, the installers and `wing` are gone.

### Highlights

- Windows and Android are supported platforms.
- Windows: the daemon starts on a Windows that never had the Visual C++ runtime (#640).
- Windows: files made by copy, paste and duplicate, and files renamed outside WingDrive, appear
  in the listing with their name at once (#641).
- Windows: the installer replaces a running daemon and starts it again (#652).

### Changed

- Windows and Android leave beta. The README, the documentation and wingdrive.org list both as
  supported. The README also has an iOS badge and an install line for the preview `.ipa`.

### Fixed

- Windows: "Install as persistent service" registers the `WingDriveDaemon` task without
  administrator rights. The task fired at any user's login, which only an administrator may
  register, so the app failed with "Access is denied". It now fires at the current user's
  login, and the uninstaller, which runs without elevation, can remove it (#654).
- Windows: the file watcher pairs the two events of a rename. It took the new name for the old
  one and reported it removed 100 ms later, so files written by a copy, a paste or a duplicate
  were missing from the listing, and a rename outside WingDrive kept the old name (#641).
- Windows: the icons of the Views menu show on light themes. The pairing dialog scrolls when the
  window is short and no longer sits under the top bar (#645).
- Windows: the installer stops a running daemon before it replaces it, and starts it again
  through the `WingDriveDaemon` task. With "Keep running in the background" on, or after a start
  at login, a manual install reported success and kept the old `wing-daemon.exe` (#652, #654).
- Windows: uninstalling WingDrive while the daemon runs removes all its files. The uninstaller
  ended the `WingDriveDaemon` task without waiting for the daemon to exit, so `wing-daemon.exe`
  and the libraries it loaded stayed in the install folder. It now stops the daemon first, as
  the installer does (#654).
- Windows: a path typed in the path bar opens. `C:\Users\wing\Docs` typed while browsing
  `C:\Users` became `/C:\Users/C:\Users\wing\Docs`, which Windows rejects with "The filename,
  directory name, or volume label syntax is incorrect". Drive and network paths are absolute,
  names typed in a Windows folder join it with a backslash, and `..` stops at the drive.
- Pasting a copied file in its own folder makes a second copy ("report (1).pdf"), as other file
  managers do. The paste asked what to do with the name clash and skipped the file by default,
  so nothing seemed to happen.
- The desktop app no longer holds its daemon settings while a request waits for its reply, so a
  slow request cannot stop the requests behind it when the daemon restarts.
- The job panel names copy and move jobs after their file ("Copying 'notes.txt'"), not the
  whole path. The copy action queued its job without the action details the panel reads, so
  every copy showed as "Copying 'items'" and a move as a copy (#645, #653).
- Windows: uninstalling WingDrive removes the `WingDriveDaemon` scheduled task. The task lives in
  Task Scheduler, outside the install folder, so both the NSIS and the MSI uninstaller left it
  behind, and it tried to start a daemon that was gone at every login. An update keeps the task.
- Windows: "Retry as administrator" shows up when a copy, move, rename or delete fails with
  "Access is denied". The check only knew the Linux and macOS messages, so on Windows the action
  was never offered.
- Windows: the daemon starts on a Windows that never had the Visual C++ runtime installed. The
  installers and `wing-<version>-windows-x64.zip` now carry `vcruntime140.dll` and `msvcp140.dll`
  with their numbered siblings; before, `wing-daemon.exe` stopped with "VCRUNTIME140.dll was not
  found" and the app stayed disconnected.
- Windows: `wing start` returns when its output is captured. The background daemon kept the
  caller's pipe open, so `wing start | ...` in PowerShell or a script reading its output waited
  until the daemon stopped.
- Windows: the terminal panel opens in the folder you are browsing and follows it. It started
  in `C:\Windows` with "UNC paths are not supported", and moved the file view there with it.
- Windows: a library opens again after the daemon was killed. Windows gave the PID in the
  leftover library lock to another program, so the lock looked held and the library stayed
  unloaded for up to an hour. A lock whose process started after the lock was taken is now stale.
- Video and PDF thumbnails show up once they are generated. A thumbnail that failed to load
  before its file existed stayed hidden for that file until the app restarted.
- `wing job list` and the job panel show finished jobs at 100%. The indexer stopped at 99% and
  thumbnail generation at 0%.
- The "Daemon Did Not Start" screen shows the daemon's exit code, names a missing DLL when that
  is the cause, and opens the logs folder. `wing daemon install` no longer says "(macOS/Linux)".
- Cut and paste: after a cut in WingDrive was pasted in another file manager, the next paste in
  WingDrive tried to move files that were gone. A cut whose files no longer exist is dropped. The
  error dialog of a file operation had two "Close" buttons; it has one.
- Windows: the main window fits the work area on small screens. On a 1280×800 screen it opened
  taller than the area above the taskbar, and its bottom bar was hidden.
- Moving or renaming a file no longer logs "Could not keep the modification time of a copy".
  The source of a move is gone by then, so there is nothing to copy the time from.
- Windows: "Start at login" works again after a reinstall. The uninstaller removes the login
  entry while the setting stays on; the app now writes the entry back when it starts.
- Renaming the device in Settings updates the sidebar of the main window at once. It kept the old
  name until the app was opened again.
- The top bar moves its last buttons to the overflow menu when the left side takes more than its
  share. With a file selected and the Inspector open, the last button was cut at the edge.
- Windows: the path bar shows the name of the open folder and its breadcrumbs lead to each
  parent. It showed the whole path, such as `C:\Users\wing\WingTest`, as the folder name.
- A folder with a long name no longer pushes the top bar past the edge of a narrow window. The
  path bar stops at 280 px and ends the name with an ellipsis; hovering shows the full path.
- "Start minimized in the tray" is off and cannot be changed while "Keep running in the
  background" is off. Without the tray icon, a hidden start left no way to open the window.
- Windows: `wing daemon status` and `wing daemon uninstall` work with the `WingDriveDaemon`
  scheduled task. `wing daemon install` says to use "Start at login" in the app.

### Internal

- The Windows smoke installs the NSIS bundle a second time over a running daemon and fails when
  the daemon is left in place.
- The Windows smoke leaves a daemon running for the NSIS uninstall and fails when the daemon or
  `wing-daemon.exe` remains.
- `windows-bundle.yml` registers the `WingDriveDaemon` task after each install and fails when the
  uninstaller leaves it behind.
- `windows-bundle.yml` checks the import tables of the installed files and of the command line
  archive, and fails when a Visual C++ runtime DLL they load is not shipped beside them.

## 3.11.0 — 2026-12-01

This release brings back the server image, which 3.10.0 did not get: its arm64 build failed
after the tag. Desktop, mobile and command line are the same as 3.10.0.

### Fixed

- The server image `ghcr.io/bernardopg/wingdrive/server` is published again, for amd64 and
  arm64, with the `wing` command line inside. `latest` stayed on 3.9.0 during 3.10.0 (#638).

### Internal

- The server image links `wing-server` and `wing` one after the other. Linking both at once ran
  the arm64 build out of memory, so 3.10.0 had no image at first. The image workflow can publish
  a ref under a release tag.
- A pull request that changes the image's Dockerfile, `.dockerignore` or workflow also builds the
  arm64 image. Other pull requests skip that build.

## 3.10.0 — 2026-12-01

This release makes several devices work better together: devices report their real connection
state, a folder added on a phone reaches the other devices, and the mobile app says when
something fails. It also brings an unsigned iPhone build and many new `wing` commands.

### Highlights

- An unsigned iPhone build that SideStore or AltStore sign with a free Apple ID.
- A connected device no longer shows as "Offline", and a folder added on one device appears on
  the others without a restart.
- The mobile app opens files from search, keeps the job list current, and reports failed
  requests instead of loading forever.

### Added

- An unsigned iPhone build: the `WingDrive iOS` workflow builds a `.ipa` that SideStore or AltStore
  sign with a free Apple ID (iOS 18 or later). The embedded core now links on iOS. Each release
  publishes `WingDrive-<version>-ios-unsigned.ipa` and `sidestore-source.json`, a source that
  makes SideStore offer new releases as updates.
- `WINGDRIVE_ADAPTER_PYTHON` chooses the Python that `wing adapter validate` runs the registry
  checks with, instead of `uv` or the first Python 3.11 with `jsonschema` found.
- `wing` reaches the daemon operations it was missing. `wing network sync` shares a library with
  a paired device by name, as the desktop's sync dialog does, and `wing devices rename` renames
  this device. New `wing trash`, `wing settings`, `wing media`, `wing archive` and `wing sources`
  commands, and more subcommands under `wing library`, `wing tag`, `wing file`, `wing location`,
  `wing volume`, `wing job`, `wing sync`, `wing events` and `wing network pair` (#618).

### Changed

- `wing --version`, `wing-daemon --version` and `wing-server --version` print the version.
- The server image includes the `wing` CLI, as the server archives do:
  `docker exec <container> wing --data-dir /data status`.
- The periodic sync catch-up, which runs every minute with each connected device, logs at debug
  level.
- `wing network spacedrop`, the name from before the rename, is gone; use `wing network wingdrop`.

### Fixed

- A connected device no longer turns "Offline" in the device lists when sync delivers its row.
  The change event built from the stored row had no network state, on desktop and mobile.
- Mobile jobs name the folder, file or volume they work on, and list running jobs first and then
  the most recent. Two indexing jobs were the same card, oldest on top.
- Mobile settings: removed "Sync with paired devices". The switch stored a value that nothing
  reads; a shared library syncs whatever it showed.
- The Android build names a missing Rust target before it compiles, with the command to install
  it, instead of failing on `can't find crate for core`.
- Mobile Browse: a device that is connected no longer stays "Offline" until the app restarts. The
  list is read again every 5 seconds; a device that connected before its row arrived by sync sent
  no later change.
- Mobile search: a file in the results opens, as in the Explorer, and offers its actions on a long
  press. Pressing it did nothing before. The results stay on screen.
- The job list keeps updating when the event subscription is refused: it reads the list on a timer
  and asks for the events again. It froze at its first load before.
- Android: the background sync switch turns off again when Android refuses the service, with the
  reason. Settings also show when a service that was accepted did not start.
- Add Storage can retry after an error without editing a field; the button stayed disabled. A
  retry of a cloud connection whose location failed no longer creates the volume a second time.
- The duplicates dialog gives the daemon's reason when a delete fails, and names a cancelled or
  timed-out scan in words.
- Quick Preview downloads a file of unknown kind once instead of twice.
- Quick Preview no longer opens a local file for a file that is on another device. Text, video,
  audio and the full-size image were read from the same path on this machine, so the preview
  could show a different file. Such a file now shows its details, and an image its thumbnail.
- Quick Preview and file thumbnails pick the right thumbnail size. The size was read from the
  scale in the name, so a 512 pixel thumbnail was preferred to a 1024 pixel one.
- The preview window shows why a file could not be loaded instead of "Loading" forever.
- Add Storage: a risk warning no longer carries over to another folder, which was then added
  without its own warning. A drive that cannot be tracked now says why, and a Windows path gives
  the folder name instead of the whole path.
- The daemon screen reports a failed start, install or removal of the login service, and its
  badge follows the removal.
- Batch rename explains a name that is empty or contains a slash.
- The confirmation of a permanent delete no longer says the file is moved to trash.
- Mobile Explorer, Browse, Network, the library switcher, Search and Jobs show failed requests.
  Explorer, Browse, paired devices and the library list can retry from the error message.
- Mobile shows failures when sharing a file, unpairing a device, controlling a job, clearing the
  cache or requesting notification permission. A completed data reset restarts the app if clearing
  local preferences fails.
- Mobile guards against repeat library creation and keeps a library selected while a create request
  runs. Settings closes a rename prompt when the library changes.
- Mobile library search offers its supported scope. Recent job timestamps follow the selected language.

- The inspector's Instances tab no longer breaks when a copy of the file is on a cloud service or
  on a device the library no longer lists.
- The map of a photo's location expands again. Expanding it threw an error, and a machine without
  WebGL2 now keeps the coordinates and the link to an external map.
- The mobile pairing scanner stays active after rejecting a QR code, and Overview shows library errors instead of loading indefinitely.

- A folder added on one device now appears on the others when its drive was not tracked yet, as
  on Android. The drive was recorded without being sent, so the other devices kept the folder
  and its files waiting until they restarted.
- A device that waits on a record it never received asks for it again within a minute, instead of
  waiting for a restart.
- `wing sync metrics` reports the real sync state; it said "Uninitialized" for a library that had
  been syncing for days.
- `wing library info` says how many other devices share the library. It printed
  "Sync enabled: false" from a setting that nothing reads.
- `wing network devices` and the device list show when a device was last seen: now for a connected
  device, and the moment it dropped for a disconnected one. Both showed the time of the last
  connect.
- Networking messages follow `RUST_LOG` and carry a timestamp. They were printed straight to the
  output, debug lines included, so a server log filled with "Incoming connection rejected during
  the handshake" from relay probes.

- Web pages, contacts and calendar files (`.html`, `.vcf`, `.ics`) get their own kind. They were
  indexed as unknown: two definitions shared one type id, or shared an extension without a
  signature to tell them apart.
- A file with an unknown extension is no longer shown as source code. Without a known extension
  or signature it is plain text when it reads as text, and unknown otherwise.
- The device list on phones says "This device" for the phone itself. It said the phone was
  offline, and file actions that depend on knowing the local device could not find it.
- A job that you pause and then resume runs to the end. Before, it stayed paused or running forever
  and never finished.
- Adding a folder from a removable drive (`/run/media`) or from a home folder in `/var/home` on
  Fedora Atomic desktops no longer warns that it is a system directory.
- wingdrive.org on phones: pages no longer shift to the left with an empty band on the right.
  The decorative glows behind the page titles widened the page, and long commands on the download
  page widened their cards. The download page no longer recommends the macOS app on iPhone and
  iPad.
- wingdrive.org on phones: the language switch and the menu button sit at the right edge of the
  top bar, opposite the logo; they were next to the logo.
- Files in Recents open, copy and reveal again; their paths had lost the file extension.
- `wing search --location` only returns files from that location; it searched the whole library.
- Indexing that is paused, or stopped by quitting the app, finishes with every file when it
  resumes. A resume during the Processing phase skipped up to 1,000 files until the next rescan,
  and a resume during content identification left up to 100 files without a content identity.
- Removing a tag from a file, or deleting a tag, now reaches your other devices. Before, the tag
  came back on them.
- Untracking a drive removes it on your other devices too.
- Deleting a tag from the middle of a hierarchy no longer leaves its children under its parent, and
  related tags no longer appear as children after a device syncs.
- Add Storage no longer offers drives the library already tracks.
- `wing sync metrics` no longer shows a backfill in progress after a backfill failed or was
  skipped, and a catch-up with a peer no longer turns the active backfill count into a huge number.
  The time spent in each sync state is now counted; it always read zero.
- Removing a library while keeping its files now closes it: its jobs and sync stop and its folder
  can be opened again right away.
- Cloud folder views update when a file directly inside them changes, and no longer react to files
  in other folders whose names start the same way (`docs-old` for `docs`).
- Pressing Enter in the Wingbot chat box no longer sends an empty message or a second message
  while one is sending, and pressing Space on a task's actions button no longer opens the task.
- A device that reconnects keeps showing the jobs running on your other devices. Before, the
  other device dropped its new subscription and remote job progress stopped (#612).

- OneDrive storage can be added again; every attempt failed before (#613).
- Cloud storage that the library already has is refused instead of replacing its saved
  credentials (#613).
- After a restart, Dropbox and OneDrive storage added without a folder opens at the top of the
  drive instead of a folder named "root", and Azure and Google Cloud Storage keep their custom
  endpoint and folder (#613).
- Deleting a cloud folder that holds files asks for a recursive delete, as local folders do.
  Before, the whole folder was deleted (#613).
- Drive sizes are right on systems in Portuguese and other languages that write "1,5G"; they
  showed ten times too large (#613).
- Drives mounted at a path with spaces are listed under their full path, and NVMe and SD card
  drives show their disk type (#613).
- Location exports include tags applied to a file's content, and tags applied through the
  tagging API land on the file they name (#613).
- Copying on a drive without copy-on-write (ext4) no longer reports an instant clone (#613).

### Security

- `curve25519-dalek` moves to 5.1.0 for RUSTSEC-2026-0620, a wrong scalar multiplication in its
  AVX-512 backend. WingDrive builds never selected that backend, so released versions were not
  affected; the update keeps `cargo deny` green.
- Devices refuse messaging and job activity messages larger than a fixed limit. Any device on
  the network, paired or not, could make WingDrive reserve up to 4 GiB of memory with one
  message (#612).

### Internal

- Interface test coverage went from 47.8% to 54.4% of lines (floor 53%): Add Storage, Quick
  Preview, the daemon screen and the delete, batch rename and duplicates dialogs.
- Expanded mobile screen and operation tests and added embedded-core and Android JVM regressions.
  Mobile TypeScript line coverage rose from 44.2% to 80.4%.

- Interface test coverage went from 15.2% to 47.8% of lines (floor 46.5%). A component harness
  (`packages/interface/src/__tests__/`) mounts components, the explorer and the whole shell behind
  the real providers with a fake daemon client, described in `docs/core/testing.mdx`.
- Expanded mobile tests for startup, pairing, background sync, file operations, and storage. Fixed library recovery, event cleanup, invalid QR handling, and folder self-paste checks.

## 3.9.0 — 2026-11-29

This release lets the library search find the items of your sources (notes, GitHub issues and
repositories, coding sessions) next to files, and keeps the Android app syncing in the background
with the screen off. Adapter authors get `wing adapter test` and `wing adapter validate`. It also
fixes several `wing` commands whose `--format json` output was not valid JSON, and prepares the
Android app for Google Play.

### Added

- The installation docs on wingdrive.org show the Android app with screenshots, how to pair it with a
  QR code and how to keep it syncing in the background. The privacy policy has an Android section
  that lists each permission and what it is used for.
- The Android listing for app stores (English and Portuguese texts, icon, feature graphic and phone
  screenshots) lives in `fastlane/metadata/android`, checked against the store limits in CI. Tagged
  releases upload the app bundle to Google Play once the Play Console account exists.
- `wing adapter test [folder]` runs an adapter against the test cases in its `fixtures/` folder the
  way the daemon runs it, twice with the cursor passed on, and lists what the stored records got
  wrong. It needs no daemon. The case format is in `docs/core/adapters.mdx`, under Testing.
- `wing adapter validate [folder]` runs the checks the adapter registry runs on a pull request:
  structure, code scan, the adapter's tests and the contract harness. It takes them from a copy of
  the registry kept in the cache folder, or from `--registry`, and needs `git` and either `uv` or
  Python 3.11 with `jsonschema`.
- `wing update` also lists adapter updates, the same list as `wing adapters outdated`, when the
  daemon is running.
- Source items show their date, from the field the adapter names as the date of its items.
- The library search finds items of your sources (notes, GitHub issues and repositories, coding
  sessions) next to files. With the Library scope, matches appear above the files, grouped by
  source, with the matched words highlighted. Opening one shows the item in its source.
- Clicking an item in a source opens it beside the list with its date, its ID in the service and
  its whole text. The search box of a source searches all of its items, not only the ones loaded.
- Settings > About links the privacy policy and the terms of service, in the app's language.
- Android: Settings > Background > "Keep running in the background" keeps syncing with your paired
  devices and receiving files while the app is closed and the screen is off. WingDrive shows a
  notification while it runs, and Settings asks for unrestricted battery use when the phone limits
  it. Before, the phone stopped syncing as soon as the app left the screen.

### Fixed

- `wing job list` lists each library's jobs once; it repeated the current library's jobs once per
  library. With `--format json` it prints one document.
- `wing volume list`, `wing wings list`, `wing wings layout` and `wing sync metrics` print JSON with
  `--format json`; they printed text, and `wings` also printed debug lines.
- Searching across sources lists the best matches first; it listed the weakest first. Quotes,
  dashes and other punctuation in a search no longer make it find nothing.
- Adding or editing a source refuses a folder or file that does not exist, or a required field left
  empty, and names the field. Before, the source was created and failed at its first sync.
- Android: a device's page names each row's kind and the phone's internal storage in the app's
  language; they showed "Location", "Volume" and "Internal storage" in English.
- Android: the Overview's quick actions no longer show "Setup Sync", which did nothing, and "Add
  Storage" opens Explore, where any folder can be added as a location. Their descriptions showed in
  English in Portuguese.
- Reading a library while its settings are being saved no longer panics with "Failed to read
  library config for ID", which failed the sync, job or request that read it.
- A folder that cannot be opened keeps its error on screen. When the window got focus or a change
  arrived, the Explorer showed the missing folder as empty ("0 files") for about a second and a
  half before the error came back.

## 3.8.2 — 2026-11-26

This release finishes the sync work of 3.8.1 and makes the server easy to install. Devices now
check, once a week, that they hold exactly what each paired device has, so files deleted or
missed before 3.8.1 settle on their own. The server installs from a single Docker Compose file
and reports its health.

### Highlights

- Files deleted before 3.8.1 that still showed on other devices disappear, and files that never
  arrived are fetched.
- Install the server with one file: `WING_AUTH=user:password docker compose up -d`.
- A server in a container keeps its library after a restart.

### Added

- The server installs from one file: download `apps/server/docker-compose.yml` and run
  `WING_AUTH=user:password docker compose up -d`. It pulls the published image, uses host
  networking so phones can pair with the server, and refuses to start without credentials.
  `docker-compose.build.yml` builds the image from a checkout instead.
- `WING_DAEMON_PORT` sets the loopback port of the server's own daemon (6969 by default, 6979 in
  the compose file). With host networking on a machine that also runs the desktop app, the server
  found the desktop's daemon on 6969 and showed the desktop's libraries instead of its own.
- The server image checks its own health (`wing-server --health-check`), so `docker ps` shows
  it as healthy. `/health` no longer asks for credentials, for monitoring tools.

### Changed

- The server image builds from a clean checkout: the Dockerfile builds the web interface itself.
  Pull requests that change the image now build and start it.

### Fixed

- The repository's compose file starts. It had tabs in its indentation, a health check that ran a
  `curl` the image does not have, and a default password of `changeme`.
- Devices now compare everything they hold from each paired device once a week, and on the first
  sync after updating, and remove what that device no longer has. Files deleted before 3.8.1 that
  still showed on other devices disappear, and files that never arrived are fetched.
- A folder created after the server finished scanning its disk opens with its files instead of
  "0 files", and a folder that no longer exists shows an error instead of an empty folder.
- A server restarted in a container loads its library again. The lock the previous run left looked
  held, because the server is process 1 in every run.

## 3.8.1 — 2026-11-26

This release makes sync between your devices dependable. Deleted and changed files now reach the
other devices, a device that is switched off no longer slows the others down, and pairing a phone
with a computer that already talks to a server works in both directions. Sources can also be
edited after they are added, and their secret settings are kept encrypted.

### Highlights

- Deletions and changes reach your other devices right away, and wait for devices that are
  offline instead of holding everyone else up.
- Joining with a pairing code works on a device that is already connected to others, such as a
  phone paired with both a computer and a server.
- Edit source changes a source's name and settings, and access tokens are no longer stored in
  plain text.

### Added

- Sources can be edited: Edit source in a source's menu changes its name and settings. A saved
  token stays saved unless a new one is typed (`sources.update`, `sources.config`).

### Fixed

- Changes and deletions reach your other devices. A file deleted on one device stayed on every
  other device, and a file that grew or changed after it was indexed kept its old size there.
  Deletions now go out right away and are kept for devices that are offline. A file saved into a
  location while WingDrive runs also reaches them with its content identity: before, the other
  device held every later change to that file waiting for a record that never came.
- Files in a folder created while WingDrive runs are seen again. Once the home folder had been
  opened, a new folder inside a location got no watch about half the time, so nothing saved in it
  was indexed until the daemon restarted.
- A paired device that is offline no longer slows sync for the others. Every change waited 30
  seconds for it before the next one went out, so with a phone switched off a change took minutes
  to reach the server. Changes for an offline device now wait in the retry queue, which serves
  each device on its own and no longer re-sends messages that were delivered.
- A new device in a library gets the files the others add. Catch-up handles one peer at a time,
  and an offline device first in the list failed every pass and was picked again, put every peer
  in backoff and finally forced a full backfill. Backfill and catch-up now only use peers that are
  connected.
- Changes to shared records (a new file's content, tags) made while the device was catching up
  with a peer go out right away. They were held and then dropped as duplicates, so the other
  devices only got them a minute or more later, when they next pulled this device's log.
- Joining with a pairing code no longer hangs on a device that already talks to other devices.
  The request went to whichever connected device came first, such as the server, instead of the
  one that showed the code, and the join waited for an answer forever. It now goes to the device
  found through the code, and gives up after two minutes.
- On the phone, a code generated on one tab no longer locks "Join with code" in "Processing...",
  and a failed pairing shows why and lets you try again.
- Pairing errors say what failed on each path, and say so when the other device was found but
  could not be reached, instead of "initiator not found". A failed join no longer blocks the next
  try with "Session ... already exists".

### Performance

- Copying a file from another device is faster: chunks are read and written through 4 MiB buffers
  instead of one disk call per 64 KiB, and progress updates every MiB instead of every chunk.
- The Rust build compiles 86 fewer crates: 29 dependencies that no code used are gone, among them
  the vendored OpenSSL build of the Android core, the terminal UI stack of the command line and the
  network watchers of `wing-core`. The platform file-opening crates fetch their dependencies only on
  their own system.

### Security

- Secret source settings, such as an access token, are kept in WingDrive's encrypted secret store
  instead of in plain text in the archive registry. Sources created before move theirs at their next
  sync.

### Internal

- The list of devices to reconnect is logged at debug level: every device wrote a line per paired
  device every 30 seconds.
- Copy logs no longer write a progress line per 64 KiB chunk, and queries log at debug level, so a
  screen that polls every second no longer fills the log.
- CI skips work that repeats a passed run. A version bump alone runs no build gate, no Explorer
  smoke and no Windows installer build; TypeScript checks run only for TypeScript changes, and the
  Explorer smoke only for Rust or web interface changes. A merge to `main` no longer repeats the
  Android jobs its pull request passed.
- Coverage and the CodeQL Rust analysis run nightly instead of after every merge, and skip a night
  without new commits or Rust changes.
- `cargo clippy --workspace --all-targets -- -D warnings` passes: builds no longer warn about unused
  dependencies or the unused SQLx patch, and the test targets that failed to compile or lint
  (`sync_resilience_test`, `sync_backfill_test` and eight others) are fixed.

## 3.8.0 — 2026-11-25

This release brings the adapter store: install, update and remove data source adapters from
Sources > Add source or with `wing adapters`, after reading what each one can access. The first
published adapters sync an Obsidian vault and a GitHub account. On Linux adapters run inside
bubblewrap. It also fixes the home folder showing up empty right after the daemon starts.

### Added

- README (English and Portuguese) and the wingdrive.org home page present the adapter store:
  a first-steps item, highlights with screenshots, links to the guide, the catalog, the contract and
  the registry, and how adapters are isolated.
- The store shows adapter summaries, descriptions and the add source form's labels in Portuguese
  when the adapter has them (`[adapter.i18n.pt]`).
- The adapter store in Sources > Add source: cards with icon, name, trust and a two-line summary,
  a details view with what each adapter can read, which hosts it contacts and which secrets it
  needs, and install, update and remove. Installing asks for consent to that access, and an update
  that asks for more asks again (ADAPT-005).
- wingdrive.org/adapters and /pt/adapters let you search and filter the published adapter catalog.
  Each adapter has a detail page with its permissions, install instructions and documentation from
  the published commit. The site reads the signed index at build time (ADAPT-006).
- The docs have an Adapters page in English and Portuguese, with screenshots: installing from
  the store, what adapters can access on each system, adding a source, updates, removal and
  troubleshooting.
- Adding a source fills in what the adapter finds on this computer, such as the vaults Obsidian
  knows or the GitHub CLI's user, and folder fields get a folder picker (ADAPT-010, ADAPT-012).
- The daemon checks the adapter store 30 seconds after it starts and every six hours. Sources in
  the sidebar and the add source button show how many adapter updates wait (ADAPT-018).
- Copies installed with pacman, apt or another package manager now check for new WingDrive
  releases too: Settings > General > Updates and a desktop notification, once per version, say
  which version is out and to update through the package manager (ADAPT-018).
- `wing adapters browse`, `list`, `outdated`, `install`, `update` and `remove` manage data source
  adapters from the adapter store. Installs show the permissions an adapter asks for and need
  consent; updates that ask for more permissions need it again (ADAPT-004).

### Fixed

- The first folder opened after the daemon starts, usually the home folder, no longer shows up
  empty. Opening it also scans its parent, and clearing the parent for that scan dropped what the
  folder's own scan had just found; the folder then listed empty until the daemon restarted.
- Tab titles follow the interface language; they stayed in English when the saved language
  loaded after start. A source's "idle" status is translated.
- PDF thumbnails work again on Linux. Only the first PDF a daemon rendered got a thumbnail:
  pdfium was bound again for every file and refused the second binding. The AppImage, the AUR
  packages and the server archives also left out `libpdfium.so`, so they showed no PDF
  thumbnail at all; the release now checks it is there.
- Renaming a folder that holds an indexed folder no longer logs "UNIQUE constraint failed:
  entries.parent_id, entries.name": a change inside the renamed folder updates the entry at the
  new path instead of moving the old entry onto it.
- Adapter sources pick up where the last sync stopped: contract 1 adapters receive their last
  cursor on stdin, next to the config. Before, the daemon stored the cursor but never sent it
  back, so every sync started from scratch (ADAPT-003).
- Deleting a record that other records link to, or one not yet screened, no longer fails with
  "FOREIGN KEY constraint failed" or "database disk image is malformed". Sources created before
  the fix get the corrected search trigger when they open (ADAPT-003).
- A failed adapter sync shows the last line the adapter wrote to stderr (ADAPT-003).
- Adapters installed from the store can be added as sources. The engine looked for their schema
  and config fields in the library's own adapters folder, so "Add source" failed with "cannot
  resolve schema"; it now asks the loaded adapter (ADAPT-003).

### Security

- On Linux, adapters run inside bubblewrap: they see only the system, their own folder, the paths
  they declare and a private state folder, and have no network unless they declare hosts. A
  timeout, a 2 GiB memory cap and a CPU-time cap stop runaway adapters. The AUR and `.deb`
  packages depend on `bubblewrap`; the Flatpak relies on its own sandbox; macOS and Windows do
  not confine adapters yet, and the store says so next to each adapter's permissions (ADAPT-009).
- Adapters write only to `<source folder>/state`; `data_dir` no longer points at the folder that
  holds the source's database (ADAPT-009).
- A store adapter version that the registry revokes stops loading as soon as the daemon sees the
  new index, instead of only showing a warning (ADAPT-018).
- Adapter icons render as images, so markup inside an SVG can never run in the app.
- Adapters that declare the new contract 1 run without a shell and without the daemon's
  environment variables, so tokens the daemon holds never reach adapter code; `runtime.env` no
  longer passes host variables through to them (ADAPT-003).

### Internal

- The adapter store core verifies the registry's signed index with the two public keys built into
  WingDrive, refuses an older index, installs adapter archives only when their SHA-256 matches,
  refuses archives that leave their folder, and records installs in `adapters.lock.json`
  (ADAPT-001, ADAPT-004).
- README, installation, self-hosting, Linux deployment and wingdrive.org pages list the Flatpak,
  the macOS preview `.dmg`, the server and command line archives, OneDrive and the single
  `SHA256SUMS`, mark the Google Picker as available, and drop release file names that never existed.

## 3.7.1 — 2026-11-24

This release fixes the General page in Settings, which since 3.6.0 showed "Could not load settings"
instead of the device name, and "Unavailable" for the version and build date.

### Fixed

- Settings > General shows the device name, version and build date again. The page asked the daemon
  for its status with an empty object, which the daemon rejected since 3.6.0. The daemon now accepts
  an empty object or `null` for every request that takes no input (#533).

### Internal

- Updated `toml` to 1.2.2, `zbus` to 6.5.0 and `walkdir` to 2.5.1 (#531).

## 3.7.0 — 2026-11-24

WingDrive now ships for every platform it runs on from one release page: a Flatpak, a first macOS
build for Apple silicon, and server and command line archives join the AppImage, Debian package,
Windows installers and Android app. Wingdrop between devices works again, tags reach paired devices,
and the redundancy summary counts each file once. 3.6.0 and 3.6.1 were tagged but never published;
their changes are part of this release.

### Highlights

- Install WingDrive as a Flatpak, on a Mac with Apple silicon, or as a plain server archive without
  Docker (#532).
- Sending files with Wingdrop finishes again: accepting an offer no longer times out after 30
  seconds (#532).
- Tags applied on one device now show up on its paired devices (#532).

### Added

- Flatpak bundle `WingDrive-3.7.0-x86_64.flatpak` on the GNOME 51 runtime, with the tray icon
  (#532).
- macOS disk image `WingDrive-3.7.0-aarch64.dmg` for Apple silicon. It is signed ad hoc, not
  notarized yet: clear the quarantine once with `xattr -dr com.apple.quarantine
  /Applications/WingDrive.app` (#532).
- `wing-server` and `wing` for Linux x86_64 as `.tar.gz`, `.tar.xz` and `.zip`, with their media
  libraries, and `wing.exe` with `wing-daemon.exe` for Windows as a `.zip` (#532).
- The Arch Linux `PKGBUILD` and its `.SRCINFO` (published as `SRCINFO`) on every release page
  (#532).

### Changed

- The release page has a fixed layout: changelog, download tables with sizes, verification steps
  and the pull requests grouped by type. One `SHA256SUMS` covers every file (#532).

### Fixed

- Wingdrop: accepting an offer on the receiving device timed out after 30 seconds and nothing was
  sent. The sending device now listens for replies on connections it opened (#532).
- Tags applied to a file never reached paired devices: the tag association was sent with the
  sender's local database IDs and before the metadata it belongs to, so the peer rejected it, or
  could attach it to the wrong file (#532).
- The redundancy summary counted duplicate files on one volume once per copy and the same content on
  two volumes twice, showing values such as "Redundant 299.9%". Bytes now count each content once
  per volume and once in the library total (#532).
- The event stream to clients stopped for good after a burst of events, which left dialogs such as
  "Moving files" open; it now resynchronizes and continues (#529).
- Bundled adapters could fail to load with a TOML parse error when the interface asked for sources
  while they were being copied (#529).
- Windows: the vouching queue database opened with a path SQLite rejected (#529).

### Internal

- Dependency updates of 2026-11-23, including rars 0.13, i18next 27 and react-i18next 18 (#530,
  #521, #522, #525).
- The Explorer smoke is a required check, apt downloads are cached in CI, and the Android release
  build uses the same thin LTO as the other platforms (#529).
- `CHANGELOG.md` follows a checked format (`scripts/release/changelog.py`), documented in
  `docs/core/releases.mdx` (#532).
- More tests for the TypeScript client, the CLI, the server and the core (#516, #517, #518, #519).

## 3.6.1 — 2026-11-23

### Fixed

- The hidden Linux/Windows native menu no longer builds accelerators, avoiding GTK "no accelerator
  installed in accel group" startup warnings (CORE-022). The daemon and Explorer smokes now fail if
  own targets emit WARN/ERROR during idle browsing.
- `wing sync fetch` preview now verifies an existing destination via RPC checksums when the source
  peer is online, even without `--apply`, so synced catalogs missing `integrity_hash` can report
  `already_verified` correctly.

## 3.6.0 — 2026-11-20

Android Explorer adds local file operations. This release also fixes
desktop settings and archive workflows, cloud volume handling, and
core indexing and pairing behavior.

### Added

- Android Explorer can copy and move local files and folders, show file
  metadata, and manage favorites and tags for indexed files. On writable
  local storage, users can move files to the trash, restore them, or delete
  them permanently (#431).
- Desktop can create and extract 7z and RAR archives and single-file
  Bzip2 streams (#434).
- Android users can remove a location by long-pressing it in Browse
  (#431).

### Fixed

- Desktop settings and Quick Preview handle more file and window states
  (#434). Hidden GTK menus no longer install accelerators, and network mount
  and device-list failures surface GIO and GVFS diagnostics (#440, #464,
  #479).
- Android Explorer restores the back button touch target (#431).
- CLI confirmation prompts exit on closed input, and daemon service paths
  with spaces are quoted for systemd (#438, #453).
- The CLI can clear automatic cloud sync schedules. Removing a cloud
  volume leaves other volume types alone, and legacy cloud volumes are
  recognized again (#443, #449, #462).
- Pairing keeps the current code active. Thumbnail jobs preserve their
  checkpoint, and duplicate detection counts each candidate path once
  (#457, #465, #478).
- Removing a location waits for its jobs to stop, failed jobs retain
  their diagnostics, and concurrent indexers reuse matching MIME records
  (#447, #474).
- The filesystem watcher filters temporary suffixes on the changed
  entry, refreshes both directories after moves, and rejects unrelated
  moves when the filesystem reuses an inode (#474, #480).

### Contributors

- Added regression coverage for the filesystem watcher, file transfer,
  job resume, thumbnail generation, desktop integrations, and CLI
  service and cloud workflows. The Linux coverage backlog tracks the
  remaining gaps in [COV-00](.tasks/testing/COV-00-test-coverage.md).


## 3.5.0 — 2026-11-17

Google Drive with WingDrive's own sign-in reaches existing files through the
Google Picker, and the Google integration asks for one scope less, as part of
Google's OAuth verification (#428). Windows and Android fixes from the same
day ride along.

### Added

- **Add files from Google Drive** (Settings > Integrations) opens the Google
  Picker for accounts connected with WingDrive's own client, which only hold
  `drive.file`. Picked files and folders appear at the top of that account's
  Drive in WingDrive. Accounts on a Google Cloud client of their own still see
  all of Drive.
- The tray menu opens the daemon's logs folder (#423).
- Android builds carry the product version (#418), and the app follows the
  phone's language until you pick one (#416).

### Changed

- WingDrive no longer asks Google for `photoslibrary.edit.appcreateddata`:
  no feature used it. Accounts that granted it keep working.
- The privacy policy states what WingDrive caches on your device, for how
  long, and that it talks to Google over HTTPS.
- Tagged Windows installers are signed with Authenticode when the signing
  secrets exist (#422).

### Fixed

- Windows: the daemon's scheduled task is valid UTF-16 XML (#420), and Open
  with shows app names with the default app first (#421).
- Android: a Wi-Fi multicast lock keeps nearby devices discoverable while the
  core runs (#417), and storage and volume details are named in words (#419).

### Contributors

- CI builds Windows dependencies at opt-level 1 (#427). `cargo deny` accepts
  the chrono and humantime unmaintained notices until CORE-024 replaces
  chrono (#425, #426).

## 3.4.1 — 2026-11-17

A maintenance release: Rust 1.100, every pending dependency update in one
place, the code scanning alerts resolved, and a promo film and media kit on
the website (#410, #412, #413, #414).

### Fixed

- The Windows installer builds again with Cargo 1.100. Cargo now nests build
  script output one level deeper, and the desktop build script looked for the
  bundled daemon in the wrong profile directory ("Release sidecar is
  missing").
- SVG thumbnails build with resvg 0.50.
- Two Portuguese strings in Settings had broken indentation from Crowdin.
- The placeholder URL for a Google request that cannot be built uses
  `https` (CodeQL `rust/non-https-url`).

### Changed

- Rust 1.100.0, Bun 1.4.4 and TruffleHog 3.99.9. The six open dependabot
  updates (GitHub Actions, Cargo, Bun, resvg, typescript-eslint, Expo) and
  the npm updates dependabot does not track land together, with
  `cargo update` in every workspace. `node-forge` is pinned to 1.4.3 or
  newer for its advisories.
- 24 unused workspace dependencies are gone (Cargo 1.100's
  `unused_workspace_dependencies` lint).
- The website has a 35-second film on the home page, a 1:39 tour, a vertical
  cut for Shorts and a media kit (`/media-kit`) with the icon, wordmark,
  lockups, palette and social images. The release badges follow the latest
  release.

### Contributors

- CI builds the Rust tests of wing-core, wing-cli, wing-bench and the
  desktop shell with one feature set, so their dependencies compile once,
  and checks the generated TypeScript types on Linux only.
- The mold download in CI retries and fails cleanly on a bad response.

## 3.4.0 — 2026-11-16

The AppImage and the Windows installers update themselves with signed
updates, the daemon runs without a console window on Windows, WingDrive's
Google client moves to the `drive.file` scope so Google can verify it without
a paid assessment, Spaces become Wings, and a task board with an MCP server
organizes the project (#397, #398, #399, #406, #407).

### Added

- Signed updates for the AppImage and the Windows installers (REL-001).
  Releases sign both with the WingDrive updater key and publish a
  `latest.json` that lists only signed artifacts. Settings > General >
  Updates shows the channel, checks on demand, installs with a restart and
  can check once after startup with a notification. The AUR packages and the
  `.deb` report their package manager as the update channel and never
  download anything, so `pacman`, `yay` and `apt` stay the only writers of
  their files. Self-updating starts with this release: an AppImage or Windows
  install of 3.3.1 or older needs one manual update to 3.4.0.
- Settings > General > Background has "Start minimized in the tray", on by
  default. Turned off, WingDrive opens its window when it starts at login.
- The Integrations account row and `wing integrations list` say when an
  account's Drive shows only the files WingDrive created or opened, and how to
  see all of it.
- Task board for contributors (DEV-007): `just board` serves a kanban of
  `.tasks/` on `127.0.0.1:7357` (drag between columns, filters by sprint,
  milestone and epic, sprint and roadmap progress, checklist editing, live
  updates), and the `wingdrive-board` MCP server in `.mcp.json` lets agents
  list, move, check and log tasks. The Markdown files stay the source of
  truth; the progress tables in the sprint files and `ROADMAP.md` are now
  generated from the task front matter, and CI fails when they are stale or a
  task points at a missing parent, sprint or milestone.

### Changed

- WingDrive's own Google client asks for `drive.file` instead of the full
  `drive` scope (INTG-003). `drive` is restricted: verifying it needs a paid
  security assessment every year, which a free project does not take on.
  With the "Google account" mode, Drive now shows the files WingDrive created
  and the ones you open with it. The "Google Cloud" mode, with your own OAuth
  client, keeps access to all of My Drive. Accounts connected before this
  release keep the access they granted. Decision record:
  `docs/design/GOOGLE-DRIVE-SCOPE.md`.
- Wings replace Spaces in code, the database and the RPC API (BRAND-003). The
  `spaces`, `space_groups` and `space_items` tables become `wings`,
  `wing_groups` and `wing_items` in a migration that keeps every row, the
  `spaces.*` actions and queries become `wings.*`, and the CLI command is
  `wing wings` (`wing spaces` still works). Sync keeps the old model and field
  names, so a device on 3.3.1 and a newer one keep syncing their sidebar. The
  wing selected in the sidebar survives the upgrade.
- The daemon no longer logs normal events as warnings and errors (CORE-022):
  unreadable folders in `/tmp` during listings, temporary files deleted before
  the watcher read them, devices without entries, watcher events after
  shutdown, and QUIC handshakes rejected before any identity check. Real
  failures keep their level.
- The Explorer smoke test runs on every pull request and ten times in a row
  every night, and fails on any 5xx RPC response (TAURI-018).

### Fixed

- "Upload to Google Photos" appears in the Explorer menu for a local photo or
  video. It never showed, because the check read the extension from the file
  name, which the daemon sends without it. A selection of several files still
  lacks it (DESK-098).
- On Windows the daemon opened a console window, and closing it stopped
  WingDrive (TAURI-019). Release builds start it, `schtasks`, and the console
  programs it runs (`cmd`, `git`, `ffmpeg`, `ffprobe`, `sharp`) without a
  window.
- A peer with no device-owned data, such as a phone without locations, no
  longer forces a full sync every few seconds (CORE-023). A missing watermark
  starts the catch-up from the beginning without a warning, and the sync loop
  waits 60 s after a successful catch-up with the same peer.
- WingDrive no longer opens its window at login when "Start at login" is on
  (DESK-097). The file chooser portal often starts WingDrive first, hidden,
  and the login entry's hidden launch then reached the running WingDrive,
  which showed its window for every launch handed to it.
- Android: the phone lists its own storage (shared storage and each card
  under `/storage`), asks for All files access from Explore, explains an
  empty device view, "Create New Wing" creates a wing, and the remaining
  labels are translated (MOB-017). The Android core builds on hosts that
  export `CFLAGS="-march=native"`.

## 3.3.1 — 2026-11-14

WingDrive as the file chooser works again after a login, Chrome's file type
filters accept the files they ask for, and the Explorer, tab and selection
state of the interface are covered by tests (#395).

### Fixed

- The file chooser portal no longer leaves the session without any file
  chooser (DESK-051). At login, `xdg-desktop-portal` started WingDrive and
  waited for its bus name while WingDrive's GTK start-up waited for the
  portal; after 25 s the portal gave up and exported no
  `org.freedesktop.portal.FileChooser`, so uploads and "Save as" had no dialog
  at all. WingDrive now claims the name before GTK starts.
- The picker matches type filters against the full file name. Chrome's
  `*.[tT][xX][tT]` for `accept=".txt"` refused every file, because the
  Explorer keeps the extension apart from the name.
- Indexing a location inside WingDrive's own data folder fails with a message
  instead of finishing with no entries (CORE-021).

### Changed

- Interface line coverage rises from 44.9% to about 82% with render tests for
  the Explorer, tab manager and selection providers and their hooks (COV-08).

## 3.3.0 — 2026-11-13

Sign in to Google with one button, your own OAuth client as an alternative,
OneDrive through the browser, an integrations catalog in Settings, and the
privacy policy and terms on wingdrive.org (#393).

### Added

- Integrations connect in two ways (INTG-010). "Google account" and
  "Microsoft account" only need the sign-in button: WingDrive's own OAuth
  client, compiled into release builds from repository secrets, does the
  rest. "Google Cloud" and "Microsoft Entra" use a client you register
  yourself. Settings > Integrations is a catalog of cards with each service's
  logo, title and mode, and every mode lists its advantages, disadvantages
  and setup steps. Accounts show the mode they signed in with.
- OneDrive (INTG-022). Sign in with a personal, work or school Microsoft
  account through the browser (`wing integrations connect onedrive`); each
  OneDrive becomes a volume and sidebar location at `onedrive://<email>/`,
  usable for copies and cloud sync. Add Storage signs in instead of asking
  for tokens.
- wingdrive.org has a privacy policy with the Google API Limited Use
  disclosure and terms of service, in English and Portuguese (INTG-002).

### Changed

- `integrations.google.client` returns WingDrive's client and your own
  separately, and the connect actions take a `mode`. `wing integrations
  connect google --own-client` signs in with your saved client.

## 3.2.0 — 2026-11-13

Google Drive and Google Photos with several accounts per library, file
operations and editing on cloud volumes, two-way cloud sync, desktop shell
coverage at 91.6% with the bugs it found fixed, and the `sdPath` to `wdPath`
rename (#383 to #388).

### Added

- Google integration (CLOUD-004). Connect several Google accounts per library
  through the browser (Settings > Integrations, `wing integrations connect
  google`). Each Google Drive shows up as a volume and a sidebar location you
  browse live, with Google Docs, Sheets and Slides as `.docx`, `.xlsx` and
  `.pptx` exports. Grants are stored encrypted with the library key and
  disconnecting revokes them at Google. See `docs/core/integrations.mdx`
  (#383).
- Copy, move, rename, new folder and move to trash work on cloud volumes, in
  both directions between local folders and the cloud (FILE-003).
- Double-clicking a Drive file opens a local copy whose saves upload back;
  if the file changed in the cloud meanwhile, the edit is kept as a conflict
  copy. Google Docs open in the browser.
- Cloud sync keeps a local folder and a cloud folder in step, both ways or
  one way, on demand or every N minutes (`wing integrations cloud-sync`).
- Google Photos: upload photos and videos from the context menu, optionally
  into an album, and import photos picked on Google's page.
- Google Drive in the Explorer: Quick Look downloads the file to a cache,
  Open in Browser opens the item on drive.google.com, New File and templates
  work in Drive folders, files dropped from the desktop upload, Copy To
  downloads, the Column view and drag and drop understand Drive folders, the
  Inspector shows the full `gdrive://` path, and the Drive volume in the
  sidebar opens the Drive (#385).

### Changed

- Adding Google Drive no longer asks for pasted OAuth tokens; it signs in
  through the browser.
- Code and task tracker: `sdPath` is now `wdPath` in the core, interface and
  clients, and every open task has an owner, a milestone and a sprint from
  S05 to S14 (BRAND-003).

### Fixed

- Cloud volumes disappeared 30 seconds after startup, when the volume
  monitor's refresh did not find them among local disks.
- Cloud locations were listed as local paths, so opening one showed nothing.
- Extracting a TAR whose hard link pointed at a symbolic link already in the
  destination copied the link's external target into the extraction. Hard
  links to anything but a regular file are now rejected and opened without
  following links.
- The archive browse cache never removed old plain files at its root, so
  they stayed on disk and logged a warning on every prune.
- Deleting an item in a cloud folder did nothing: the delete job sent cloud
  paths to the strategy for other devices, which skipped them.
- Undoing a move to trash failed with "no longer in the trash" when the item
  was trashed through a folder reached by a symbolic link (#386).
- Dragging on Linux and Windows left a drag session behind, so every new
  drag failed for 30 seconds, and the frontend could not cancel or recognize
  the end of a drag on macOS (#387).
- Installing the daemon as a systemd service broke data folder paths with
  spaces, `%` or `$`; every `ExecStart` argument is now quoted (#387).
- Location exports made before the rename to WingDrive were rejected on
  import (#387).

### Tests

- Boundary cases for tag validation, rename validation and archive formats
  and extraction.
- Desktop shell line coverage from 80.5% to 91.6%: Tauri commands, daemon
  lifecycle, file chooser portal, drag, clipboard, services menu and the
  media server (COV-07, #386, #387).
- Core integration tests pass `clippy --all-targets` and the tests that set
  the process-wide device ID run one at a time in CI (#385, #387).

### Planned

- Integrations roadmap (`INTG-000`): bundled Google OAuth client, Google app
  verification, privacy policy and terms, reconnect flow and real-Google
  validation, so any user connects with a sign-in; then Dropbox, OneDrive,
  Nextcloud, WebDAV, iCloud Drive, Box, pCloud, MEGA, Proton Drive, object
  storage, SFTP and SMB. See `.tasks/ROADMAP.md`.

## 3.1.1 — 2026-11-12

WingDrive as the Linux file chooser for browsers, Flatpak and GTK4 apps, undo
for rename and new items through the core journal, a fix for files with an
uppercase extension, about 175 new tests and routine dependency updates
(#368 to #380).

### Added

- WingDrive can be the file chooser for uploads and saves in browsers, Flatpak
  and GTK4 apps on Linux, through an `org.freedesktop.impl.portal.FileChooser`
  backend (Settings > General > File chooser). The switch keeps the previous
  portal value and restores it when turned off. The `.deb` and AUR packages
  install `wingdrive.portal` and a D-Bus activation file for it (DESK-051, #375).

### Changed

- Ctrl+Z undoes rename, batch rename, new folder, new file, new file from
  template and new link through the core journal, in the desktop app and the
  web UI, and `wing file undo` and `wing file history` include them. The
  Tauri-side undo is gone. Undo never overwrites an item that took the old
  name, including a dangling link (FILE-008, #378).
- Copy To, Move To and Extract To open the folder picker in the folder of the
  selection (DESK-090, #379).

### Fixed

- Files with an uppercase extension, such as camera `.JPG` photos, in indexed
  locations could not be opened, copied, deleted or hashed. Rescan a location
  to repair files indexed by an earlier version. The `.jpg` search filter also
  matches `.JPG` files (DESK-096, #379).
- The status bar shows free space for folders opened from outside the app and
  on Windows (DESK-094, DESK-095, #379).
- "This Location" search on Windows searched the whole library (DESK-093, #379).
- The SHA-256 check in the Inspector accepts BSD-style, `openssl` and
  `certutil` checksum lines (DESK-092, #379).
- Select by Pattern reads `[!]` and `[]]` the way the shell does, and an
  invalid range such as `[z-a]` matches literally instead of failing, also in
  the folder filter (DESK-060, DESK-091, #374, #379).
- Copy and move conflict planning no longer treats a destination it cannot
  read (permission denied) as free (CORE-020, #376).
- `wing logs --job-id` filters the log history too, not only new lines
  (CLI-010, #377).
- wingdrive.org deploys again: the site data folder was never committed. The
  Discord invite on the site, the READMEs and the issue template is now
  permanent (#373).

### Tests

- About 175 new tests across the core, the CLI and the desktop interface
  (#374 to #379).

### Dependencies

- Rust: `jsonschema` 0.61.0, `sevenz-rust2` 0.25.0, `notify` 8.2.2, `zip`
  9.4.2, `uuid` 1.29.1, `toml` 1.2.1 and `smallvec` 1.16.5 (#370 to #372).
- Interface: TanStack Query 5.107.1, `framer-motion` 14.10.1, `zustand` 5.1.0,
  `maplibre-gl` 6.17.0, Tailwind CSS 4.3.5 and minor tooling updates (#369).
- CI: `taiki-e/install-action` 2.90.3 (#368).

## 3.1.0 — 2026-11-10

Undo for copy, overwrite, move and trash, copies that never destroy data when
they are cancelled or fail, paired devices that keep each other's name current
and forget each other together, and a bundled SQLite with the CVE-2026-119375
fix. The test suites grew by 79 cases and found seven more bugs (#347 to #360).

### Added

- Undo for copy, overwrite, cross-volume move and trash. File jobs journal what
  they changed, `wing file undo` and Ctrl+Z in the desktop app reverse it, and
  `wing file history` lists what can still be undone. A file that a copy
  replaces is kept for 7 days in a hidden `.wing-undo-*` folder next to it.
  Undo skips anything that changed since the operation. The journal lives in
  each library's job database and is never synced. RPC clients get the
  `files.undo` action and the `files.undo_history` query (FILE-008).
- Paired devices send their current name, type, operating system and app
  version every time they connect, so a renamed or reinstalled device shows up
  with its new description on the other side (MOB-013).
- Removing a paired device (`wing network revoke`, `network.device.revoke`)
  tells the other device, which drops the pairing too. The output reports
  `peer_notified`. A device that is offline, or still runs 3.0.x, keeps the
  pairing until it is removed there; the CLI says so.

### Changed

- Mobile: Expo 58.0.23 with the `react-native-safe-area-context` version its
  patch needs, and NativeWind 5.0.0-rc.1 with its `react-native-css`
  3.1.0-rc.1 peer. The AssetRegistry patch moves to the new version.
- Dependabot updates for the Cargo, bun and GitHub Actions groups (#349, #350,
  #352).

### Fixed

- Cancelling a copy that replaces an existing file no longer destroys that
  file. Copies are written under a temporary name and renamed into place, so a
  cancelled or failed copy also leaves no truncated file behind.
- A cancelled or paused copy stops as cancelled or paused. It used to count the
  current item as failed and carry on with the rest of the batch.
- Copies keep the modification time of files and folders. The
  `preserve_timestamps` option existed and defaulted to on, but nothing read it.
- A selected symbolic link is copied, moved and renamed as a link. A dangling
  one failed the whole operation, and a link to a folder copied the folder.
- Moving a folder that holds a pipe, socket or device file fails instead of
  skipping the item in silence and then deleting it with the source folder.
- `wing library sync-setup setup --action` takes and documents the same values:
  `share-local`, `join-remote` and `merge`. The help listed `register-only` and
  `create-shared`, which the parser refused (MOB-014).
- `wing library sync-setup` works with `--instance`. It asks the daemon for the
  local device instead of reading `device.json` from the default data folder,
  so it no longer demands `--local-device` for a named instance.
- An application whose desktop entry has `Exec=viewer %%f %%u` receives the
  selected files. The escaped `%%` was read as a file code and the files were
  dropped.
- The local media server answers 400 for a folder on Windows too. Windows
  refuses to open a folder as a file, and the error became a 403.
- Sidecar addresses round-trip: `WingPath::from_uri` accepts the `thumbstrips`
  and `gaussian_splats` URIs that `to_uri` produces, the MessagePack sidecar
  format reads back its own JSON (`message_pack`), and `cloud://` paths of a
  service without its own type (`CloudServiceType::Other`) round-trip.
- The indexing rule that rejects a folder holding certain subfolders
  (`RejectIfChildrenDirectoriesArePresent`) is applied. The ruler always saw
  the path as a file and skipped it. A folder the ruler cannot read reports the
  read error instead of a MessagePack decode error.

### Security

- Bundled SQLite moves to the version in `libsqlite3-sys` 0.39.1, which
  addresses RUSTSEC-2026-0459 and carries the fix for CVE-2026-119375, with
  `rusqlite` 0.41.1. SQLx 0.9.0 caps
  `libsqlite3-sys` below 0.38, so `patches/sqlx-sqlite-0.9.0` widens the bound
  until a SQLx release does. The patch no longer uses the `time` format APIs
  deprecated in 0.3.48. A core test fails if SQLite is older than 3.54.0.

### CI

- CI and release builds no longer print the "will be rejected by a future
  version of Rust" warning for `proc-macro-error2` 2.0.1 (pulled in by
  `wasmer-derive`): `patches/proc-macro-error2-2.0.1` carries the one-line
  E0365 fix until upstream releases it.
- The Windows installer job no longer warns that `ilammy/setup-nasm` runs on
  Node.js 20: `setup-system` downloads the same NASM 2.16.01 build itself and
  checks its SHA-256. macOS installs NASM with Homebrew.
- `setup-rust` installs the pinned toolchain before `rustup target add` and
  makes it the default, which clears the rustup deprecation warnings.
- The Rust CI jobs set `WING_SKIP_WEB_BUILD`, so `wing-server`'s build script
  no longer warns that bun is missing. An explicit skip no longer warns.
- Core integration tests: the unused `size_mb` warning on Windows is gone, and
  test tracing goes through the test writer, so passing tests no longer flood
  the CI log with daemon `WARN`/`DEBUG` lines.

## 3.0.1 — 2026-11-06

Bug fixes found by the expanded test suites and by running every fix in a
real daemon and the desktop app, and the Wingbot name in code and settings.

### Added

- The `wingdrive-nightly` AUR package receives every release, alpha, beta and
  rc included, and stable releases too. `wingdrive-bin` now takes stable
  releases only: before, a pre-release tag would have reached every
  `wingdrive-bin` user. The release workflow publishes both packages.

### Changed

- The README, the installation guide and the documentation introduction list
  the Windows installers as a beta, unsigned and not yet tested by hand on a
  real machine. The introduction no longer claims macOS support: macOS builds
  from source until its signed release.
- `TypeScript (Windows)` and `Rust Workspace (Windows)` are required checks on
  `main`, and the Windows Rust job fails the run again.
- `docs/core/cli.mdx` examples call `wing` instead of `sd`.
- `wing update` reports the newest release and prints how to install it for
  the way `wing` was installed: the AUR helper command, the `.deb` or AppImage
  link, the Windows installer, or the tag for a source build. It used to look
  for standalone binaries that releases never publish, and always failed with
  "Could not find WingDrive CLI for platform". It no longer downloads or
  replaces binaries, and `--force` is gone. The `beta` and `nightly` channels
  include pre-releases (CLI-002).

- The Wingbot settings use the `wingbot` key and `wingbot_*` fields in
  `config.app.update`. Settings saved under the old `spacebot` key are read
  and saved back under `wingbot`; saved tabs and windows still open Wingbot.
- Renaming refuses a name that is already taken before it starts, instead of
  failing inside the job. The name limit is 255 bytes on Linux and macOS and
  255 UTF-16 units on Windows, where accented names were refused too early.
- Linux CI runs every core unit test and the new file-operation, tag and
  config suites; core line coverage went from 30% to 44% and the desktop
  shell from 55% to 61% in a local run.

### Fixed

- Copying or moving a folder recreates the symbolic links inside it. It used
  to follow them: a link to the folder itself nested copies of it, links to
  other folders copied data from outside the selection, and dangling links
  vanished or failed the whole copy. Progress no longer walks the disk for a
  link to `/`.
- Deleting a dangling link, permanently or to the trash, works.
- A copy job no longer overwrites a file that appeared after the conflict
  question; that item fails with "Destination already exists". Renaming onto
  an existing folder no longer moves the item inside it.
- Copies with checksum verification read the destination back, so a bad write
  is detected. Before, the check compared the source with itself.
- "Keep both" keeps file name bytes that are not UTF-8.
- Creating a tag records this device as its creator, not the library. Tag
  search finds a tag by its alias alone. Tag and Wings colours must be
  `#RRGGBB` hex, and tag name limits count characters, not bytes.
- `WingPath::file_name` no longer leaks memory on every sidecar call, and
  joining cloud paths no longer doubles the `/`.
- Changing the theme or log level only in letter case is not a change, and an
  empty Wingbot URL (`/`) is refused.
- "Show in folder" selects the file on Linux. The D-Bus call was malformed and
  always fell back to opening the parent folder, which could also hang until
  the opened program closed. Names with `%`, `#` or `?` reach the file manager
  intact.
- Thumbnails and sidecar paths work for named instances and custom data
  folders.
- "Start at login" works when the app's path contains `%`, `"`, `$` or a
  backtick.
- Two named instances whose names differ only in punctuation or accents no
  longer share one D-Bus name and steal each other's windows.
- The local media server no longer advertises bytes for empty files or
  inverted ranges; sidecar requests with `..` are refused.
- GVFS mount names and `file://` launch URIs no longer decode incomplete
  escapes such as `%A` or `%+A`.
- Network discovery reads `Host=name` entries in `~/.ssh/config`.

## 3.0.0 — 2026-11-05

The first release with Windows installers (`.exe` and `.msi`), next to the
Linux packages. On Windows, CI tests each installer by installing it,
starting the app and uninstalling it. Nobody has run them by hand on a real
machine yet. They are unsigned, so SmartScreen warns about them (TAURI-016).

### Added

- Desktop notifications when a copy, move or other file job ends while
  WingDrive is in the background. They carry WingDrive's name, desktop entry
  and logo on every Linux notification server (GNOME Shell, Plasma,
  xfce4-notifyd, mako, dunst, swaync, Quickshell shells), use the
  notification portal under Flatpak, and use a toast under the installer's
  AppUserModelID on Windows.
- Linux packages install the WingDrive icon at 16, 48, 256 and 512 px and as
  a scalable SVG, so docks and notification servers no longer scale a 32 px
  icon.

- Windows releases: `windows-bundle.yml` builds an NSIS `.exe` and an `.msi`,
  installs each one, runs the daemon and the app from the installed files, and
  uninstalls them. The Release workflow publishes them, and any branch can
  produce them as run artifacts. Alpha, beta and rc tags ship the `.exe`
  only, because WiX accepts only numeric pre-release versions. The installers
  are not signed yet, so Windows SmartScreen warns about them.
- CI runs the TypeScript and Rust gates on Windows, as separate jobs.
- "Start at login" works on Windows through the current user's Run registry key.
- Copy, cut and paste of files work between WingDrive and Explorer on Windows,
  through the system file clipboard.
- `just dev-desktop` works on Windows through `scripts/dev-isolated.ps1`.

### Fixed

- WingDrive no longer takes `org.freedesktop.FileManager1` away from the
  system file manager: it claims the name only when it is the default handler
  for `inode/directory` (or `WINGDRIVE_FILEMANAGER1=1`). The AUR package no
  longer installs `com.wingdrive.FileManager1.service`, which dbus-broker
  reported as "not named after the D-Bus name" and which made it ignore
  Dolphin's activation file as a duplicate.
- The window's WM_CLASS and Wayland app_id are always `WingDrive`, matching
  `StartupWMClass`. Launching through `/usr/bin/wingdrive` used to produce
  `Wingdrive`, so docks showed an unknown app.

- A library no longer stays locked for up to an hour after a crash on Windows
  in languages where the `tasklist` "no tasks" message wraps onto two lines,
  such as Portuguese. The lock check now asks the kernel.
- Upgrading a secrets database from the old format no longer fails on Windows
  with os error 33.
- The operating system version is no longer empty on localized Windows.
- Search, media and tag results no longer mix `\` and `/` in Windows paths.
- `tauri dev` no longer fails with os error 32 on Windows when the daemon is
  running.
- The desktop app stops its daemon cleanly on Windows instead of killing it.
- Opening a `file:///C:/...` URI on Windows no longer fails.
- `wing` and `wing-daemon` no longer create an empty production data directory
  when `--data-dir` is given.
- An automatic backfill no longer overwrites a sync state that moved to Ready,
  catching up or paused while the backfill peer was chosen.
- The sync log (`sync.db`) and the job database use WAL with
  `synchronous=NORMAL`, like the library database. They used SQLite's
  defaults, which flushed and recreated a journal on every commit: one sync
  test made 2930 `fsync` calls, now 131. On Windows that flushing made each
  synced record take hundreds of milliseconds.
- On Windows, a named instance (`WINGDRIVE_INSTANCE`) no longer hands its launch
  to the everyday WingDrive and exits.
- "Retry as administrator" no longer appears on Windows and macOS, where it
  always failed. It stays on Linux.

### Security

- Apache Arrow moves to 60.1.0, which fixes out-of-bounds reads on malformed
  run-end encoded arrays (RUSTSEC-2026-0442).
- `task-validator` and `wing-bench` read YAML with `serde-saphyr` instead of
  the deprecated `serde_yaml`, which removes the unmaintained `unsafe-libyaml`
  (RUSTSEC-2024-0449). A test parses every shipped benchmark recipe.
- `osv-scanner.toml` records why each remaining advisory has no fix this
  repository can reach, and each entry expires on 2027-02-05 for review.

## 2.4.1 — 2026-11-03

Fixes the idle memory growth that failed the 2.4.0 release memory check, and
makes that check measure idle peaks instead of one snapshot.

### Changed

- README rewritten as a short landing page and documentation index, with dark
  screenshots of 2.4.0, platform and coverage badges, roadmap, contact and
  sponsorship links (Portuguese version too). The Discord links pointed to a
  server WingDrive does not have; help now goes to GitHub Discussions.
- A Coverage workflow measures Rust (`cargo-llvm-cov`) and frontend (`bun
  --coverage`) line coverage on every push to `main`. It publishes the README
  badge, per-component badges in `COVERAGE.md` and an HTML report on GitHub
  Pages, so no number is edited by hand.
- The release smoke test measures desktop memory as the peak over 30 s of idle
  time in fresh sessions, and the 550 MiB budget holds when most of three
  sessions stay under it. One snapshot taken at a random point of the garbage
  collection cycle failed the 2.4.0 release by chance. The release workflow runs
  the smoke test from the workflow commit, so a dispatch from `main` can
  re-verify an existing tag with the current gate.

### Fixed

- The desktop no longer re-renders the whole window and every open tab every
  3 s while connected. The daemon status poll replaced its state with an equal
  new object, so an idle app made garbage that WebKit collected only every
  minute or so, between about 320 and 470 MiB with 15 tabs. The renderer now
  stays flat while idle, at about 270 to 330 MiB on the same check (DESK-043).

## 2.4.0 — 2026-11-02

WingDrive is now an independent project: the inherited fork tracking is gone and
third-party credits live in `CREDITS.md` (#310). The M2 file manager features
from 2.3.0 were checked on the packaged Linux build, and that check found and
fixed two Explorer bugs.

### Added

- The docked terminal has a header with a hide button. Hiding it keeps the
  shell session, and it no longer reopens by itself on startup (#302).
- Sidebar groups, the entries inside them and the folder tree can be
  reordered by pointer or keyboard, with screen reader announcements. The
  order of dynamic entries and the folder tree position stay on this device
  (#302).

### Fixed

- After typing a path with Ctrl+L and Enter, keyboard focus no longer stays in
  the path bar, so Explorer shortcuts work right away (DESK-039).
- Context menus taller than the window scroll instead of losing their first
  items (DESK-040).
- Closing a terminal kills a shell that ignores the hangup, so no shell is left
  running after its tab or window closes (#311).

- Grouped views sort their sections in the active direction, so
  folders-first sorting no longer scrambles name sections (#302).
- Shift+arrow keys extend the selection in grouped grid views instead of
  replacing it (#302).
- Undo of "New File from Template" removes the copy only while it still
  matches the template's content and the entry it created; an edited or
  replaced file is kept (#302).

### Changed

- WingDrive identity is final: repository, packages and docs no longer present
  the project as a fork, and `CREDITS.md` and `NOTICE` ship in the desktop and
  AUR packages (#310).
- The M2 features from 2.3.0 (Copy To and Move To, invert and pattern
  selection, checksums, search filters, folder tree, groups, templates, service
  menus, Git emblems, docked terminal, new windows) passed the runtime check on
  the packaged Linux build.

- Dependency updates: Rust crates within ranges (zbus 6.2, uuid 1.29),
  resvg 0.49, sysinfo 0.40, Bun packages, GitHub Actions, and Expo SDK 58
  patch releases on mobile (react-native 0.88.1).
- Documentation: every page is reachable from the docs navigation, dated
  audits moved to `docs/design/history/`, and the legacy `mint.json` and the
  root `TODO` queue were removed (`.tasks/` is the backlog).

## 2.3.0 — 2026-10-29

Quick Preview that reads every common file type, a security fix for it, the
six M2 file manager features planned in S04 (#295 to #298), and a terminal
docked under the Explorer (#299 and this release). Each DESK task stays In
Progress until it is checked on the Linux desktop build.

### Added

- F4, or "Show Terminal Panel" in the empty-space menu, opens your shell in a
  panel under the Explorer. Navigating sends the shell along with `cd`, and
  `cd` in the shell moves the Explorer. A busy shell gets the `cd` once its
  program ends. The shell survives tab switches and hiding the panel
  (DESK-034).

- Quick Preview shows PDFs (pdf.js, page by page, with zoom), text, code and
  config files, including extensionless text files up to 2 MB (#295).
- Git emblems in grid and list views: `U` untracked, `A` added, `M` modified,
  `C` conflicted; a folder shows the strongest state inside it (DESK-035).
- "Show in Groups" splits grid and list views into sections by the sort key:
  first letter, date buckets, size buckets, kind or first tag (DESK-030).
- "New from Template" lists the files in the templates folder
  (`XDG_TEMPLATES_DIR`, else `~/Templates`) and copies the chosen one, keeping
  its permissions (DESK-031).
- Dolphin service menus appear in the file context menu; a menu in your own
  data folder must be executable to count (DESK-032).
- A "Folders" tree in the sidebar that follows the open folder, and folders
  that expand in place in list view, with a chevron or Right and Left
  (DESK-029).
- "Retry as administrator" after a permission error on delete, rename, new
  folder, copy or move, through polkit (DESK-033).

### Fixed

- Right after launch, the first folder could list "0 files": every collapsed
  row of the sidebar folder tree held a daemon connection and used up its limit
  of 100. Disabled queries no longer subscribe (DESK-037).
- Rows inside folders expanded in list view now show their Git emblem, refresh
  when files change, and are left out of the status bar and filter counts.
- Text and code previews were blank: the CSP blocked the asset protocol for
  `fetch`. Videos now fit the preview area. The Inspector's scrollbar no longer
  covers right-aligned values (#295).

### Security

- `pdfjs-dist` 6.4: versions 5.6.83 to 6.2.107 could run JavaScript from a
  malicious PDF (Dependabot alert 47). Standard fonts and image decoders are
  bundled, so PDFs that rely on non-embedded fonts keep their glyphs (#297).
- Dependency audit: `fast-uri`, `node-forge`, `seroval` and
  `postcss-selector-parser` updated past their advisories. `cargo audit`
  exceptions with no reachable fix (rsa, and ruzstd and memmap2 through the
  pinned wasmer 7.1) are recorded with the reason in `.cargo/audit.toml`.

## 2.2.0 — 2026-10-28

File manager features that Dolphin, Nautilus, Finder and Windows Explorer have
and WingDrive lacked, plus Explorer performance and folder size fixes (#286 to
#290).

### Added

- Drag files out of the Explorer into other apps on Linux: browsers, chat
  apps, editors and other file managers receive them. Dragging a selected item
  takes the whole selection. Names with spaces, `#`, `%` or accents arrive
  intact.
- Filter the open folder by name with Ctrl+Shift+F, in list, grid, media and
  column views. Text with `*`, `?` or `[` is read as a glob. Select All and
  file commands act on the filtered items only.
- Status bar under the Explorer: folder and file counts, "M of N" while a
  filter is active, the selection's count and size, and free space on the
  folder's drive.
- Ctrl+L edits the location, with the path selected. `~` and `~/…` expand to
  the home folder, and names without a leading `/` are read from the folder
  shown, with `.` and `..`.
- Middle-click or Ctrl+click on a volume, device, location or network mount in
  the sidebar, and middle-click on a folder, opens it in a new background tab.
- Drop files on a tab to copy or move them into the folder that tab shows.
  Holding them over a tab highlights it and switches to it after 400 ms (was
  one second, with no feedback).

### Fixed

- Folder sizes follow changes: creating, resizing, moving or deleting a file
  updates the size, file count and item count of every folder above it, which
  used to wait for the next full rescan.
- The list view no longer re-renders the Explorer in an endless loop, which
  made folder navigation take seconds and kept a CPU core busy even with the
  window hidden (DESK-024).
- Folder changes no longer re-render every item of the listing.
- The list view's Size column shows a folder's content size, as the grid does.
- Dragging a file toward the window edge no longer scrolls wide list views
  sideways.
- A drag cancelled with Escape no longer leaves its preview on screen.
- Folders with `%` in their name open, and their tabs show their name.

### Changed

- Dependency updates: Rust crates within their ranges (rustls 0.23.46,
  parking_lot 0.13, jsonschema 0.60 and 96 others), Bun packages,
  typescript-eslint 8.72, GitHub Actions, and Expo SDK 58 patch releases on
  mobile. Unused graph packages (sigma, graphology) were removed.

## 2.1.1 — 2026-10-23

Explorer listing fixes for the desktop file manager (#272, #275 and later).

### Fixed

- Folders outside a location list every entry. `/home` listed empty after
  `/` was opened again, `Downloads` showed only the folder on a deeper path
  that had been opened, and large folders such as `/usr/bin` and `/usr/lib`
  came back empty on the first visit.
- An empty folder is no longer scanned again on every refresh.
- The list view fills the window: the name column takes the width the other
  columns leave, columns resize without a maximum, a double-click on a
  resize handle restores the default width, and widths persist per tab.
- The created date shows when the file was created. Folders outside a
  location showed the time they were browsed, and indexed entries the time
  they were indexed. Entries indexed before this release keep the old value
  until the file changes or its location is removed and added again.
- A burst of file changes refreshes an open folder once instead of once per
  change. Every event aborted the listing in flight and requested it again,
  so copying many files into a large folder kept it from finishing.
- Folders outside a location no longer show their own inode size (such as
  "72 B") in the size column; it stays empty until folder sizes are
  calculated.
- Ephemeral jobs (browsing folders outside a location) no longer log a
  database error when they start, and job start-up messages are debug-level.

### Changed

- Dependency updates for TanStack Query, i18next and react-i18next.

## 2.1.0 — 2026-10-20

Privacy and security fixes, location cleanup, bounded logs, Expo SDK 58 on mobile and dependency updates (#259 to #273). 2.0.2 was prepared but never tagged; its changes ship here.

### Security

- The data directory is private (0700) and the device key file is readable
  only by its owner. Both were readable by every local user, which let them
  read the device key and decrypt the stored cloud credentials.
- On Linux the daemon rejects RPC connections from other local users. The
  loopback socket had no authentication, so any account on the machine could
  browse, copy or delete the user's files.
- A malformed RPC request is no longer written to the log at error level; it
  can carry credentials.
- The desktop app's local media server no longer serves files outside the
  library's sidecars: a `..` in a thumbnail URL passed its path check. Sidecar
  URLs now also need the session token, like the file endpoint.

### Fixed

- Removing a large location deletes all its entries. The subtree was deleted
  in one statement above SQLite's parameter limit, the error was ignored, and
  the entries stayed in the library.
- The watcher no longer stores files whose folder is not indexed, and a file
  deleted right after it was created no longer logs an error.
- Logs stay bounded: daemon logs keep seven days, job logs older than seven
  days are deleted, and per-file messages are debug-level.
- `wing start` and `wing restart` start the daemon through its systemd unit
  when one is installed, so systemd keeps restarting it.
- A tab whose navigation stops reaching the screen recovers by itself instead
  of needing another tab to be opened.
- The Android release logs at info level.

### Changed

- The mobile core uses jni 0.22; native callbacks no longer leak a Java
  string per event or log line.
- TypeScript 7 for ts-client and the build scripts; rusqlite 0.39 and
  jsonschema 0.59 in the developer tools.
- Mobile: Expo SDK 58 with React Native 0.88 and React 19.3, built
  against Android SDK 37.
- Desktop: zbus 6 for the single-instance hand-off and
  org.freedesktop.FileManager1; zip 9 for archives.
- tsup 9 and happy-dom 21 in the build and test tooling.

## 2.0.1 — 2026-10-19

Desktop start-up at login, location removal, and the Android APK (#255, #256).

### Fixed

- The desktop app connects at login again. The daemon opened its socket only
  after watching every location, which took minutes on large source trees;
  watches now register in the background and skip build and dependency
  directories. The app waits for a daemon that is still starting instead of
  giving up.
- Files inside folders of a tree moved into a location are watched.
- The `wing` CLI ships with the desktop app, so the commands the
  disconnected-daemon screen suggests work.
- Removing a location while it indexes no longer fails with "database is
  locked", and the location's indexing and thumbnail jobs stop with it.
- Changes inside folders the indexing rules exclude (`target`,
  `node_modules`, …) no longer get indexed when a file inside them changes.

## 2.0.0 — 2026-10-18

First stable release of WingDrive (#238 to #251).

### Wingdrop

- Send files and folders to a paired device. The receiver sees who sends
  what, accepts or declines, and accepted files land in its Wingdrop folder
  (Downloads by default) under free names, so nothing is overwritten. Either
  side can cancel mid-transfer. File menu "Send with Wingdrop", the Wingdrop
  window, an offer prompt, Settings > Services, and
  `wing network wingdrop send|pending|accept|decline|cancel` (#251).
- Paired devices sharing a hostname are addressed as `<name>-<id>` and no
  longer show this device's data (#251).

### Archives

- Zip, tar and 7z archives open as folders: browse, preview and open their
  files, or extract a single file or folder (#241, #243).
- Extracted folders appear in the index; zip archives keep each file's own
  date (#240, #243).

### Explorer

- Location totals and scan state update live; New Folder starts a rename;
  paste asks only when a name already exists; Recents has the top bar; tabs
  show tag, kind and page names (#243).
- Overview counts paired devices and shows files seen by volume browsing;
  File Kinds updates while indexing and counts filtered results correctly
  (#240, #242).

### Reliability

- Indexer batches take the SQLite write lock up front; batches were lost to
  `database is locked` (#240).
- Settings changed while the daemon runs survive its shutdown; jobs that
  cannot resume no longer stay paused after a restart (#251).
- Daemon errors show their message instead of raw JSON; status colors
  (errors, online dots) render again (#243, #251).

### Appearance

- All twenty themes save, including the T3 and community themes (#240).
- Missing Portuguese translations filled in (#243).

### Mobile

- Android app launches, pairs with the desktop and syncs libraries, with a
  working Network and Settings tab (#238, #239).

## 2.0.0-alpha.18 — 2026-10-16

### Explorer

- A move that copies (across volumes, or with the streaming strategy on one
  volume) now removes its source. Before, a streaming move on one volume left
  the file in both places and reported success (#234).
- Open With, Always Open With, Share and Reveal appear only for files on
  this device, so a paired device's path never reaches the local opener
  (#231).
- Dragging into a folder with Ctrl copies and with Shift moves; without a
  modifier the same-volume rule still decides (#231).

### Search

- Refinement pills filter by kind, extension, size, date and hidden files,
  with counts over the whole result instead of the loaded page. Hidden
  (dot-prefixed) files stay out unless the pill is on (#232).

### Devices and storage

- ZFS capacity is detected when the daemon runs without `/usr/sbin` on its
  `PATH`, as a systemd user service on Debian and Ubuntu does (#230).
- The overview's device panel lists paired devices (#231).

### Sync

- A device that deleted its copy of a library answers the other members'
  sync requests with an error instead of leaving them to time out, and logs
  one warning per connection instead of an error per request (#235).

### Performance

- Thumbnail generation runs at most four decodes at once, fewer when free
  memory is low, instead of a whole batch of 50 (#229).
- Icons and images ship as WebP, and `wing-server` no longer embeds about
  18 MB of web source maps (#236).

### Documentation

- The README lists what works today and on which platform, and drops
  at-rest encryption and safety screening, which are not implemented (#236).

## 2.0.0-alpha.17 — 2026-10-16

### Explorer

- Copy To… and Move To… in the context menu pick a destination folder in the
  system folder picker, then run the usual copy or move with conflict handling
  and undo (#226).
- Ctrl+Shift+I inverts the selection and Ctrl+S selects items by name pattern
  (`*.jpg; *.png`). Both are also in the empty-space context menu, next to a new
  Select All entry (#227).

### Inspector

- A Checksum section calculates a file's SHA-256 on request, copies it, and
  checks it against a pasted hash or `sha256sum` line (#227).

### Translations

- Crowdin sync no longer replaces Portuguese strings with English (#224).

### Build and release

- A release tag on a commit without a CI run now starts that run instead of
  failing the release (#223).
- Merging an up-to-date pull request no longer reruns CI on main, and CodeQL
  analyzes Rust only when Rust code changes (#225, #226).

## 2.0.0-alpha.16 — 2026-10-15

### Explorer

- Folders show their real content size instead of the filesystem metadata
  length. An optional "Calculate Folder Sizes" view setting measures folders
  that are not indexed yet (#205).
- Hard-linked files count once in folder sizes and file counts (#205).
- A folder opens in a new window from its context menu or with Ctrl+N (Cmd+N
  on macOS) (#217).
- Renaming or moving a folder in a folder that is not indexed now updates the
  view, keeps the folder's contents, and reindexing it no longer fails with
  "Ephemeral index not initialized" (#208).

### Desktop

- The tray menu follows the interface language, also on a hidden autostart
  launch (#206).
- About page and Wingbot links open in the system browser (#206).
- The remaining hard-coded interface strings are translated (#212).

### Devices and storage

- An unplugged drive is marked offline instead of staying online (#210).

### Reliability

- Shutting down inside the library watcher's debounce no longer reopens the
  library and leaves its lock file behind (#206).
- Folders and files indexed together with their parent are no longer missing
  from descendant queries; existing libraries are repaired by a migration
  (#207).

### Mobile

- The mobile app is available in English and Brazilian Portuguese (#213).
- Deleting a library works, a new library is selected after creation, pinned
  locations appear in Browse, and Tailscale connections are labelled (#214).

## 2.0.0-alpha.15 — 2026-10-15

### Interface (#201)

- The interface is available in Brazilian Portuguese. Pick the language in
  Settings → Appearance; every window follows it and dates use its format.
  Translations are managed in Crowdin.
- 12 new themes: the T3 Code palettes (T3 Code, T3 Chat, Grove, Ocean, Ember,
  Iris) and Catppuccin, Gruvbox, Solarized, Rosé Pine, Dracula and Tokyo Night.
  Most follow the system light/dark setting.
- The Light theme is light again: it stayed dark, and menu hover and faint text
  were unreadable.
- File, folder, device and volume icons use their light versions under light
  themes.
- Settings are redesigned: grouped sections, switches that save immediately, a
  layout that adapts to narrow windows, a theme picker with live previews,
  device pairing options, copy and open for the data directory, and device slug
  validation. The About page follows the theme.

### Desktop (#201)

- On Linux, right-click menus follow the app theme and language and open at the
  cursor. Hyprland and other Wayland compositors centered the native popups.
- The macOS-style menu bar (WingDrive, File, Edit, View) is gone on Linux, as
  on Windows. Keyboard shortcuts are unchanged.

### Reliability (#202)

- Creating a library no longer fails with `no such column: device_id`:
  migrations run in one transaction.
- `library.json` is written atomically, so concurrent writes no longer corrupt
  it and settings changed while statistics run are kept.
- A library closed right after creation is no longer reopened by the directory
  watcher, which caused `AlreadyInUse`.
- The daemon raises its open file limit at startup, avoiding `EMFILE` with many
  watched folders.
- The daemon no longer leaves a 1 MB file named `:memory:` in its working
  directory.

### Performance (#202)

- Opening a folder that is not indexed no longer rebuilds the file type
  registry for every file, which took about 25 s for 10,000 files in debug
  builds.
- The Jobs panel lists jobs without loading each job's saved state.

## 2.0.0-alpha.14 — 2026-10-14

### Performance (#199)

- Folder navigation in the Linux desktop app is about 8x faster: the median
  folder change drops from about 450 ms to about 55 ms, with about 4x less
  WebKit CPU. On Linux the main window no longer applies backdrop-filter blurs,
  because WebKitGTK re-blurred 14 controls on every folder change. The TopBar,
  tab bar and library switcher keep their opaque surfaces. macOS, Windows and
  the web app are unchanged.
- File views build the context menu once, when an item is right-clicked. Each
  visible item had mounted its own menu: a dozen mutations plus an "Open With"
  lookup over IPC per item on every folder change.

### Desktop (#198)

- Sidebar keyboard focus uses a subtle inset outline that remains fully visible,
  and its footer controls now have equal spacing.
- Middle-clicking a folder tab closes it, matching browser tab behavior.

## 2.0.0-alpha.13 — 2026-10-13

### Performance (#193)

- The desktop app no longer idles at full CPU. `jobs.list` returned silent
  browse indexers, so a client that listed one mid-run kept it at
  "Indexing 60%" forever and its spinner kept WebKitGTK's compositor busy.
  Idle webview CPU drops from 60–100% to 1–3%.
- An empty folder is polled at most 8 times instead of every 750 ms forever.
- Tabs saved by older builds with the `unknown-device` slug list their folder
  again instead of failing with "Location root path is not local".
- `daemon.log` is written again: config v7 moves the log filter off the
  pre-rename crate names.

### Previews (#193, #195)

- Folders that are not indexed show real previews for images, videos (first
  representative frame) and PDFs (first page) instead of a generic icon.
  Previews are cached by path, modification time and size. Videos and PDFs use
  the host's `ffmpeg` and `pdftoppm`; the AUR package lists `ffmpeg` and
  `poppler` as optional dependencies.

### File management (#194)

- Trash view: list, restore and permanently delete items in the system trash
  (Linux and Windows), from the sidebar footer. Moving files to the trash can
  be undone.
- Batch rename: find/replace plus a `{name}`/`{n}` pattern with a live
  preview; empty, slashed or colliding names are blocked; one undo reverts
  the whole batch.
- Find duplicates in a folder. Every set is confirmed by reading the files in
  full, symlinks are skipped, and extra copies move to the trash with undo.
- Compare two folders and merge their differences. Changed files keep the
  newer copy; the older one goes to the trash.

### CI (#195)

- Desktop-only pull requests no longer fail the daemon spawn test: the empty
  `--no-daemon` sidecar placeholder had replaced the debug `wing-daemon`.

### Dependencies (#180, #187, #188, #190, #192)

- Dependabot updates, including `zod` 4.6.5, `style-to-js` 2.0.2 and
  `eslint-plugin-jsdoc` 65; Expo SDK 57 pins held for mobile (#191).

## 2.0.0-alpha.12 — 2026-10-12

### Brand (#172)

- New WingDrive mark: the three stacked wing feathers without the drive
  spindle. Every icon is regenerated from `.github/logo.svg`: desktop (Linux,
  macOS, Windows), iOS and Android launchers, the Android splash, the docs
  favicon and the `wing` CLI banner.

### Mobile (#148, #173)

- Native dependencies are back on the versions Expo SDK 57 pins, so the iOS and
  Android builds resolve again.
- NativeWind 5 on Tailwind CSS 4, the same Tailwind major as desktop and web.
- Mobile bundles build again: `@babel/plugin-transform-runtime` 8 needed Babel 8,
  while Expo SDK 57 runs on Babel 7.

### Security (#148, #170, #175)

- CodeQL runs in advanced setup with the `security-extended` suite on actions,
  JavaScript/TypeScript, Python and Rust. Swift returns under SEC-009.
- TruffleHog scans every pull request and push for leaked secrets, and the full
  history weekly.
- `main` and the `v*` release tags are protected by repository rulesets.
- Fixed CodeQL findings: the macOS and browser adapters copied their databases
  to a predictable temporary name; an Explorer URL parameter named `__proto__`
  could reach the object prototype; macOS framework signing passed the signing
  identity through a shell.

### Extensions (#174)

- The Photos and test extensions build for WASM again, and CI now builds both.
- The SDK enables `uuid`'s browser randomness on `wasm32`, so every extension
  can create v4 UUIDs.

### Server (#176)

- The Docker image moves to Ubuntu 26.04 with FFmpeg 8.

### Toolchain and dependencies (#168, #171, #177, #178)

- Rust 1.99.0, with every crate on its latest compatible release.
- 13 Dependabot updates, including `zip` 8, `ed25519-dalek` 3, `@headlessui/react` 2,
  ESLint 10 and `react-markdown` 10; JavaScript packages updated within their
  ranges (Expo 57.0.28, Radix UI, Tauri plugins, Vite 8.3).
- `cargo xtask setup` renders its config template in-process, which drops the
  `mustache` crate and the `log` 0.3 it pulled in.

### CI (#147, #149)

- Rust gates run only for the apps a pull request touches; release jobs are
  split; typecheck uses `bun check`.
- Pull requests get path, branch, size and type labels.

## 2.0.0-alpha.11 — 2026-10-10

### Build (DEV-004, #145)

- Local Rust builds write far less to the SSD. `just dev-server`, `just cli`
  and `just build` use the same `ffmpeg,heif` features as `just dev-daemon` and
  Tauri dev, so they share one `wing-core` build instead of a 2.4 GB
  incremental cache per feature set.
- `cargo xtask setup` caps parallel build jobs at half the CPUs outside CI.
- `just clean-stale` removes incremental caches and artifacts untouched for
  7 days.
- No changes to the app itself; this release reinstalls alpha.10's behavior.

## 2.0.0-alpha.10 — 2026-10-09

### Faster opening (DESK-010, #140, #143)

- A cold `wingdrive <folder>` paints the folder's listing in about 2.1 s, down
  from about 7 s. The daemon answers in under 1 s on a fresh install, the
  startup screen leaves as soon as it does, and the window starts on the
  requested folder instead of the Overview.
- Small folders that are not indexed yet list in the first response instead of
  appearing after a refetch; large folders still fill in progressively.
- With WingDrive running, `wingdrive <folder>` hands the folder to the open
  window over D-Bus before GTK starts (33 ms in the release smoke test).
- Test and development instances keep single-instance on with their own bus
  name, so they never hand launches to the everyday WingDrive.

### Indexing (#138)

- Ephemeral scans index the whole tree without rules for file sync
  (INDEX-011), and browsing inside a recursively indexed root reuses that index,
  including through symlinks (INDEX-012).

### Memory on Arch (DESK-011)

- Measured the AUR package on Arch's WebKit 2.54.1: 518 to 538 MiB with 15
  tabs, within the 550 MiB budget. The release smoke test prints per-process
  memory.

### Dependencies (#141)

- sqlx 0.9, bip39 3, thiserror 2, x25519-dalek 3, generic-array 1.4,
  kamadak-exif 0.6, iroh-mdns-address-lookup 0.6, dirs 7, base64 0.23,
  tower-http 0.7, gix-ignore 0.24, downcast-rs 2, and semver-compatible updates
  of the Rust and JavaScript dependency trees. Pairing words are pinned to the
  BIP39 reference vectors by a test.

### Build and release (#142)

- CI saves its Rust cache from `main`, skips the Rust job for changes that
  cannot affect it, and builds test binaries once (pull requests: about 58 min
  to about 17 min).
- The release reuses its own cache, waits for the tagged commit's CI instead
  of repeating its checks, and can republish to AUR alone (`aur_only`).
- `just ci-local` runs the CI gates locally before a push.

## 2.0.0-alpha.9 — 2026-10-07

### Linux desktop as the default file manager (DESK-000, #135)

- `xdg-open` on folders, launcher arguments and `file://` URIs open WingDrive; a
  second launch opens a tab in the running window.
- Background mode in the tray and Start at login (`--hidden`).
- `org.freedesktop.FileManager1` service, so "Show in folder" from other apps
  reveals the file in WingDrive.
- Open With lists the installed applications for the file type, with Always
  Open With to change the default.
- Open Terminal Here (Shift+F4), New File (Ctrl+Alt+N), Create Link, and Unix
  permissions and group in the Inspector.
- Compress (zip, tar.gz, tar.bz2, tar.xz, tar.zst) and extract (also 7z) as
  cancellable jobs; hostile archives cannot write outside the destination.
- Network locations and devices through gvfs (SFTP, SMB, FTP, WebDAV, phones,
  cameras), with Connect to Server.

### Packaging (TAURI-015)

- `wingdrive-bin` runs on Arch's GTK, WebKit and glib and bundles only FFmpeg,
  fixing `gdbus` symbol errors and a WebKit abort on exit (477 → 198 MiB).
- Closing the app stops the daemon it started.

### Fixes

- Folder listings update live again for local folders.
- Jobs interrupted by a restart no longer stay "running" forever.
- The Job Manager shows live progress; cancelling an archive job no longer
  spins the CPU.
- The empty-space menu opens anywhere outside an item; Rename works on a
  right-clicked item that is not selected.


### Sync

- A peer no longer loses an entry's content link when a discovery-phase state
  for that entry arrives after the content-phase state. The link is kept while
  size and modification time are unchanged.
- Changes received during a periodic incremental catch-up are applied once it
  ends. Before, they stayed buffered, and a peer could end with entries
  missing their content links. (#133)

### Indexing

- The first index of a location without a volume detects and records the
  volume, instead of failing with "Location volume_id not set". (#133)
- The root entry update retries when SQLite reports "database is locked"
  instead of failing the indexing job. (#132)

### Follow-ups

- Integration tests: fixed job shutdown and job resumption test setup; the
  ts-client daemon bridge suites skip when no bridge is configured. (#136)
- Open With shows application icons and opens the whole selection at once. (#137)

## 2.0.0-alpha.8 — 2026-10-06

### Indexing (INDEX-010, #116)

- Ephemeral browsing and volume indexing reuse the persistent UUIDs of paths a
  library already indexed, instead of minting new ids that orphan tags and
  metadata. Reconciliation runs in the background after discovery, scoped per
  library, and `ResourceChanged` carries the temporary id so clients swap it in
  place.

### Sync (#117)

- Location creation sends its root entry and location with UUID foreign keys,
  so a peer no longer hits FOREIGN KEY failures when the location arrives
  before its root.
- MIME types get one identity across devices instead of a random UUID per
  device.

### Brand (BRAND-002, #118)

- Spacebot is now Wingbot, Spacedrop is now Wingdrop (`wing network
  wingdrop`), the in-repo design system is WingUI, and Spaces are Wings in
  sidebar copy, CLI output and docs. Stored and wire names stay compatible.

### Linux runtime findings (TAURI-006, #119)

- Copy and move between `local` and this device's slug or UUID stay local
  instead of failing with "Could not find node_id for device".
- A receiver that refuses a transfer replies with the reason, and the sender
  shows it. Remote job results now reach the sender.
- Rename is F2 on Linux and Windows. Menus show the platform's shortcut glyphs.
- TopBar overflow panels (Views, Sort, View Settings) render inline in the
  menu, so they no longer close before a choice registers.
- `network.spacedrop.send` fails with an explicit error instead of reporting
  a send that never happened. The native View menu with the Wingdrop demo is
  limited to debug builds.

## 2.0.0-alpha.7 — 2026-10-06

### License

- WingDrive is now licensed under **Apache-2.0**, replacing FSL-1.1-ALv2.
  Upstream Spacedrive relicensed to Apache-2.0 in `bcc124765`, whose only
  parent is the WingDrive fork point `6dfeccf21`. See [CREDITS.md](CREDITS.md)
  for the provenance and the exceptions: file-kind icons stay GPL-3.0-only and
  the SpaceUI-derived packages stay MIT. Releases up to `v2.0.0-alpha.6` stay
  under FSL-1.1-ALv2. (#114)

### Data safety on Linux (TAURI-013, #112)

- Device, volume and location cards no longer reach file commands. Before
  this, pressing Delete with a location card selected sent the location root
  to `files.delete`.
- The selection is rebuilt from the displayed items, so deleted, renamed or
  hidden entries drop out of it.
- New Folder, Paste and external drops target the active column's folder.
  They are disabled where no single folder is shown.
- Copy and move report partial outcomes: failed and skipped counts, plus the
  error messages. Skipped items no longer count as copied, and one bad source
  no longer discards the items that already finished.
- Settings that nothing read were removed. System volume auto-tracking now
  honors its setting.
- Redundancy "shared" now lists only content present on every selected
  volume.

### Runtime robustness and search (TAURI-014, WATCH-005, #113)

- Each window gets its own event subscriptions. Closing or reloading one
  window no longer cancels the streams of the others. Streams reopen with
  backoff after the daemon restarts.
- Settings, Jobs, Inspector, Quick Preview and Spacebot windows share one
  shell: toasts, dialogs, jobs, theme, live file events, an error boundary
  and daemon reconnect. The Jobs window no longer throws outside
  `JobsProvider`.
- The startup screen gives up after 45 s and shows the start and install
  controls.
- Restart Daemon reaps a crashed child daemon. On Linux the library lock
  treats zombie PIDs as gone, so the library reopens.
- Search can be scoped to the folder or the location. The scope stays put
  while typing, and input is debounced.
  - Kind filters work.
  - Results follow the sort direction and the hidden-files setting, and load
    200 at a time.
  - Folder scope no longer matches sibling folders that share a prefix, and
    no longer treats `_` and `%` as wildcards.
- Watcher: a reused ext4 inode is no longer mistaken for a rename. Renames
  update the extension, and dotted directory names keep their full name.
- Sources gets Retry buttons, and path bar folders accept dropped files.

### Fixes ported from upstream Spacedrive (FORK-005, #115)

- Transfers are verified with a blake3 hash of the full file in both
  directions. Pull transfers used to always fail their final check. A
  shorter file replacing a longer one is now truncated correctly.
- Sync pauses for 5 minutes after 3 consecutive backfill failures instead of
  retrying every few seconds.
- Paired devices reconnect after an in-process restart, and devices that
  never connected this session are redialed. Presence no longer flaps
  online/offline. Direct paths over Tailscale show as a separate connection
  method.
- Jobs no longer linger in the client after they finish. Jobs that cannot
  resume after a restart are marked failed with a reason, and a duplicate
  dispatch returns the job already running.
- Discovery never indexes the daemon's own data directory.
- The library watcher no longer opens a library that is still being created.
- The macOS shallow watch now delivers events.
- Linux integration tests were updated for stale assertions and made
  independent of the environment.

### Development

- `just dev-desktop` starts Vite before the daemon build.
- UI primitives and AI components resolve from in-tree sources.
- Auxiliary windows are shown before they are focused.

## 2.0.0-alpha.6 — 2026-10-04

First WingDrive release published on GitHub and on the AUR (`wingdrive-bin`).
See the [release page](https://github.com/bernardopg/wingdrive/releases/tag/v2.0.0-alpha.6).
