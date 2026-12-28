---
id: MOB-033
title: "Fix the small defects of the iPhone check"
status: Done
assignee: bernardopg
priority: Medium
milestone: M3
sprint: S11
tags: [mobile, ios, ui, accessibility, bug]
related_tasks: [MOB-030, MOB-032]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0 on an iPhone XS with iOS 18.7.12, in Portuguese:

- **Screen reader:** the action sheet of a file, the list of devices to send to and the prompt for a new folder are one single element for assistive technology. Its label joins all texts, and no action can be chosen. The `Pressable` of the backdrop wraps the content (`ActionsSheet.tsx`). The sheet of a Wingdrop offer is right.
- **Overview:** tapping a location only marks it. `OverviewScreen.tsx` ignores the selected location, so nothing opens. The same folder opens from Browse.
- **Deleting a library keeps its files.** The dialog says that it cannot be undone, and `LibrarySwitcherPanel.tsx` sends `delete_data: false`. The database stayed on the phone, where the user has no way to remove it. The desktop app sends `true`.
- **Library list:** the order changed between two openings of the list, so a tap by habit can hit another library or its trash button.
- **Wingdrop history:** a failed file reads "Sending vazio.txt failed" in the middle of the Portuguese text.
- **Overview:** a device name breaks inside the word ("archlinu / x") beside the "Local" label.
- **Send to:** computers and servers have the icon of a phone.
- **Rename prompts, also on Android:** with the keyboard open, the first tap on "Save" only closes the keyboard. The scroll view of the screen behind the dialog takes that tap.

## Implementation Steps

- [x] Take the content of the sheets out of the backdrop button
- [x] Open the location from the overview
- [x] Delete the data of a library, or say that the files stay and where
- [x] Sort the libraries by name
- [x] Let the first tap on "Save" work while the keyboard is open
- [x] Translate the error, keep device names on one line and use the icon of each device type
- [x] Give every control its role, and a name where it shows only a symbol. The shared `Button` had neither the role nor a touch area of 44 points
- [x] Say which pairing word is wrong, in the language of the app. A typing mistake showed "Operation failed: Action execution failed: Internal error: Invalid pairing code: Protocol error: Invalid BIP39 mnemonic", on the desktop too
- [x] Unlock the join form of the desktop after a failed pairing. It stayed on "Processing..."

## Acceptance Criteria

- [x] VoiceOver and TalkBack reach every action of the sheets (checked in the accessibility tree that they read: each action is its own button with a name)
- [x] A deleted library leaves no folder, or the dialog says that it does
- [x] Each point above was checked on a real phone

## Evidence

2026-12-27, iPhone XS with iOS 18.7.12 and a build of this change: the eight actions of a file are separate elements, the first tap on "Save" works with the keyboard open, a location opens from the overview, device names and the history are right. A wrong pairing word is named in Portuguese, and the form can be used again.

2026-12-27, Moto G7 and the final build: the eight actions of a file are separate buttons, a new folder needs one tap on "Save" with the keyboard open, and a deleted library leaves no folder in `files/libraries`. The phone has no TalkBack, so nobody listened to it.
