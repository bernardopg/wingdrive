# Library access and shared editing

Status: proposed on 2026-12-27, waits for the approval of the author. Tasks: SEC-014, SEC-015, SEC-004, CORE-036, VOL-011, LSYNC-028, LSYNC-029, FILE-014 and FILE-015.

Two questions, one answer each:

1. **Who may see what?** Pairing only proves which device is speaking. What it may do is a separate choice of the owner: everything at once, one library, or one folder.
2. **How do several devices change one library at the same time?** Each device has its own copy of the library database and the copies synchronize. Nobody opens the database file of somebody else over the network. The files themselves stay where they are, and everybody works on them.

## What is true today (3.20.0)

Checked in the code, and the first two over a real connection between two cores.

| Fact | Consequence |
|---|---|
| Pairing is the permission. A paired device that is in no library of the other one can ask for the index of each library that shares, and read files in its locations. | A device of another person cannot be paired without giving it everything. |
| The sharing policy "off" stops reads and sync. It does not stop a paired device from writing into the locations. | "Off" does not mean off. |
| A delete on another device is never delivered (`Unknown protocol: file_delete`), and the job reports success. Its receiver does not check which device asks. | The receiver must check permissions before the delivery is repaired. |
| Each device already has its own library database, and sync has no leader. | Several devices can already change one library at the same time. |
| Only one process can open one database folder. | Correct on one computer. It is a problem only when people put the database on a network share to have it on two computers. |
| Shared metadata merges per record: the last change of a file's notes, favorite or hidden mark replaces all three. | Two people who edit different fields at the same moment lose one change. |
| No write checks that the file is still the version the user saw. | The second writer replaces the work of the first one. |
| The accounts of `WING_AUTH` on the server all have full access. | A second person cannot get a smaller account in the browser. |

## Part 1: access

### Model

- **Device:** proven by its key, as today.
- **Person:** a name that groups devices and, on the server, a browser account. "Me" exists from the start.
- **Resource:** all libraries, one library, or one folder of a location with everything below it.
- **Role:** *viewer* reads. *Editor* also adds, changes and deletes files and metadata. *Manager* also decides who has access.

Nothing is allowed until a grant allows it. A grant names a subject (device, person or "every paired device"), a resource and a role.

The example of a home server, in these terms:

| Who | Grant | Result |
|---|---|---|
| My devices | Everything, manager or editor | Like root: every library and folder, also future ones |
| Father | Folder `/srv/father`, editor | Sees one folder. The others do not exist for him, not even as names or counts |
| Friend's laptop | Nothing | Can still offer a Wingdrop, which asks as today |

### The choice when pairing

The pairing ends with one question, "What may this device see?":

- **Everything. This is my device.** One click. It applies to libraries that are created later too.
- **Only what I choose.** A list of libraries and folders, each with a role.
- **Nothing, only Wingdrop.** Used when the question is closed without an answer.

The device page shows and changes the same choice later. A library has the fast switch "Every paired device" with a role. A server without a screen has `wing access list|grant|revoke`. A device that was introduced by another one (proxy pairing) gets nothing until a manager answers the question: an introduction carries identity and no permission.

### Member or guest

The two kinds of resource need two mechanisms, because a copy cannot be taken back:

| | Member (whole library) | Guest (one folder) |
|---|---|---|
| Gets | A full copy of the library database, which synchronizes | Live answers of the device that has the folder |
| Works offline | Yes | No. Files that were downloaded stay |
| After removal | Gets nothing new. What was copied stays there, and the interface says so | Access ends at the next request |
| For | My own devices, a partner | Father, a client, a colleague |

A synchronized copy that is filtered per folder was considered and rejected. Tags, content records and relayed changes connect all folders, so each new model could leak a name. A guest who never holds the database has nothing to leak. The guest protocol of [public shares](shares.md) (SHARE-005, SHARE-006) already needs the same folder scope, so both use one implementation of it.

### Where it is enforced

At the device that has the data, for every request. The interface hides what is not allowed, and that is comfort, not protection.

One function decides, `authorize(who, action, resource)`, and every entry calls it: file transfer (read, list, write, make folders, delete), sync, library discovery and registration, job activity, and the RPC sessions of the server. A new entry without this call must fail a test that lists all of them.

- `who` comes from the key of the connection, never from a field of the message.
- Paths are resolved before the check, so a link inside a folder does not lead out of it.
- A refusal does not say whether the thing exists.
- Sync accepts changes only over a connection of an editor or manager. A viewer can therefore not send changes, also not by claiming to relay those of another device.
- The policy "off" also refuses writes.

The permissions of the operating system stay in force below this. A folder that is also shared through Samba needs its own account there: WingDrive cannot limit what somebody reads without WingDrive.

### How a grant travels

Grants must reach all devices of the owner, and a stolen phone must be removable from any manager device. They cannot be ordinary shared records, because every editor may write those.

- Each grant and each revocation is a small record signed with the key of the manager who made it. A device checks the signature and the chain up to the root of the library before it uses the record.
- Records are only added. A revocation names one grant and is final, whatever its clock says. New access needs a new grant. Public shares already merge this way (SHARE-002), so any order and any repetition give the same result.
- A grant is valid while its issuer is a manager. Who removes a manager signs the grants of that manager again that should stay.
- Two managers who remove each other at the same time are both out. The root stays, so the library never becomes unmanageable.
- Phones are editors by default, not managers.

A device that is offline does not know of a revocation until it connects again. Until then it still serves the removed device. The interface shows which devices have not confirmed yet. Every system without a central server has this limit.

### Existing installations

- The devices that are in a library stay in it as editors. Nothing changes for them.
- The first manager device is named once, by a click on one computer. That creates the root.
- A paired device that is in no library loses the access that it had without anybody choosing it. The app says so once, with a button that opens the choice.
- An older version on the other side needs no change: it asks, and gets a refusal or a pending request, because the check is on the receiving side.

## Part 2: several devices, one library

### Rule

The database is never on a network share. The files can be.

SQLite says itself that a database file on a network filesystem can be damaged, and that its write-ahead log needs all processes on one computer ([source](https://www.sqlite.org/useovernet.html)). A better lock would only make people wait for each other. The measured state is in `docs/core/library.mdx`: over SMB the library either does not open or opens twice without protection.

So the lock stays, and nobody meets it: it separates two processes on one computer, not two people in a network.

```
   Laptop                    Home server                  Phone
   own copy of the library   own copy of the library      own copy of the library
        \_______________ sync, no leader ________________/
        |                        |                        |
        +---- the same files: SMB, NFS or WingDrive ------+
```

### Three ways to have files on a server

| Server | How it works |
|---|---|
| **A. Runs WingDrive** (home server, Docker, most NAS devices) | The server has its own copy and watches its own disks. It is the best case and works today for members. |
| **B. Only offers SMB or NFS** | Each computer keeps its copy locally and synchronizes directly with the others when they are on at the same time. |
| **C. Like B, and the computers are never on together** | The share is used as a mailbox: each device writes its changes as new files into its own folder there, and the others read them. |

When somebody creates or opens a library on a share, WingDrive offers this: "Keep the library on this computer and work on the files of the share". An existing library on a share is copied once, with the lock held, and the original stays as it is, marked as moved.

The mailbox (C) needs no lock, because each file has one writer and never changes after it appears under its final name (write under another name, flush, rename). The content is encrypted with a key of the library, as the server is not a member. A device removes its own files after all members confirmed them. It is the last step, and only worth building if people have case C.

### One folder, one index

Today two computers that add the same share get two locations, with two entries per file. The entries of a location belong to one device, and that fits a disk, not a share.

- A share has an identity that is the same on all computers: server and share name, confirmed by what is found there. Different addresses of one server are joined after the user confirms.
- The share is one volume of the library. Each device stores only its own way to it: `/mnt/files`, `Z:\`, or "over WingDrive".
- One device indexes it at a time. In case A it is the server itself. In case B the devices agree on one by a lease that expires, and another one continues when it is gone. Two that index during a separation do no harm: a file has the same identifier in both, derived from the share and its path.
- A device opens a file by its own path when it has one, and over WingDrive otherwise.

### Two people, one file

| What happens at the same moment | Result |
|---|---|
| Two people change different metadata of a file | Both changes stay: each field has its own clock |
| Two people change the same field | The later one wins, on all devices equally. A replaced note goes to the history |
| Both add or remove tags | Union. A removal applies to the additions it saw |
| Both replace the same file | The first becomes the file. The second is kept beside it as `report (conflict, Laptop, 2026-12-27 14.03).odt`, and both people are told |
| One renames a file while the other replaces it | Both apply |
| One deletes a file while the other changes it | The changed file stays. The person who deletes is told |
| Two people have a document open in Word or LibreOffice on a share | The office program and the file server handle it, as without WingDrive |

The rule behind the table: **no content is lost without a word.** It is the rule of Synology Drive and Nextcloud too ([source](https://kb.synology.com/en-us/DSM/tutorial/Synology_Drive_file_conflict_resolution)).

It needs a condition on each write: the client sends which version it saw (size, time and, when known, hash). The device that has the disk compares it directly before the change. Programs outside WingDrive can still write between the comparison and the rename. So the old file is exchanged or set aside instead of overwritten, and checked again afterwards. If it was not the expected version, both are kept.

**Reservation.** "I am working on this" is an option for files that cannot be merged, such as video projects. The device that has the disk keeps it, so no distributed lock is needed. It expires by itself when the holder disappears, shows a name, and can be taken over with a confirmation. It is a notice to people, not the protection: the condition above protects the content also without it.

## Order of work

| Step | Task | Why here |
|---|---|---|
| 1 | SEC-014: library access, the pairing question, one check at every entry | Everything else relies on it |
| 2 | FILE-015: deliver a delete to another device and report its real result | Only after step 1, or any paired device could delete |
| 3 | FILE-014 and LSYNC-028: no lost content, no lost field | Protects people who already share a library |
| 4 | CORE-036: offer a local copy instead of opening a library on a share | Removes the case that damages a database |
| 5 | VOL-008, then VOL-011: one share, one index | Makes case B comfortable |
| 6 | SEC-015 and SEC-004: folders for guests, accounts in the browser | The example of the father |
| 7 | LSYNC-029: the mailbox | Only if case C is real |

## Proof

- Four cores: owner, second device of the owner, guest with one folder, paired device without a grant. For each entry of the network the test tries each role, and the names of other folders must not appear in any byte that the guest receives.
- Records of grants and revocations in every order, repeated, and from a restored backup give the same result.
- Two devices change one library while separated, 1,000 random operations, then connect: the same state on both, and every content that was written still exists.
- Two computers and a Samba server without WingDrive: a library is created from the share, both change it, and no database file appears on the server.
- On the real network: a phone gets one folder of the home server, and loses it while a copy runs.

## Open points

- What replaces the root when its device is lost: a recovery phrase, or a second root that the app asks for.
- Whether favorites and notes belong to the library, as today, or to each person. With several people the second is more natural, and it is a change of its own.
- Encryption on the server for a device that stores a copy but may not read it. Not part of this design.
