# Library access and shared editing

Status: approved by the author on 2026-12-28, with several ways to recover a library. Tasks: SEC-014, SEC-015, SEC-016, SEC-004, CORE-036, VOL-011, LSYNC-028, LSYNC-029, FILE-014 and FILE-015.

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
- One manager can remove another one, and it works at once, because a lost laptop cannot wait. The removal lists the grants of the removed manager that stay. The app fills the list with every grant it knows, and the owner takes out what looks wrong. Grants that are not on the list are void, so a stolen device cannot sign one with an old date.
- A removal counts even when its signer is removed too. Two managers who remove each other are both out, and nothing can be changed until a recovery. Both lists count: a grant stays only when the removal of its signer lists it. After a mistake between two honest managers the lists are complete, and everybody else keeps their access.
- A thief with a manager device can leave the list empty, or revoke one grant after the other. The records cannot show which of the two managers is the thief, so no rule can keep the good grants and drop the bad ones. The design takes the safe side: one manager can take access away from everybody, and can never give access that outlives its removal by the owner. The devices then stop talking to each other. Each one keeps its copy of the library and its files, and a recovery gives the access back.
- The recovery methods stand above the managers, see below.

A device that is offline does not know of a revocation until it connects again. Until then it still serves the removed device. The interface shows which devices have not confirmed yet. Every system without a central server has this limit.

### How records are read

The code is `core/src/library/access/`. `decide` is a function of the records and of the root that the device trusts, and of nothing else: no clock, no order of arrival. Two rules cover every case that the text above leaves open. **What gives access counts only when it is certain. What takes access away counts as soon as it is possible.** Where the records allow two readings, somebody loses access and nobody gains any.

| Case | Rule |
|---|---|
| What is signed | The text of the record, byte by byte, after a line that names this format. A signature is therefore worth nothing elsewhere, and a pairing challenge is never a record. |
| A version, kind or field that is not known | The record is stored and passed on as it came, and gives nothing. A field may be a limit, so a grant with an unknown one does not count. A revocation or a removal of a manager with an unknown field counts. |
| Kinds of key | Ed25519 and P-256 are checked. Another kind can be named and proves nothing. |
| Who can revoke or remove | Every key that was ever a manager in this epoch, also a removed one. Records cannot show whether a revocation is older than the removal of its signer. |
| Several removals of one manager | A grant stays when all of them list it. |
| Grants *to* a removed manager | They end with the removal. A later grant names the removals that it knows, and then counts, as viewer or editor. The key is not a manager again before a recovery. |
| "Every paired device" | Reaches devices that were paired directly. Not one that was introduced and that nobody here answered for, and not a removed manager. |
| A manager together with a recovery way | Counts also after that manager was removed, whatever the list says. Nobody can add such a record later without the way. Otherwise a thief could remove the device that they hold with an empty list, and undo the phrase of the owner. |
| Two managers without a way | Only as long as neither is removed, or the removal lists the record. |
| The first recovery way | "There never was one" cannot be read from a set: a second first way with an old date looks the same. So the root names a key that is used once. The device signs the first way with it and destroys it in the same step. Two records with that signature mean that the key was copied, and none of them counts. |
| The end of a way | Lists what stays of the records that needed it, like the removal of a manager. Ways that end each other are both over. |
| An ended phrase and a manager | Whoever has both can end that phrase once more without the new one on the list. Then no way is left, and they gain none. |
| Two recoveries with the same phrase | The records cannot show who used it first. All devices take the same one. SEC-016 decides whether a device also remembers the one it saw first. |
| An old phrase after a recovery | A recovery with a way that was ended after another recovery does not count. |
| Limits | Every key that has or had a say fills a share of its own: 4,000 records and 4 MiB that end something (revocations, removals, ends of ways, recoveries), and as much of the rest. A thief with a removed manager can therefore fill only that manager's share, and what gives access takes no place from what ends it. A record with several signatures needs room in one of the shares. A record that another key with a say lists to stay needs none: the good grants of a stolen device find their place also after its thief filled the share. Of the records without a known signer, 256 are kept per library, with 4 MiB. Known records are never pushed out. |
| A large set | Travels in parts. What ends something goes first. Records that find no place are not sent again in the same exchange. |

A device keeps the records in two places: in its key store, and in the library, so that a backup has them. It reads both. A library that was restored from an older backup therefore knows every revocation that the device knew. On another computer the restored library has the records and no rights: a device answers others only when it has access to the library itself.

### What each device decides for itself

The records say what a library allows. Some answers belong to one device and stay on it. Where the text above leaves a case open, the rule gives less access.

| Case | Rule |
|---|---|
| Who becomes the first manager | The device on which somebody first shares the library or gives access to it, also a phone. This happens by itself only when no other device is registered in the library. Otherwise the owner names it, as described under "Existing installations". |
| A second manager | No operation of SEC-014 names one, because no recovery way can be set up before SEC-016. A role "manager" in a request is refused. |
| Root of a library | A device trusts one, which it learned when it joined or when its user answered. Another root is a question that says it replaces the present one. It is never taken by itself. |
| "Everything" | Kept on the device that gave it, for one pairing. It applies to libraries that this device manages, also later ones. It never brings back a role that somebody took away in one library. |
| "Nothing" | A veto of this device. It holds whatever the records of a library say. |
| The switch for every paired device and a smaller answer | The larger role counts. A library that is not on the list of a device, or that is on it with a smaller role, stays as the switch says, and the operation names it with the reason. The other rule, that the answer about one device wins, would give more access in the end: to take back a viewer's role would make an editor of it wherever the switch is on. To except one device, end the switch or choose "nothing". |
| Nobody answered yet | A device that was paired directly may put a copy of its own library here, because that shows nothing of this device. One that was only introduced waits for an answer. |
| Questions | Kept in memory. They end with a restart, and the other device asks again. |
| Who synchronizes | Two devices that let each other in. One that is let in and has not allowed the other side sends nothing. They find out when they connect, when the records change, when a library opens, when its sharing policy lets devices in again, and when a veto ends. |
| Changes of the time before | After both have answered, each one asks the other for everything once. The ordinary catch-up goes on from marks, and a version before 3.21 may have set them past changes that never arrived. Later comparisons use the ordinary catch-up. A viewer is not asked, because its changes do not count. |
| Removing a device | Ends its grants in the libraries that this device manages. Ending only the pairing does not, because the key then has no connection. |

### Recovery

Losing every manager must not end a library, and finding one device must not be enough to take it. So there are several independent ways, and the owner chooses which ones to have:

| Way | What it needs | Good for | Risk |
|---|---|---|---|
| **Second manager** | Another computer or server that is a manager. First a recovery way must exist: approvals, a phrase, a file or a security key | A device that broke or was lost and that nobody uses. The other one removes it and works on alone. The recovery way names the next second manager | Alone it would not help against a thief who uses the stolen device: both can remove each other |
| **Phone as manager** | The phone, with fingerprint, face or its code for each change | People who have one computer | A phone is lost more often. Off until the owner turns it on |
| **Approvals** | A number of chosen devices or people agree, for example 2 of 3: phone, tablet, a relative | A phone that helps and cannot act alone | The chosen ones must be reachable |
| **Recovery phrase** | 24 words on paper or in a password manager | Everything is lost or stolen | Who finds the words can take over |
| **Recovery file** | The same kind of secret as a file or a printed QR code, with an optional password | USB stick, safe, password manager | As the phrase |
| **Security key or passkey** | A hardware key, or a passkey of the system | People who have one. Comes later | Depends on the vendor for synchronized passkeys |
| **Start again from a copy** | A device that still has the library | The last resort, always there, needs no secret | It is a new library with the same tags, notes and file records. Every other device joins again |

Rules:

- Each way is a set of keys and the number of them that must sign. The phrase is a set of one, and "2 of 3 devices" is a set of three. So there is one check for all of them, and no secret is split into parts.
- A recovery names the new managers and lists the grants that stay. It starts a new epoch: older records that are not on its list no longer count. This also undoes what a thief signed. For access that a thief took away, the recovery signs new grants: the app shows who had access without the records of the removed managers, and the owner confirms the list once.
- Three changes decide who controls the library: naming a manager, adding a recovery way, and removing or replacing one. Each needs two managers, or one manager with an existing way. A thief with one manager device can therefore not cut off the owner, plant a phrase of their own, or name a second device to get the second signature.
- There is one exception: the only manager of a library that never had a recovery way adds the first one alone. So a recovery way always comes before the second manager, and the app makes both in one flow. A library with two managers and no recovery way cannot exist. If it could, and one of the two broke, the other one could never name a new manager.
- Removing a manager is the one step that a single manager can take, because it takes rights away and gives none. If the thief and the owner remove each other, a recovery way decides.
- The last recovery way can be replaced, not removed. Two managers can replace a phrase that was lost. One manager without the phrase cannot, and then only a new library from a copy is left. So when a manager is removed, the app says this and asks to name the next one with the phrase.
- Whoever has two unlocked manager devices, or one and the phrase, controls the library. The phrase therefore does not belong in the same bag as the laptop.
- Two recoveries at the same time: the way that stands first in the list wins on every device. The phrase and the file stand first.
- Every device shows a recovery, with the device, the way and the time. After the phrase or the file was used, the app asks for a new one.
- A backup of a library contains the records and no secret of a recovery. Whoever finds a backup gets no rights in the running library.
- The phrase is made on the device, shown once and checked by asking for some of its words. It is never written to a log, an event, a synchronized record or a crash report. The words differ from a pairing code in number, and each field refuses the other kind with a clear message.
- The library page says how many ways exist. It warns when the loss of one device or one paper would leave none.

**Phones.** A phone is an approver by default when the owner turns recovery on for it. The owner can make it a manager. Its key is protected by the hardware of the phone and asks for the owner at each signature. The records carry the kind of key, because the Secure Enclave of an iPhone signs with P-256 and not with the Ed25519 keys that WingDrive uses for connections. Which protection an Android phone gives has to be read from the phone, not assumed.

An example with two computers and two phones: laptop and home server are managers, both phones together can approve, and the phrase is on paper. Losing any one of them costs nothing. Losing both computers is solved by the phones or by the paper.

### Existing installations

- Being in a library today is no proof of a choice. A paired device can register itself in every open library that shares, and nobody is asked (SEC-012). So the update turns no registration into a grant by itself.
- The first manager device is named once, by a click on one computer. The same page lists every device that is registered in the library, with its name, its kind and the time it joined. None is selected. The owner picks the ones that stay and their role, or presses "These are all mine". The app then offers a recovery way, and after it a second manager.
- Any registered device could claim to be the first manager. So each other device asks its own user once: "Laptop wants to manage this library". The page on both shows the same short code. A server without a screen answers with `wing access accept`. A device that joins later learns the manager when it is paired.
- Until these answers are given, devices do not synchronize or open files of each other. Each one keeps working with its own copy, nothing is lost, and the changes travel afterwards. The app shows this as one open question and not as an error.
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

When somebody creates or opens a library on a share, WingDrive offers this: "Keep the library on this computer and work on the files of the share". An existing library on a share is copied once, and the original stays readable, marked as moved.

The lock does not protect this copy, because with the mount option `nobrl` another computer does not see it. So the copy has its own safeguards:

- The app asks the user to close the library on every other computer, and names the ones that opened it last. The copy starts after a confirmation.
- It copies the database together with its log files. When one of them changed between the start and the end, the copy is thrown away and the app says that another computer is still writing.
- The copy must pass the integrity check of SQLite before it is used.
- A version that knows the mark does not open the original for writing, and offers to join the new library instead. An older version does not know the mark. So the app remembers the state of the original and compares it at each start while the share is reachable. After a later write it tells the user, keeps the original, and offers to copy it again when the new library has no changes of its own.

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
| 2 | SEC-016: recovery | Before people rely on managers. Until this step a library has one manager, because a second one needs a recovery way. The records of step 1 already know the recovery methods |
| 3 | FILE-015: deliver a delete to another device and report its real result | Only after step 1, or any paired device could delete |
| 4 | FILE-014 and LSYNC-028: no lost content, no lost field | Protects people who already share a library |
| 5 | CORE-036: offer a local copy instead of opening a library on a share | Removes the case that damages a database |
| 6 | VOL-008, then VOL-011: one share, one index | Makes case B comfortable |
| 7 | SEC-015 and SEC-004: folders for guests, accounts in the browser | The example of the father |
| 8 | LSYNC-029: the mailbox | Only if case C is real |

## Proof

- Four cores: owner, second device of the owner, guest with one folder, paired device without a grant. For each entry of the network the test tries each role, and the names of other folders must not appear in any byte that the guest receives.
- Recovery: each way alone after all managers are gone, a thief with one manager device who removes everybody with an empty list, revokes every grant, adds a phrase or names another manager, two recoveries at the same time, and a phrase that was replaced before. The owner ends in control on every device.
- Records of grants, revocations and recoveries in every order, repeated, and from a restored backup give the same result.
- Two devices change one library while separated, 1,000 random operations, then connect: the same state on both, and every content that was written still exists.
- Two computers and a Samba server without WingDrive: a library is created from the share, both change it, and no database file appears on the server.
- On the real network: a phone gets one folder of the home server, and loses it while a copy runs.

## Open points

- How long the approvers have to answer, and how they are asked while the app is closed on a phone.
- Whether favorites and notes belong to the library, as today, or to each person. With several people the second is more natural, and it is a change of its own.
- Encryption on the server for a device that stores a copy but may not read it. Not part of this design.
