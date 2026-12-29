---
id: SEC-014
title: "Give a paired device only what its owner chose"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: High
milestone: M7
sprint: S10
tags: [security, network, pairing, sharing]
related_tasks: [SEC-016, SEC-012, SEC-015, SEC-004, SHARE-002]
last_updated: 2026-12-28
---

## Description

Pairing is the permission today. A paired device that is in no library of the other one gets the index of every library that shares, and can read and write files in its locations. The sharing policy "off" stops reads and sync, and does not stop writes. Checked on 2026-12-27 between two cores with the code of 3.20.0.

This task separates the two: pairing proves which device it is, and a grant says what it may do. It covers whole libraries. Single folders are SEC-015.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), approved on 2026-12-28.

## Implementation Steps

- [ ] Write one function that decides about device, action and resource, and call it from every entry of the network: file read, list, write, folders and delete, sync, library discovery and registration, and job activity
- [ ] Store grants and revocations as signed records that are only added, with final revocations. Give them a version, a kind of key and the recovery methods of SEC-016 from the start
- [ ] Ask at the end of a pairing what the device may see: everything, a choice, or only Wingdrop. Show the same choice on the device page
- [ ] Add a fast switch per library for every paired device, and `wing access list`, `grant` and `revoke`
- [ ] After the update, list the devices that are registered in a library and let the owner confirm each one or all of them. Give no grant before, because a device can register itself today
- [ ] Let each existing device accept the first manager once, in the app or with `wing access accept`, with the same short code on both sides
- [ ] Tell the owner once about paired devices that lose access

## Acceptance Criteria

- [ ] A paired device without a grant gets no name, count, file or change of any library, and cannot write
- [ ] A device with the choice "everything" also gets a library that is created later
- [ ] A device that was introduced by another one gets nothing until a manager chooses
- [ ] With the policy "off" no write from another device arrives
- [ ] Grants and revocations give the same result in any order, repeated and after a restored backup
- [ ] One manager alone cannot name another manager. That needs a recovery method that exists already, or a second manager
- [ ] Two managers who remove each other are both out. A grant of either one stays only when the removal of its signer lists it, in any order of arrival, and the app fills the list with every grant it knows
- [ ] A manager who removes the others with an empty list, or revokes every grant, takes access away and gives nobody any. No device loses its copy of the library or its files
- [ ] A device that registered itself before the update gets nothing until the owner confirms it, and cannot make itself the first manager of another device
- [ ] A library that waits for these answers loses no change. The changes of the time before arrive after the confirmation
- [ ] A test lists every entry of the network and fails when one does not ask
