---
id: MOB-033
title: "Fix the small defects of the iPhone check"
status: To Do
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

## Implementation Steps

- [ ] Take the content of the sheets out of the backdrop button
- [ ] Open the location from the overview
- [ ] Delete the data of a library, or say that the files stay and where
- [ ] Sort the libraries by name
- [ ] Translate the error, keep device names on one line and use the icon of each device type

## Acceptance Criteria

- [ ] VoiceOver and TalkBack reach every action of the sheets
- [ ] A deleted library leaves no folder, or the dialog says that it does
- [ ] Each point above was checked on a real phone
