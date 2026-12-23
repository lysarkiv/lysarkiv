# Design proposal: folders, volumes, offline originals and relinking (#227)

**Status:** approved after Thomas's review on 2026-11-22 and 2026-11-23.
Steps 1 (Volumes, #232) to 5 (Lightroom roots and offline import) are
implemented; see
[technical-direction.md](../tech/folders-and-the-library-sidebar.md#folders-and-the-library-sidebar-227-step-2)
for what step 2 deferred (Volume Info…, Remove from Archive…, Find Missing
Folder…, the rows' ⋯ button and the sidebar's filter field) and its
measurements. He took every recommended answer except
offline previews, which became a per-volume policy (see
[Previews for offline photos](#previews-for-offline-photos)); its
defaults, and the durable thumbnails, are **trial defaults** to revisit
after real use. All answers are recorded under
[Decisions](#decisions).
The Library sidebar described here is shared with
[Collections and the keyword hierarchy](collections-and-keywords.md)
(#228), which adds its Collections and Keywords sections.

Thomas, on #227: "Adding a 'folder' view would be nice too. And I for
example, in my LR catalogue, have photos on disk and on my NAS (via SMB
mount) too. Similarly it could be nice to have decent support for e.g. the
NAS being offline/unavailable." His way of moving photos is: rsync a
folder (or a selection) to the NAS, move the local copy to the Trash, and
then point the catalogue at the new place.

Today the Library shows one folder at a time (File ▸ Open Folder…), the
archive knows photos by their absolute path, a moved file becomes a new
photo while the old one goes offline, and "offline" means both "the disk
is not there" and "the file is gone". This proposal makes the archive
understand **volumes**, shows every registered folder in a **Library
sidebar**, separates **offline** (the volume is away) from **missing**
(the volume is here but the file is not), keeps everything usable from the
archive and durable thumbnails and previews while the NAS is away, and **relinks** moved
photos so their edits, metadata, collections and caches follow them.

## Contents

- [What we build on](#what-we-build-on)
- [Goals](#goals)
- [User stories](#user-stories)
- [The Library sidebar](#the-library-sidebar)
- [Folders and volumes in the sidebar](#folders-and-volumes-in-the-sidebar)
- [Volumes](#volumes)
- [What each view does with offline and missing photos](#what-each-view-does-with-offline-and-missing-photos)
- [Missing photos and relinking](#missing-photos-and-relinking)
- [Later: Move to…](#later-move-to)
- [Lightroom import of folders and volumes](#lightroom-import-of-folders-and-volumes)
- [Data model and archive schema](#data-model-and-archive-schema)
- [Scanning, slow shares and responsiveness](#scanning-slow-shares-and-responsiveness)
- [Previews for offline photos](#previews-for-offline-photos)
- [Commands and `ui.inspect`](#commands-and-uiinspect)
- [Menus](#menus)
- [Keys](#keys)
- [Undo](#undo)
- [Clean room](#clean-room)
- [Testing](#testing)
- [Phasing](#phasing)
- [Decisions](#decisions)

## What we build on

| Piece | Where | What this proposal uses it for |
|---|---|---|
| Archive `library` v6 | `crates/catalog-sqlite` (`schema.rs`, `library.rs`) | `library_roots` (opened folders, also the recent list), `folders` (one row per directory path), `photos` (UUID id, `source_path` unique, `folder_id`, file identity, `fingerprint`, `availability` online/offline), `scans` (per root, outcome `completed`/`cancelled`/`failed`/`root-offline`) |
| Photo ids are UUIDs | `Library::register` | Ids are not derived from paths, so a relink that keeps the id keeps everything keyed by it: `develop_state` and its history, culling, `photo_descriptive_edits`, `lightroom_links`, `preview_cache`, and #228's collections and keywords |
| Content fingerprint | `library_index::discover::fingerprint`, `sha256-headtail-v1` | SHA-256 over the size and the first and last 64 KiB. Cheap enough for every file over SMB (two small reads), and already computed for every indexed file. "Meant for later move detection" in the archive docs |
| Cache keys | `thumbnail.rs`, `developed.rs` | Thumbnails and developed thumbnails are keyed by photo id + source fingerprint (+ settings), **not by path**, so a relinked photo with the same content finds its cached images unchanged |
| Offline rules | `Library::finish_scan` | Only a completed scan changes availability; a cancelled or failed one never hides photos; an unreachable root marks its photos offline. Offline photos keep metadata, thumbnail, culling and edits. Nothing deletes a row today |
| `IndexService` | `crates/library-index/src/service.rs` | Background walk, batched registering, a bounded worker pool, visible-first priority, generations so stale events are dropped. One scan at a time; a new scan cancels the old one |
| Library view | `apps/desktop/src/library/`, `ui/library.slint` | Virtualised grid, the filter bar (kept per folder for the session), the photo sequence that Develop, the Loupe, Compare, Survey and the filmstrip follow, the Info panel on the right (I), tile states including OFFLINE |
| Export | `apps/desktop/src/export.rs` | Already leaves out offline and unsupported photos and says why |
| Lightroom import | `crates/lightroom-import` (`catalog.rs`, `plan.rs`) | Lightroom's root folders (`absolutePath`, `name`), per-root remapping in the dry run (#212), `Found::Catalog` for photos this archive already knows offline, pending rows for matched photos not yet seen, and reference previews read from `Previews.lrdata` beside the `.lrcat` |
| Native macOS calls | `objc2`, `objc2-app-kit`, `objc2-foundation` (already dependencies) | `NSOpenPanel` today; `NSWorkspace` volume notifications and `NSURL` volume resource keys in this proposal |
| Splitter | `ui/layout.slint` | The resizable pane edge the sidebar uses |

## Goals

1. **Every registered folder in one place**, grouped by volume, with
   counts, without opening folders one at a time.
2. **The NAS can be away.** Its photos stay in the archive, greyed, with
   their thumbnails, and with large previews of the photos a per-volume
   policy chose (picks, say, and whatever was viewed); culling, metadata, keywords and
   collections still work; nothing is ever removed because a volume is
   offline.
3. **Offline is not missing.** A volume that is not mounted makes its
   photos *offline*. A file that is not where it was, on a volume that is
   mounted, is *missing*. The UI says which, and offers the right action
   (Connect, or Locate).
4. **Moving photos keeps their work.** After rsync-then-trash, relinking
   is one confirmation, and the photos keep their ids and therefore their
   edits, history, culling, metadata, collections, keywords, links and
   caches.
5. **A share is the same share** whatever name it is mounted under, and a
   different disk that happens to mount at the same path is not mistaken
   for it.
6. **The window never waits on the network.** No file-system call on a
   registered volume runs on the UI thread.
7. **Lightroom's folder tree comes along**, and photos on a share that is
   offline during the import arrive offline, not missing.

Not goals here: multiple archives open at once, and transfers between
archives (both remain the policy in
[library-and-catalog.md](../library-and-catalog.md)); writing XMP sidecars
(#171); watching sidecars.

## User stories

- *The folder tree.* Thomas opens the app. The sidebar lists "This Mac"
  with his Pictures folders, "Samsung T7" with an archive, and "photo on
  nas" with fifteen years of shoots. He clicks 2024 ▸ Rome and sees its
  photos, including those in subfolders.
- *The NAS is off.* He is on the train. "photo on nas" is greyed with an
  offline badge. He still browses his picks from 2019 at full-window size
  from their offline previews (the rest show their thumbnails, marked
  "thumbnail only"), gives five photos a red label and adds keywords. Develop says
  the original is needed to edit. Exporting 2019 says "40 photos skipped:
  the original is offline (photo on nas)". At home, the share mounts and
  everything is online again without a rescan of the whole share.
- *rsync, trash, relink.* He rsyncs `~/Pictures/2024/Rome` to the share and
  moves the local folder to the Trash. Next time he opens the app, Rome
  under This Mac shows "412 missing", and a banner on it says "Moved to
  photo on nas ▸ 2024 ▸ Rome? Review…". He reviews: 412 of 412 match by
  name, size, content fingerprint and capture time. He clicks Relink. Rome
  now lives under the NAS with its edits, picks and keywords, and its
  thumbnails did not need to be rebuilt.
- *Locating by hand.* The share was not registered, or he renamed the
  folder on the way. He right-clicks the missing folder, chooses Find
  Missing Folder…, picks the new folder, sees the same review, and
  relinks.
- *A different mount name.* The share mounts as `/Volumes/photo-1` because
  something else took `/Volumes/photo`. The archive recognises the share
  by its URL and uses the new path; the other volume is not mistaken for
  it.
- *Lightroom.* He imports his Lightroom catalog while the NAS is off. The
  dry run says "photo on nas: not connected; 48,772 photos will be
  imported as offline". After the import, their thumbnails come from
  Lightroom's previews.

## The Library sidebar

This section designs the sidebar once, for both #227 and #228. The
Collections and Keywords sections are specified in
[collections-and-keywords.md](collections-and-keywords.md); here they are
shown only to place them.

### Where it is

A **left sidebar** in the Library grid, on the opposite side from the Info
panel (I), with a splitter to resize it. It shows in the **grid** only:
the Loupe, Compare, Survey and Develop keep the space for the photo and
show the current source in the filmstrip's label instead ("Rome · 3 of
412"). **Tab** in the grid shows or hides it (Tab is unbound in the grid
today, and it is the side-panel key in the Loupe and Develop), and
**Library ▸ Show Library Sidebar** does the same. Shift-Tab still hides
every panel. Its width and each section's open or closed state are kept
with the layout (`catalog.sqlite3.layout`), as the other panes are.

```text
┌ Library ──────────────────────────────────────────────────────────────────┐
│ (header: source "photo on nas ▸ 2024 ▸ Rome · incl. subfolders", filter bar)│
├────────────────────────────┬──────────────────────────────────┬───────────┤
│ 🔍 Filter sidebar          │                                  │  Info (I) │
│ ARCHIVE                    │                                  │           │
│   All Photos       52,386  │                                  │           │
│   Quick Collection ●    18 │          thumbnail grid          │           │
│   Missing Photos       412 │                                  │           │
│ ▾ FOLDERS              ＋  │                                  │           │
│   ▾ 💻 This Mac      1,204 │                                  │           │
│      ▾ Pictures      1,204 │                                  │           │
│         ▸ 2024  ⚠      980 │  ⚠ 412 missing                   │           │
│         ▸ 2025         224 │                                  │           │
│   ▸ 🖴 Samsung T7     3,410 │                                  │           │
│   ▾ 🌐 photo on nas ⦸ 47,772│  ⦸ offline (greyed)             │           │
│      ▸ 2015          8,201 │                                  │           │
│      ▸ 2016          7,960 │                                  │           │
│ ▾ COLLECTIONS          ＋  │  (#228)                          │           │
│ ▸ KEYWORDS             ＋  │  (#228)                          │           │
├────────────────────────────┴──────────────────────────────────┴───────────┤
│ status line                                                               │
└───────────────────────────────────────────────────────────────────────────┘
```

### Sources

What the grid shows is a **source**. Choosing a row in the sidebar makes
it the source; the filter bar then narrows that source as today. The
photo sequence (stepping, auto-advance, the filmstrip, Compare and Survey)
follows the filtered source, so nothing downstream changes.

| Source | Shows | Row |
|---|---|---|
| All Photos | Every photo in the archive | ARCHIVE |
| Quick Collection | #228's default target collection | ARCHIVE |
| Missing Photos | Every missing photo (shown only while there are any) | ARCHIVE |
| A volume | Every photo on it | FOLDERS, volume row |
| A folder | Its photos, and its subfolders' photos unless that is turned off | FOLDERS |
| A collection | Its members (#228) | COLLECTIONS |
| A keyword | Photos with it or any keyword under it (#228) | KEYWORDS |

- **One source at a time.** Intersections (a folder *and* a keyword) are
  made with the filter bar's keyword chips, which already exist. Choosing
  several folders at once is left for later.
- **Subfolders.** A folder source includes its subfolders by default.
  **Library ▸ Include Subfolders** (and a toggle in the header's source label)
  turns it off for the session. Counts in the tree always include
  subfolders, so a parent's count is the sum of its children plus its own
  photos.
- **The filter is kept per source** for the session, as it is kept per
  folder today.
- **The header** replaces today's folder label with the source and its
  scope: "photo on nas ▸ 2024 ▸ Rome · incl. subfolders · 412 photos".
  Clicking it scrolls the sidebar to the row.
- **Open Recent** keeps working: it lists recent sources, not only
  folders. (Superseded: #305 removed Open Recent; Import Photos… lists
  recent import sources.)

### Behaviour of the tree

- **Rows** are a glyph, a name, badges and a count, one list row
  (22 px) each, indented per level. A disclosure triangle opens a level;
  the open state is remembered per node.
- **Keyboard.** With the sidebar focused (click a row; Tab keeps its
  meaning inside the search field, where it takes the first keyword
  suggestion), Up and Down move, Left and Right close and open, Return
  makes the row the source and returns focus to the grid, Esc returns
  focus without changing the source. Typing goes to the sidebar's filter
  field, which narrows every section to matching names and opens the
  levels that contain matches. While the sidebar has focus, the grid's
  culling keys do not act, as while the search field has focus.
- **Context menus** (right-click or the row's ⋯) hold the row's actions,
  listed per section below and in #228.
- **Virtualised.** The tree is flattened to its visible rows, and only
  those rows exist as Slint items, as the grid does with tiles. A NAS with
  several thousand folders costs only the rows on screen.
- **Live counts.** Counts come from the archive (see
  [Performance](#scanning-slow-shares-and-responsiveness)) and update in
  place as scans register photos, relinks move them and #228 changes
  memberships.

## Folders and volumes in the sidebar

### Volume rows

Each volume that holds a registered folder is a top-level row under
FOLDERS:

| Glyph | Kind | Name shown |
|---|---|---|
| 💻 | The startup disk (the system volume group) | "This Mac" (its own name in the hover hint) |
| 🖴 | An internal or external disk | The volume's name, e.g. "Samsung T7" |
| 🌐 | A network share | "share on host", e.g. "photo on nas" |
| ❔ | Known only by a path (from the migration or a Lightroom import) until it is first seen mounted | The last path component, e.g. "photo" |

Any volume can be given a name of its own here (Rename…), which does not
touch the disk. A volume row's badges:

| State | Badge | Rows below | Count |
|---|---|---|---|
| Online | none | Normal | Photos on it |
| Offline | ⦸ "offline" | Greyed, still browsable | Photos on it, greyed |
| Unresponsive (mounted, but I/O is timing out) | ⏳ "not responding" | Greyed | As offline |
| Permission needed (macOS refused access) | 🔒 "no access" | Greyed | As offline |
| Scanning | a small spinner | Normal | Updating |

Volume context menu: **Connect** (offline network shares: asks macOS to
mount the share's URL; Finder handles the password and Keychain, and this
app never sees credentials), **Show in Finder**, **Synchronize** (rescan
all its registered folders now), **Rename…**, **Volume Info…** (kind,
file system, identity, mount path, last seen, aliases), and **Remove from
Archive…** (see [Removing photos from the archive](#removing-photos-from-the-archive)).

### Folder rows

Under each volume, the **registered folders** (today's library roots) are
the top level, shown by their path on the volume ("Pictures",
"Archive 2019", or "Users/tk/Pictures" in the hover hint). Below them, the
tree holds every folder with photos, and the folders between them.
Folders without supported photos anywhere below are not shown.

Folder badges and actions:

| State | Badge | Actions |
|---|---|---|
| Normal | none | Show in Finder, Synchronize Folder, Include Subfolders, Add Folder Inside… (add a subfolder of a not-yet-registered area), Remove from Archive… |
| Some photos missing | ⚠ "23 missing" | Find Missing Photos… (Locate), Review Move… when a likely move was detected |
| The folder itself is gone | ⚠ name greyed, "missing folder" | Find Missing Folder…, Review Move… |
| On an offline volume | greyed | Connect (for its volume), Show Cached Only |

**Adding folders.** **File ▸ Add Folder to Archive…** (Shift-Cmd-O) picks
a folder in `NSOpenPanel`, adds it as a registered folder on its volume
and scans it in the background, without changing the source.
**File ▸ Open Folder…** (Cmd-O) keeps its meaning: add the folder if
needed, and show it. A folder inside an existing registered folder is
already registered and is simply shown. A folder that contains registered
folders becomes their parent: the existing ones become ordinary folders
under it, keeping their photos.

*Superseded by #305:* **File ▸ Import Photos…** (Shift-Cmd-I) replaced
Open Folder…, Open Recent and Add Folder to Archive…; its Add mode adds
the checked photos of a folder or card as described here. See
[Importing photos](../tech/importing-photos.md#importing-photos-305).

## Volumes

### Identity

A registered folder belongs to a **volume**, and the archive remembers
how to recognise that volume independently of where macOS mounts it.

| Kind | Primary identity | Fallbacks | Notes |
|---|---|---|---|
| Startup disk | The system volume group | — | Paths under `/Users` live on the data volume, which macOS presents as `/`; both count as "This Mac" |
| Internal or external disk (APFS, HFS+) | The file system's volume UUID (`NSURLVolumeUUIDStringKey`) | Content probe | A reformatted disk gets a new UUID; the content probe and one question cover it |
| FAT or exFAT card or disk | The UUID macOS derives from the volume serial number | Content probe, then name and size | Cards are often reformatted; photos on cards are usually imported elsewhere first |
| SMB share | The **share URL**, normalised: `smb://host/share` with the user name and the default port removed, the host in lower case, the share name compared without case (SMB share names are case-insensitive) | Content probe, then a recorded alias (another host name for the same share) | Read from `NSURLVolumeURLForRemountingKey`, or from `statfs`'s mounted-from field (`//user@host/share`) |
| Other network file systems (AFP, NFS) | The remount URL | Content probe | Not expected for Thomas; handled the same way |

**The mount path is not the identity.** It is only where the volume's
folders currently start (`/Volumes/photo`). When the same share mounts at
`/Volumes/photo-1`, the archive moves the volume's mount path; every
folder and photo path under it follows, because paths are stored relative
to their volume (see [Data model](#data-model-and-archive-schema)).

**A different volume at a known path is not taken for the old one.**
Before a volume's folders are scanned, the app checks that the volume
mounted at that path has the expected identity. If `/Volumes/photo` now
holds an external disk named "photo", the share stays offline and the disk
is a different volume. Without that check, a scan would have found
nothing where the share's photos were and marked them missing.

**The content probe.** When a newly mounted volume does not match by its
identity but its mount path, name or share name matches a known volume,
the app checks a handful of that volume's known photos (up to eight,
spread over its folders) at their relative paths: each must exist with
the recorded size, and two of them must match the content fingerprint. If
they do, the app asks once:

```text
┌──────────────────────────────────────────────────────────────┐
│ Is "photo on 192.168.1.20" the same as "photo on nas"?       │
│                                                              │
│ 8 of 8 sampled photos are there with the same size and       │
│ content. 47,772 photos in this archive are on "photo on nas".│
│                                                              │
│            [Keep Separate]   [Use It for "photo on nas"]     │
└──────────────────────────────────────────────────────────────┘
```

Accepting records the new host (or new UUID) as an **alias** of the
volume, so the question is not asked again. Keeping separate records the
refusal, so it is not asked again for that pair either.

### States

```mermaid
stateDiagram-v2
  [*] --> Unknown: migrated or imported path
  Unknown --> Online: mounted, identity bound
  Offline --> Online: mounted and identity matches
  Online --> Offline: unmounted, or another volume took its path
  Online --> Unresponsive: I/O times out
  Unresponsive --> Online: I/O answers again
  Unresponsive --> Offline: unmounted
  Online --> NoAccess: macOS refuses access
  NoAccess --> Online: access granted
```

Only the volume's state changes when it comes and goes; **no photo row is
written** for it. A photo's own stored state is only what a scan saw:
present, or missing. What the UI shows is derived:

| Volume | Photo as last scanned | Shown as |
|---|---|---|
| Online | Present | Online |
| Online | Missing | **Missing** |
| Offline, unresponsive or no access | Either | **Offline** (a missing photo keeps a small ⚠ in its hover hint) |

This is what makes "never drop rows because a volume is offline" hold by
construction: going offline writes nothing to photos, folders or edits.

### Detecting mounts and unmounts on macOS

| Option | For | Against |
|---|---|---|
| **`NSWorkspace` notifications** (did mount, will unmount, did unmount, did rename volume; did wake) | Simple, covers local disks and SMB shares, delivered on the main thread with the volume's URL, already reachable through `objc2-app-kit` | Says nothing about a share that is still mounted but whose server has gone (the network dropped, the NAS slept) |
| DiskArbitration callbacks | Precise for disks (appear, disappear, description changed), can see unmount requests early | More plumbing; network shares are better served by the workspace notifications |
| Polling `getmntinfo` with no-wait | Cheap (no I/O to the volumes), catches anything the notifications missed | Latency of the poll period |
| FSEvents | Reports changes inside local and external volumes, and can replay changes since the app last ran | Does not report changes made by other machines on a network share; not a mount detector |

**Recommended:** the workspace notifications as the main signal, plus a
no-wait `getmntinfo` poll every 30 seconds and on wake from sleep, as a
safety net. Neither touches the volumes, so neither can block. On every
mount event a **volume monitor** thread describes the volume from the
mount table and DiskArbitration (no I/O to the disk), matches it against
the archive, and publishes the new state to the UI; `NSURL` resource
values are read only for volumes that matter (see below).

**Unresponsive shares.** A mounted share whose server is gone can make a
`stat` wait for tens of seconds. The monitor probes each online network
volume with a `stat` of its mount point on its own I/O thread, with a
3-second deadline, when the app becomes active, on wake, and before a
scan starts. A probe that misses the deadline makes the volume
*unresponsive*: the UI treats it as offline, its scans pause, and no
availability is written. The probe keeps retrying in the background, with
back-off.

**Never touch unrelated drives (#308).** A hung external disk can hold
any `stat`, `NSURL` read or listing of it in an uninterruptible kernel
wait. So the monitor first *describes* each mount without any I/O to it:
the mount table (`getfsstat(MNT_NOWAIT)`) and what DiskArbitration
already holds about the disk (its file-system UUID and name), which is
enough to recognise registered disks and shares. Only volumes that matter
are then identified fully (the `NSURL` remount URL, for shares) and
probed: ones holding registered folders or resembling a registered
volume that is not mounted, Import's source and destination, and paths
the user chose. A disk the archive does not use is never asked. Import
tells cards from disks the same way, from what DiskArbitration says
(removable media, or an SD slot), without looking for `DCIM` on every
disk. The answers are kept per mount (its path and kernel file-system
ID) for the session. Asking the system about a disk never waits behind a
stuck read of it, so a stuck registered disk is still recognised: it is
*not responding*, never offline or a new volume.

**One probe per stuck volume.** A probe that misses its deadline leaves
its thread behind and marks the volume *not responding*; no further
thread is started on that volume, by the monitor, Import or anything
else, until the stuck call returns, the volume is unmounted or mounted
again, or the user asks again after it answered. Reopening the last
folder at launch asks the same way, briefly: if the folder's disk does
not answer, the Library opens on All Photos and says the folder is on a
disk that is not responding. The back-off retries
cost nothing while it is stuck. Quit does not wait for such a thread: it
closes the windows and the archive promptly. A thread stuck in the
kernel cannot be killed by the app; at most one per volume is left, and
the process exits around it.

**FSEvents** is a later step (see [Phasing](#phasing)): for local and
external volumes it can tell the app which registered folders changed
while it was closed, so they are rescanned instead of the whole volume.
It is not used for shares, because changes made by the NAS itself or by
rsync from another machine do not appear in it.

### Permissions

The app is not sandboxed, so no security-scoped bookmarks are needed. It
is, however, subject to macOS's privacy controls (Files and Folders:
Network Volumes, Removable Volumes, and the Desktop, Documents and
Downloads folders). The first access shows the system's prompt. If the
user declined, reads fail with "operation not permitted". The rules:

- A permission error is **never** read as "missing". The volume (or the
  folder, for Desktop and Documents) goes to the *no access* state, with
  the hint "Photo Workflow Lab needs access to network volumes: System
  Settings ▸ Privacy & Security ▸ Files and Folders".
- A scan that could not list a folder for any reason (permission, I/O
  error, timeout) does not count that folder as walked: nothing under it
  becomes missing. Today, "a completed scan" is per root. It becomes per
  folder, so one unreadable subfolder does not block missing-detection in
  the rest.

Should the app ever be sandboxed, each registered folder would need a
stored security-scoped bookmark. The schema below leaves room for one, but
it is not part of this proposal.

## What each view does with offline and missing photos

| View or action | Online | Offline (volume away) | Missing (volume here, file gone) |
|---|---|---|---|
| Grid tile | Normal | Greyed, ⦸ badge, cached thumbnail (developed if it was) | ⚠ badge, cached thumbnail |
| Culling, ratings, labels | Yes | **Yes** | Yes |
| Info panel, Edit Metadata, keywords, collections (#228) | Yes | **Yes** | Yes |
| Loupe, Compare, Survey | Rendered from the original | **The offline preview** if the volume's [preview policy](#the-preview-policy) made one, with an "Original offline" chip, zoom up to its size; otherwise the thumbnail with **"Thumbnail only · original offline"** (see [How an offline photo is shown](#how-an-offline-photo-is-shown)) | The same, with "Original missing" and **Locate…** |
| Develop | Edit | **Read-only**: shows the offline preview (or the thumbnail) with "The original is on 'photo on nas', which is not connected. Connect it to edit." and **Connect**; sliders disabled (decision 1) | Read-only: "The original is missing" with **Locate…** |
| Photo ▸ Paste, Sync, Apply Preset, Reset (Library) | Yes | **Yes**: settings are archive data. The tile gets a small ↻ badge until a developed thumbnail can be rendered; parts of a preset that must be read from the original are skipped and reported | Yes, as offline |
| Copy Settings from the photo | Yes | Yes (from the archive) | Yes |
| Export | Yes | **Skipped and reported**: the dialog says "40 photos will be skipped: the original is offline (photo on nas)" with **Connect**; a volume lost mid-export reports those photos as offline, not as failures | Skipped: "original missing" |
| Lightroom reference (O) | Yes | Yes, if extracted (it lives in this app's cache) | Yes |
| Developed thumbnail rendering | Yes | Waits for the volume | Waits for a relink |
| Indexing, re-reading metadata | Yes | Waits | Waits |

**Develop offline: why read-only.** The options were: read-only from the
cached preview (decided); editing against the cached JPEG preview
(rejected: a display-referred 8-bit image has no raw headroom, so edits
made on it would not match the real render, and every thumbnail and
export would surprise); or a stored scene-referred proxy per photo that
the develop pipeline can run on (a later, opt-in step per folder or
collection, extending the Available Offline mark, sized and measured
first). The
Library's settings operations already cover "apply my look to these
offline photos" without a proxy.

## Missing photos and relinking

### When a photo is missing

A photo becomes **missing** only when a scan that listed its folder
completely, on an online volume with the expected identity, did not find
it. Nothing else makes a photo missing: not an offline or unresponsive
volume, not a permission error, not a cancelled scan. A **missing folder**
is a registered folder whose directory is gone from a volume that is
online.

Missing photos keep everything. They show in their folder with ⚠, in
**Missing Photos** in the sidebar's ARCHIVE section, and in the status
line ("412 missing").

### Find Missing Folder… and Locate…

From a missing folder's (or a folder with missing photos') context menu,
**Find Missing Folder…** opens `NSOpenPanel`. For a single photo,
**Locate…** in the Info panel, the Loupe's chip and Develop's notice does
the same for that photo. The app then builds a **relink plan** on a
background thread:

1. For each missing photo under the folder, the expected new path is the
   chosen folder plus the photo's path relative to the missing folder.
2. If no file is there, the app looks for the file name anywhere under the
   chosen folder (a reorganised tree), and keeps it only if exactly one
   candidate matches the checks below.
3. **Checks**, cheapest first: the size must match; then the content
   fingerprint (two 64 KiB reads); then, once read, the capture time. A
   file that fails a check is listed as "differs" and is not relinked.
4. Photos already relinked, or present, are left alone.

The plan is shown before anything changes:

```text
┌ Relink "Rome" ──────────────────────────────────────────────────┐
│ From  This Mac ▸ Pictures ▸ 2024 ▸ Rome         (missing)        │
│ To    photo on nas ▸ 2024 ▸ Rome                                 │
│                                                                  │
│   412  found: same name, size, content and capture time          │
│     0  found by name in a subfolder                              │
│     3  not found               DSCF1801.RAF, DSCF1802.RAF, …     │
│     1  differs (size)          DSCF1830.RAF                      │
│                                                                  │
│ Edits, ratings, keywords, collections and cached previews move  │
│ with the photos. Nothing on disk is changed.                     │
│                                        [Cancel]  [Relink 412]    │
└──────────────────────────────────────────────────────────────────┘
```

**Relink** is one archive transaction: the photos' folder rows (and any
subfolders) are pointed at their new volume and relative path, each
relinked photo records its new file identity (size, modification time,
change token) with its verified fingerprint, and it becomes online. No
re-index is needed, because the content is the same; the metadata, the
thumbnail and the developed thumbnail stay valid (their cache keys hold
the photo id and the fingerprint, not the path). If the new place is not
inside a registered folder, the chosen folder becomes a registered folder
on its volume.

### What moves with a relinked photo

Everything keyed by the photo id moves without being copied:

| Data | Keyed by | After a relink |
|---|---|---|
| Develop settings and history | photo id | Unchanged |
| Culling, review time | photo row | Unchanged |
| Metadata, details, descriptive edits | photo id | Unchanged |
| Lightroom links and the reference preview | photo id | Unchanged (the link still records Lightroom's old path) |
| Collections and keywords (#228) | photo id | Unchanged |
| Thumbnails, developed thumbnails, previews | photo id + fingerprint | Found under the same keys |
| File identity (size, mtime, change token) | photo row | Replaced by the new file's |
| Folder | folder id | The new folder |

When a photo was **also** registered at the new place before the relink
(the NAS folder was scanned first, so the moved files got new rows), the
relink **merges** them: the old row, which carries the work, takes the new
path, and the new row is deleted if it carries no work of its own (never
culled, no settings, no metadata edits, no collections, no keywords
beyond the file's). If both rows carry work, the pair is listed as a
**conflict** in the plan, and is not merged automatically: the plan
offers "Keep the older photo's work" or "Leave both".

### Detecting moves automatically

Thomas's workflow should not need Find Missing Folder at all when the
destination is registered (for example, the whole share is a registered
folder). Two events can reveal a move, in either order:

```mermaid
flowchart TD
  A["A scan registers new files<br/>(the NAS folder)"] --> C{"Missing photos with the<br/>same name and size?"}
  B["A scan finds photos missing<br/>(the trashed local folder)"] --> D{"Online photos with the same<br/>name and size, and no work of their own?"}
  C -->|"yes"| E["Compare content fingerprint<br/>(computed by indexing anyway),<br/>then capture time"]
  D -->|"yes"| E
  E -->|"all match"| F["Record a move candidate,<br/>grouped by old and new folder"]
  F --> G["Banner on the missing folder:<br/>Moved to … ? Review…"]
  G --> H["Relink plan (as above)"]
```

- The lookup uses a new index on `(file_name, byte_size)`, so it costs one
  indexed query per batch, not a scan of the archive.
- Candidates are **grouped by folder pair**, so a moved folder is one
  proposal, not 412.
- A candidate needs name, size and fingerprint to match. The capture time
  must also match once the new file is indexed.
- Proposals are stored (`move_candidates`), so they survive a restart, and
  a dismissed proposal is not proposed again.
- **Proposals are never applied silently** (decision 3): a banner on the
  missing folder and a line in the status bar offer **Review…**, which
  opens the relink plan. The review is one click when everything matched.
- Two copies that are both present (rsync done, nothing trashed yet) are
  duplicates, not a move: nothing is proposed. Finding duplicates is a
  separate, later feature.

### Thomas's workflow, step by step

| He does | The app does |
|---|---|
| rsync `~/Pictures/2024/Rome` (or a selection) to the share | Nothing yet; if the share's folder is registered and shown, its next scan registers the new files as new photos |
| Moves the local folder (or files) to the Trash | The next scan of `~/Pictures/2024` (when he shows it, or when a later FSEvents step notices) marks the files missing |
| Opens the app | Matching name, size, fingerprint and capture time; one proposal "Rome moved to photo on nas ▸ 2024 ▸ Rome" |
| Clicks Review…, then Relink 412 | One transaction; Rome is now under the NAS with all its work; the duplicate new rows are merged away |
| (Or, if the share's folder is not registered) Find Missing Folder… → picks the NAS folder | The same plan and relink, and the NAS folder becomes registered |

### Removing photos from the archive

Nothing removes a photo from the archive automatically, whether it is
offline or missing. Photos that Thomas deleted on purpose can be removed
explicitly: **Remove from Archive…** on a photo selection, a folder, a
volume, or on Missing Photos. It never touches files. The confirmation
says what is lost ("412 photos with develop settings on 37, keywords on
200, and in 3 collections") and the removal is one Library step that Cmd-Z
can undo for the session (the step holds the removed rows). Rows are
deleted for good when the app quits, after the undo stack is gone.

## Later: Move to…

Once relinking has proved itself, an in-app **Move to…** (on a folder or a
selection) replaces rsync, trash and relink with one operation that
follows the failure-safe transfer rules in
[library-and-catalog.md](../library-and-catalog.md#failure-safe-transfers):

1. **Plan**: the destination folder, free space, files and total size.
2. **Copy** each file to a temporary name in the destination, with
   progress, at a bounded number of concurrent writes for a network
   volume.
3. **Verify** each copy by reading it back in full and comparing a full
   SHA-256 with the source's (stronger than the head-and-tail
   fingerprint, which is enough to *recognise* a file but not to prove a
   copy).
4. **Rename** each verified copy into place.
5. **Relink** in one archive transaction, as above.
6. **Trash** the source files (`NSFileManager`'s trash call; the Trash
   keeps a last way back).

A journal table records each file's stage, so a move interrupted by a
quit, a full disk or the share going away resumes or rolls back cleanly
on the next launch. A move is not a Cmd-Z step (files moved), but its
summary offers **Move Back…**, which is another move. This is a separate
step after the rest of this proposal, as #227 says.

## Lightroom import of folders and volumes

Today the import matches each image under its Lightroom root folder (or a
replacement chosen in the dry run), finds it on disk or among this
archive's photos, and skips images found nowhere as missing. With volumes:

- **Lightroom's roots become registered folders.** Each root folder with
  importable images becomes a registered folder on its volume, so the
  sidebar's tree matches Lightroom's. Its volume is found from the path:
  an existing volume whose mount path is a prefix, or a new volume of
  unknown kind named after the `/Volumes/<name>` component. Lightroom's
  root folder table records an absolute path and a display name; no
  volume identifier was found in the columns studied so far. Step 5
  re-checked a copy of Thomas's Lightroom catalog (read-only, by SQLite
  introspection) and found none. `AgLibraryRootFolder` has only ids,
  `absolutePath`, `name` and `relativePathFromCatalog`. The
  `AgLibrary_volumeInfo` entry of `Adobe_variablesTable` has a name,
  sizes and an offline flag per mount path. So the volume monitor binds
  the identity when the volume first mounts.
- **Offline shares import as offline.** When a root's folder is not
  found and its path is on a volume that is not mounted (no
  `/Volumes/<name>`, or one with another identity), its images are not
  "missing": the dry run lists the root as "photo on nas: not connected;
  48,772 photos will be imported as offline", and the import creates
  their rows with no file identity, under an offline volume. When the
  share is mounted later, the first scan indexes them and keeps their ids
  and imported work. Images under a root whose volume *is* mounted but
  which are not on disk are missing, as today, and are skipped unless
  remapped.
- **Thumbnails from Lightroom's previews.** Photos imported as offline
  have no thumbnail of our own. After the import, a background task
  extracts a 512 px thumbnail (origin `lightroom`, which `preview_cache`
  already allows) and the reference preview from `Previews.lrdata` for
  them, visible photos first. The grid therefore shows the NAS photos
  while the NAS is away. When the share mounts, the indexer replaces the
  thumbnail with one from the RAW's embedded preview, as for any photo.
- **Remapping stays.** The dry run's Choose… per root (#212) still points
  a root at a new place. With volumes it can also point a root at a
  volume that is not connected ("This root is on photo on nas"), so
  photos import offline under the right volume.
- **Already imported archives.** Photos imported before this step are
  already rows with paths. The volume migration gives them volumes like
  every other photo. Re-running the import adds Lightroom's roots as
  registered folders; its links make it idempotent.

## Data model and archive schema

### Paths relative to their volume

Today, `photos.source_path`, `folders.path` and `library_roots.path` are
absolute and unique. That ties a photo's identity to a mount path, which
breaks when a share mounts under another name or another volume takes its
name. Two ways to fix it:

| Option | For | Against |
|---|---|---|
| **Store each folder as (volume, path relative to the volume); a photo as (folder, file name); keep the absolute path only as a derived, non-unique column** | A remount is one row (the volume's mount path); a relinked folder is a few folder rows, not every photo; two volumes can share a mount path without a clash | Rebuilds `photos` and `folders` once; path lookups must say which volume |
| Keep absolute unique paths, and rewrite every path under a volume when it remounts elsewhere | Least code churn | A remount or relink rewrites every photo row; a volume mounting at an offline volume's old path clashes with the unique constraint |

**Recommended: relative to the volume.** `source_path` stays as a
derived column, maintained in the same transactions (remount, relink), so
the code that looks photos up by path (`EditCatalog::photo_for_source`,
the Lightroom dry run's `photo_states`) keeps working, scoped to online
volumes.

### Library v7

The next `library` component version (v7, if it lands before #228's;
otherwise the one after) adds:

```sql
CREATE TABLE volumes (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,            -- this archive's own stable id
    kind TEXT NOT NULL CHECK (kind IN ('system', 'internal', 'external', 'network', 'unknown')),
    name TEXT NOT NULL,                   -- as last seen (or from the path)
    label TEXT,                           -- the user's own name for it
    fs_type TEXT,                         -- apfs, hfs, exfat, msdos, smbfs, ...
    volume_uuid TEXT,                     -- file-system UUID (disks)
    share_url TEXT,                       -- normalised smb://host/share (shares)
    aliases_json TEXT NOT NULL DEFAULT '[]',   -- confirmed other UUIDs or hosts
    refused_json TEXT NOT NULL DEFAULT '[]',   -- "keep separate" answers
    mount_path TEXT NOT NULL,             -- where its folders start now, or last did
    state TEXT NOT NULL DEFAULT 'offline'
        CHECK (state IN ('online', 'offline', 'unresponsive', 'no-access')),
    last_online_unix_ms INTEGER,
    preview_policy TEXT NOT NULL DEFAULT 'selected'
        CHECK (preview_policy IN ('none', 'viewed', 'selected', 'all')),
    preview_rules_json TEXT NOT NULL DEFAULT '{"picked":true}',
    added_unix_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX volumes_fs_uuid ON volumes(volume_uuid) WHERE volume_uuid IS NOT NULL;
CREATE UNIQUE INDEX volumes_share ON volumes(share_url) WHERE share_url IS NOT NULL;

-- library_roots: the registered folders.
ALTER TABLE library_roots ADD COLUMN volume_id INTEGER REFERENCES volumes(id);
ALTER TABLE library_roots ADD COLUMN relative_path TEXT;   -- from the volume's mount path
ALTER TABLE library_roots ADD COLUMN bookmark BLOB;        -- reserved, unused (sandboxing)

-- folders, rebuilt: unique per volume, not per absolute path.
CREATE TABLE folders (
    id INTEGER PRIMARY KEY,
    volume_id INTEGER NOT NULL REFERENCES volumes(id),
    relative_path TEXT NOT NULL,          -- '' for the volume's top
    path TEXT NOT NULL,                   -- derived: mount_path + relative_path
    missing_unix_ms INTEGER,              -- the directory was gone from an online volume
    offline TEXT CHECK (offline IN ('pin', 'exclude')),  -- NULL: as its parent, then the volume
    UNIQUE (volume_id, relative_path)
);
CREATE INDEX folders_path ON folders(path);

-- photos, rebuilt (as library v1 did): unique per folder and name, and
-- availability records only what a scan saw.
--   source_path TEXT NOT NULL            -- derived, no longer UNIQUE, indexed
--   availability TEXT NOT NULL CHECK (availability IN ('online', 'missing'))
--   missing_unix_ms INTEGER
--   UNIQUE (folder_id, file_name)
CREATE INDEX photos_source ON photos(source_path);
CREATE INDEX photos_move ON photos(file_name, byte_size);

-- scans: per folder subtree, and a clearer outcome name.
ALTER TABLE scans ADD COLUMN folder_id INTEGER REFERENCES folders(id);
--   outcome: 'completed', 'cancelled', 'failed', 'volume-offline', 'partial'

-- preview_cache: where each image lives and when it was last shown, for
-- the durable store and the budget.
ALTER TABLE preview_cache ADD COLUMN store TEXT NOT NULL DEFAULT 'cache'
    CHECK (store IN ('cache', 'durable'));
ALTER TABLE preview_cache ADD COLUMN last_shown_unix_ms INTEGER;
ALTER TABLE preview_cache ADD COLUMN stale INTEGER NOT NULL DEFAULT 0;
CREATE INDEX preview_cache_eviction ON preview_cache(store, kind, last_shown_unix_ms);

CREATE TABLE move_candidates (
    missing_photo_id TEXT NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
    found_photo_id TEXT REFERENCES photos(id) ON DELETE CASCADE,  -- NULL: a file not yet registered
    found_path TEXT NOT NULL,
    matched TEXT NOT NULL,                -- 'name,size,fingerprint,capture'
    detected_unix_ms INTEGER NOT NULL,
    dismissed_unix_ms INTEGER,
    PRIMARY KEY (missing_photo_id, found_path)
) WITHOUT ROWID;
```

The SQL is a sketch of the shape, not the final migration. `LibraryPhoto`
gains a derived `Availability::{Online, Offline, Missing}` (from the
photo's stored state and its volume's state, joined in the row query) and
its volume id. `PhotoFilter::availability` keeps working with the three
values, and gains *available offline* and *thumbnail only*.

Whether a preview is pinned is not stored: it is derived when the budget
is enforced, from the volume's policy and rules, the folders' and
collections' `offline` marks, and the photos' culling. The preview
columns (`preview_policy`, `preview_rules_json`, `folders.offline`, the
`preview_cache` additions) arrive with step 3; if step 1's version has
shipped by then, they are a small version of their own.

### Migration

Forward-only, in one immediate transaction after the usual `VACUUM INTO`
backup, and **without touching any volume** (a stat of a dead share could
block the migration):

1. **Volumes from paths.** Every distinct `/Volumes/<name>` prefix among
   roots, folders and photos becomes a volume of kind `unknown`, named
   `<name>`, mount path `/Volumes/<name>`. Everything else is on "This
   Mac" (kind `system`, mount path `/`). No identity is known yet.
2. **Folders and roots** get their volume and relative path from their
   absolute path; `folders` is rebuilt with the new uniqueness.
3. **Photos** are rebuilt (create, copy, drop, rename, then the foreign
   key check, as `library` v1 did), keeping every id. A photo that is
   offline today becomes:
   - `missing`, if a *completed* scan of its root ran after the scan that
     last saw it (it was really not found);
   - `online` otherwise (it was offline only because its root was
     unreachable; its volume's state now carries that).
4. Volume states start as `offline`. On launch, the volume monitor sees
   what is mounted, binds identities (a volume of kind `unknown` with a
   matching mount path is probed with the content probe and, if it
   passes, gets its UUID or share URL without a question, since there
   was never another identity), and sets states. Network, external and
   unknown volumes get the *Selected* preview policy with *Picked* on
   (decision 2); This Mac has no policy (its originals are always there).
5. Moving existing thumbnails of photos on network and external volumes
   from the purgeable cache into the durable store is a file operation,
   so it is not part of the migration: a background task does it after
   launch, and until then the cache is read as before.

No original is read by the migration, no row is deleted, and every id, setting, history
entry and cache key is unchanged.

## Scanning, slow shares and responsiveness

### Scan scheduling

`IndexService` scans one root at a time, and a new scan cancels the old
one. With many registered folders on several volumes it becomes a
**scheduler**:

- **Scopes.** A scan covers a folder subtree (a registered folder or any
  folder under it). Showing a folder queues a scan of that folder first;
  others wait.
- **Per volume.** At most one walk per volume runs at a time, so a local
  disk and the NAS scan in parallel without two walks thrashing the same
  disk or share. Indexing work (fingerprints, embedded previews) shares
  the existing worker pool, with a per-volume limit (two concurrent reads
  on a network volume, to start; measured in step 2).
- **No full rescan at launch.** The archive is shown at once. The current
  source's folder is checked in the background, as today. When a volume
  comes online, its registered folders are synchronised in the background
  at low priority (decision 4), shown by the spinner on its row, and
  interrupted at once by anything the user asks for.
- **Cancelling** a scan keeps today's rule: it writes no availability.

### Slow shares

| Concern | Rule |
|---|---|
| UI thread | No file-system call on a registered volume, ever. Today Open Folder canonicalises the chosen path on the UI thread (`library/mod.rs`); that moves to the volume monitor's thread. The grid, sidebar, filter and counts read only the archive and the local cache |
| Directory listing | On macOS, list with `getattrlistbulk`, which returns names, types, sizes and times for many entries per call, instead of a `stat` per file. Over SMB this turns a round trip per file into a round trip per batch. To be measured against `read_dir` + `metadata` on Thomas's share in step 2 |
| Unchanged files | Cost one listing entry (size, modification time and change token compared in the archive), as today's one `stat` |
| New files | Read only what indexing needs: the fingerprint's two 64 KiB reads, the metadata and the embedded preview |
| Timeouts | Every volume read runs with a deadline on a per-volume I/O thread; a missed deadline makes the volume unresponsive and pauses its work, rather than hanging a worker indefinitely |
| Opening a NAS photo | The cached preview shows at once (see below); the RAW is read on the preview worker as today. For a 50 MB RAF, about half a second on gigabit Ethernet, longer over Wi-Fi |

### Budgets

Targets for the implementation steps to measure, on Thomas's machines and
share (and on a synthetic archive of 100,000 photos in 5,000 folders):

| Operation | Budget |
|---|---|
| Sidebar first paint with counts, 100,000 photos | under 100 ms (one grouped count query per section, cached and updated incrementally) |
| Switching to a 1,000-photo folder | under 100 ms to first thumbnails (as opening a folder today) |
| Switching to All Photos (100,000) | first screen under 300 ms; the rest streamed |
| Volume unmount → greyed in the UI | under 1 s after the notification |
| A dead share | never blocks a frame; unresponsive within 3 s of a probe |
| Remount at another path | one transaction rewriting the derived paths, under 2 s for 100,000 photos, off the UI thread |
| Move detection per registered batch | one indexed query, under 5 ms |
| Relinking 1,000 photos | plan (fingerprints over SMB) a few seconds, shown with progress; the commit under 200 ms |

## Previews for offline photos

Today the cache holds 512 px thumbnails (embedded and developed) in
`~/Library/Caches/Photo Workflow Lab`, the developed ones trimmed to
512 MiB, and Lightroom references at up to 2560 px. The Loupe, Compare,
Survey and Develop read the original (the stand-in is the RAW's embedded
preview, read from the file, bounded to 2048 px). Offline browsing needs
images that do not depend on the original, kept where the system will not
throw them away. Thomas has more than 100,000 photos on the NAS (2.8 TB
with some videos), so which photos get a large preview, and when, is a
**setting per volume, with overrides per folder and per collection**
(decision 2).

The defaults below are a **trial** (decisions 13 to 18): Thomas would like
previews for every photo, but is not yet sure the disk and the background
work are worth it, so the first version starts small and makes changing
course cheap. The [cost table](#cost-for-100000-photos-on-the-nas) is
what that decision rests on, so Offline Previews… shows the same figures,
for his own volumes, beside each choice; and
[Changing the policy](#changing-the-policy) explains why switching a
volume to *All*, or back, loses nothing.

### Two tiers

| Tier | What | Size each | For whom | Kept |
|---|---|---|---|---|
| **Thumbnail** | 512 px JPEG (embedded, or developed when the photo has edits) | about 50 KB (median 47 KB measured on the current cache) | **Every** photo on a network or external volume | Always, in the durable store (about 5 GB per 100,000 photos; a trial, see [reversing it](#where-it-is-stored)) |
| **Offline preview** | 2048 px JPEG, quality 85 (the stand-in's size), embedded or developed | about 0.8 MB (measured from Fujifilm embedded previews: 0.6 to 1.1 MB for 1920 px sources, more for 4000 px ones) | Per the volume's **preview policy** | Pinned previews always; the others within a disk budget, least recently shown first |

Photos on This Mac need neither tier durably: their originals are always
there, so their previews stay in the ordinary, purgeable cache.

### The preview policy

Each network or external volume has a policy, chosen in its Volume Info
sheet or in **Library ▸ Offline Previews…** (one sheet listing every
volume with its policy, its use of disk and the budget):

| Policy | Which photos get an offline preview | When it is made |
|---|---|---|
| **None** | None; thumbnails only | — |
| **As viewed** | Photos shown large (Loupe, Compare, Survey, Develop) | The moment they are shown: the stand-in has just been read and decoded for the screen, so saving it costs one JPEG encode and no extra network read |
| **Selected** (the trial default for network and external volumes) | As viewed, plus every photo that matches the volume's **rules**, plus folders and collections marked **Available Offline** | Viewed: as above. The rest in the background, at low priority, while the volume is online |
| **All** | Every photo on the volume | At index time for new photos (the indexer already decodes the embedded preview for the thumbnail, so this adds only an encode); a background pass for photos indexed before |

**Rules** for *Selected* (all optional, any of them qualifies a photo):

- **Picked** (on by default)
- **Rated at least** N stars (off by default; N = 3 when turned on)
- **Captured in the last** N months (off by default)
- **In a collection** (any collection, #228; off by default)

**Available Offline** on a folder (with its subfolders) or a collection
(#228) pins its photos whatever the volume's policy, including *None*.
**Not Offline** on a folder excludes it (an archive of scans, say). Both
are in the rows' context menus and show a small ⤓ on the row.

**Thumbnail grid scrolling does not make offline previews.** Scrolling
past 2,000 tiles would read 2,000 embedded previews from the NAS for
photos that were only glanced at; the grid's thumbnails cover that use.

**Pinned and unpinned.** A preview required by *All*, a rule or an
Available Offline mark is **pinned**: never evicted. Previews made only
because a photo was viewed are **unpinned** and share one **budget** for
the whole archive (default 20 GB; set in Offline Previews…), evicted least
recently shown first. When a photo stops qualifying (unpicked, a folder
unmarked) its preview becomes unpinned rather than deleted. Previews of a
photo whose volume is **offline** are never evicted, pinned or not:
evicting them is exactly the wrong moment. If pinned previews outgrow the
free disk space (less than 10 GB free, or the budget the user set for
pinned previews, if any), the background pass stops and the sheet says
why, instead of filling the disk.

### Changing the policy

A volume's policy, its rules and the budget are one click each in
**Library ▸ Offline Previews…**, and every change is **cheap and
non-destructive**: the policy only decides which previews should exist
and which are pinned, and a background pass brings the store in line.

- **Before the change**, the sheet shows what it will do for that volume:
  "Switching photo on nas to All: about 72 GB more on this Mac, about
  135 GB read from the NAS, about 25 minutes on Ethernet in the
  background."
- **Towards more** (None → Selected → All, a rule turned on, a folder
  marked Available Offline): the background pass makes the missing
  previews while the volume is online, at low priority, visible photos and
  the current source first, and stops at the free-disk guard. Previews
  that already exist are reused, not remade.
- **Towards less** (All → Selected, a rule turned off, a mark removed):
  previews no longer required become **unpinned**, not deleted. They join
  the viewed previews under the budget, and the eviction pass trims the
  least recently shown down to the budget in the background. While the
  volume is offline, nothing is evicted; the trim waits until it is back.
  **Free Space Now** in the sheet evicts at once instead.
- **Nothing else changes.** Photos, thumbnails, develop settings, metadata
  and the archive are untouched in both directions; no rescan or
  re-index is needed. Switching back and forth costs only the network
  reads for previews that had been evicted in between.
- **A pass in progress** follows the latest choice: switching back from
  *All* halfway through stops making previews and leaves the ones made as
  unpinned.

So Thomas can try *All* on the NAS for a month and go back to *Selected*
without losing anything but the disk space it used, and the space comes
back on its own.

### Developed previews

A photo with develop settings gets its offline
preview from a render, not from the embedded preview, so that offline it
looks as edited. Rendering needs the whole RAW (20 to 50 MB a file on
Thomas's cameras), so it is done only for photos that have settings,
under the same policy: when viewed (the render is already on screen),
or in the background for pinned ones. Changing settings online marks the
preview stale and re-renders it in the background; changing them offline
(Library paste or sync) marks it stale with the ↻ badge until the volume
is back.

### Cost for 100,000 photos on the NAS

Estimates from the measurements above, for the step to confirm on
Thomas's share: an embedded preview read of about 1.5 MB per photo, a
RAW of about 40 MB, gigabit Ethernet at about 100 MB/s, Wi-Fi at about
25 MB/s. "Network" is what is read from the NAS beyond what indexing
reads anyway.

| Policy | Local disk | Extra network reads | Time |
|---|---|---|---|
| None | 5 GB (thumbnails) | none | none |
| As viewed | 5 GB + 0.8 MB per photo viewed, capped by the budget (20 GB ≈ 25,000 photos) | none: what is viewed is read anyway | none noticeable |
| Selected, picks only (say 10%, 10,000 photos) | 5 GB + about 8 GB pinned + the viewed budget | about 15 GB, once | about 3 min on Ethernet, 10 min on Wi-Fi, in the background |
| Selected, picks and ★≥3 (say 25%) | 5 GB + about 20 GB pinned + the viewed budget | about 40 GB, once | about 7 min on Ethernet, 25 min on Wi-Fi |
| All | 5 GB + about 80 GB | none for new photos; about 150 GB for the pass over photos indexed before | the pass: about 25 min on Ethernet, 1 h 40 min on Wi-Fi |
| Developed previews, per 1,000 edited photos (any policy that pins them) | 0.8 GB | about 40 GB (the RAWs) | about 7 min on Ethernet, 30 min on Wi-Fi, plus about 0.5 s of rendering each |

The surprise is that time is not the problem: the embedded previews are
small, so even *All* is a background job of under an hour on Ethernet.
**Disk** is the cost: about 85 GB for *All* against about 13 GB plus the
viewed budget for the trial default. Thomas leans towards *All*; the trial
default pins only what he has picked and keeps what he looks at within a
budget, and switching is [cheap either way](#changing-the-policy). The numbers above use
the encoder's quality 85; the step measures the real sizes on his photos
and reports them in Offline Previews….

*Measured in step 3* on a disk image standing in for the share (30
Fujifilm RAFs, a heavily loaded laptop): 0.55 MB per embedded preview and
0.6 MB per developed one, so *All* is nearer 55 GB than 80 GB per
100,000 photos. Time is bound by the CPU rather than the network at the
pass's low priority: 0.15 to 0.6 s per embedded preview (resizing and
encoding dominate) and 2.75 s per developed one. Thomas's share:
`cargo run --release -p library-index --example offline_previews --
/Volumes/photo/<folder> [--edited N]`.

### Videos

The archive does not hold videos: the indexer registers only the RAW
formats the app opens (`raw_loader::formats`), and the Lightroom import counts
videos with the other skipped formats. Video files on the NAS are listed
by the folder walk (one directory entry each, which is cheap) and are
never read, previewed or counted, so the 2.8 TB of the share is not what
the policy works on: only the photos are. If the archive ever holds
videos, they get a thumbnail and one poster frame at preview size, never a
proxy of the video itself (decision 17).

### How an offline photo is shown

| What the store has | Grid tile | Loupe, Compare, Survey | Develop |
|---|---|---|---|
| An offline preview | Thumbnail, greyed, ⦸ | The preview, fit to the window; zoom up to 2048 px, then "Preview only: the original is offline" | The preview, read-only, as in [the offline table](#what-each-view-does-with-offline-and-missing-photos) |
| Only a thumbnail | Thumbnail, greyed, ⦸ and a **◌ "thumbnail only"** badge | The 512 px thumbnail fit to the window (so visibly soft), with the chip **"Thumbnail only · original offline"**; zoom is off | The thumbnail, read-only, with the same chip and Connect |
| Only a Lightroom reference (imported, never seen online) | Lightroom's thumbnail, greyed, ⦸ | Lightroom's preview, labelled **"Lightroom preview"** (it shows Lightroom's rendering, not this app's) | As above, labelled |
| Nothing (an offline import without Lightroom previews) | A grey tile with the file name, ⦸ ◌ | "No preview · original offline" | The same |

The filter bar's availability menu gains **Available offline** and
**Thumbnail only**, so Thomas can see what he can look at on the train
before he leaves, and Offline Previews… shows per volume "61,200 of
100,412 photos with an offline preview (49 GB)".

### Where it is stored

Thumbnails of photos on network and external volumes, and every offline
preview, live in a **durable preview store** beside the archive in
Application Support (`catalog.sqlite3.previews/`), with the cache's
sharding and atomic writes, because the system or a cleaning tool may
empty `~/Library/Caches`, and these are the only view of those photos
while their volume is away. The rest (This Mac's previews, developed
thumbnails of local photos) stays in the purgeable cache as today.
**Discard Offline Previews** per volume, folder or collection frees space
on demand (pinned ones come back in the background unless the policy is
changed too).

**Durable thumbnails are a trial** (decision 14). If they turn out not to
be worth their space (about 5 GB per 100,000 photos), a setting in
Offline Previews…, *Keep thumbnails of offline-capable volumes*, reverses
it in either of two ways, both without losing anything that cannot be
remade from the originals:

- **Move them back to the cache:** the thumbnails are moved from the
  durable store to `~/Library/Caches` (a rename on the same disk, quick),
  where they are purgeable as today's are. Offline photos keep showing
  them until the system purges the cache; after that they show the grey
  "No preview" tile until their volume is back.
- **Let them be evicted:** they stay in the store but join the unpinned
  previews under the budget, least recently shown first, so thumbnails of
  folders never looked at go first.

Either way, the thumbnails of photos whose volume is online are remade by
the indexer when needed, and turning the setting back on makes the
background pass restore them.

### Use when online

The stand-in loader reads the offline preview first, then the RAW's
embedded preview, so stepping through NAS photos is instant for photos
that have one, even online. The full render still reads the original.

## Commands and `ui.inspect`

New commands, registered like the others (`src/commands/library.rs`), so
menus, keys, the control channel and scripts share them:

| Command | Parameters | Does |
|---|---|---|
| `library.source` | `kind` (`all`, `quick`, `missing`, `volume`, `folder`, `collection`, `keyword`), `id`, `subfolders` | Show a source |
| `library.folder.add` | `path`, `show` | Add a registered folder (File ▸ Add Folder to Archive…; `library.open_folder` calls it with `show`) |
| `library.folder.sync` | `folder` | Rescan a folder subtree now |
| `library.folder.locate` | `folder` or `photos`, `to`, `apply` (false: return the plan) | Find Missing Folder… and Locate… |
| `library.folder.remove` | `folder`, `photos` | Remove from Archive (an undoable step) |
| `library.move.review` | `from`, `to` | The plan for a detected move |
| `library.move.dismiss` | `from`, `to` | Dismiss a proposal |
| `library.volume.connect` | `volume` | Ask macOS to mount a share |
| `library.volume.rename` | `volume`, `label` | The app's own name for a volume |
| `library.volume.identify` | `volume`, `accept` | Answer the content-probe question |
| `library.sidebar` | `shown`, `section`, `expanded` | Show, hide, open and close sections and rows |
| `library.previews.policy` | `volume`, `policy` (`none`, `viewed`, `selected`, `all`), `rules` | A volume's preview policy and rules |
| `library.previews.budget` | `bytes` | The budget for unpinned previews |
| `library.previews.offline` | `folder` or `collection`, `mark` (`pin`, `exclude`, `inherit`) | Available Offline, Not Offline |
| `library.previews.discard` | `volume`, `folder` or `collection` | Discard Offline Previews |

(`library.move` already names moving the grid selection, so detected
moves are `library.move.review`; the later file move is
`library.files.move_to`.)

`ui.inspect` gains, under `library`:

```json
{
  "source": { "kind": "folder", "id": 42, "label": "photo on nas ▸ 2024 ▸ Rome", "subfolders": true, "photos": 412 },
  "sidebar": { "shown": true, "width": 260, "sections": { "folders": true, "collections": true, "keywords": false } },
  "volumes": [
    { "id": 3, "name": "photo on nas", "kind": "network", "state": "offline",
      "mount_path": "/Volumes/photo", "share_url": "smb://nas/photo",
      "photos": 100412, "missing": 0, "last_online_ms": 1795330000000,
      "previews": { "policy": "selected", "rules": { "picked": true },
                    "offline_previews": 61200, "pinned": 10400, "bytes": 52600000000,
                    "queued": 0, "thumbnail_only": 39212 } }
  ],
  "preview_budget": { "bytes": 20000000000, "used": 16800000000 },
  "missing": 412,
  "move_candidates": [ { "from": "This Mac ▸ Pictures ▸ 2024 ▸ Rome", "to": "photo on nas ▸ 2024 ▸ Rome", "photos": 412 } ],
  "scans": [ { "volume": 3, "folder": "2024", "state": "walking", "discovered": 1200 } ]
}
```

and each tile's entry gets `availability` (`online`, `offline`,
`missing`), `volume` and `offline_view` (`preview`, `thumbnail`,
`lightroom`, `none`).

## Menus

The folder and volume actions are on the rows' context menus, and also in
a new **Library** menu between Photo and Settings, so they can be found
and the control channel's menu listing names them. #228 adds its
collection and keyword items to the same menu.

```text
File                          Library
  Import Photos…      ⇧⌘I       Show Library Sidebar          Tab (grid)
  …                             Include Subfolders
                                ──────────────
                                Synchronize Folder
                                Find Missing Folder…
                                Review Detected Moves…
                                Show Missing Photos
                                ──────────────
                                Connect Volume
                                Volume Info…
                                Offline Previews…
                                Available Offline
                                ──────────────
                                Remove from Archive…
                                ──────────────
                                (#228: New Collection…, Add Keywords…, …)
```

## Keys

Existing bindings this proposal must not disturb: in the grid Esc, C, N,
D, I, E, Space, Return, Shift-Tab, the arrows and the culling keys (P, X,
U, 0–9); in the Loupe Left, Right, Z, Space, F, D, C, N, Return, Esc, G,
Tab, I; in Develop R, Q, M, **L (Presets)**, W, Left, Right, Z, J, **O
(Lightroom reference)**, F, Y, \\, comma, period, C, E, Tab, Esc, G; in
the Masks tool L, E, K, I, H, O, X (and the tools take every key); the
menu keys Cmd-O, Shift-Cmd-E, Cmd-Z and its variants, Cmd-A, Cmd-[ and
Cmd-], Shift-Cmd-C, -V, -S, -N, -R, and Cmd-0, -1, -2.

| Key | Where | Does | Why it is free and Danish-safe |
|---|---|---|---|
| **Tab** | Grid | Show or hide the Library sidebar | Unbound in the grid (inside the search and keyword fields it still takes the first suggestion); it is "side panel" in the Loupe and Develop, so it means the same thing; no modifier |
| **Shift-Cmd-O** | Menu | Add Folder to Archive… (removed by #305, whose Import Photos… is Shift-Cmd-I) | No menu item uses it; Shift and Cmd only |
| Up, Down, Left, Right, Return, Esc | Sidebar (focused) | Move, close, open, show, return to the grid | Only while the sidebar has focus |

No key is proposed for Find Missing Folder, Relink or Connect: they are
occasional and live on the rows, the banner and the notices. #228 adds
its own keys (B, Cmd-K, Cmd-N).

## Undo

The Library's session undo stack (bounded to 100 steps, Cmd-Z in the
grid, Option-Cmd-Z anywhere) gains:

| Step | Holds | Undo |
|---|---|---|
| Relink N photos | Each photo's old and new folder, file identity and availability; merged rows | Points them back (they become missing again) and restores merged rows |
| Remove N photos from the archive | The removed rows and everything keyed by them | Restores them; rows are purged when the app quits |
| Add folder to archive | The new root | Removes it if nothing was edited since; otherwise not undoable (Remove from Archive instead) |

Volume identity answers, renames and Connect are settings, not steps.
**Move to…** (later) is journaled, not undone; its summary offers Move
Back….

## Clean room

Behaviour is described in our own words from Thomas's issue and general
knowledge of macOS and of photo organisers; no code, text or assets from
other applications. Lightroom's catalog is read as data, read-only and
immutable, as #212 does. What is still unknown about it (whether its root
folder records carry a volume identifier) is learnt by inspecting the
schema and rows of a **copy** of Thomas's Lightroom catalog with SQLite, never the
original, and only the facts needed to map data are written down.

## Testing

- **Archive:**
  - the v7 migration on archives with photos online, offline after a
    completed scan (→ missing) and offline after an unreachable root
    (→ online under an offline volume), on `/Volumes/<name>` and local
    paths; ids, settings, history, culling, edits, links and cache rows
    unchanged; no file-system access during the migration;
  - remounting at a new path rewrites derived paths only; two volumes
    sharing a mount path (one offline) do not clash;
  - a relink keeps the id and every keyed row; merging a work-free
    duplicate; refusing to merge two rows with work; undo restores all.
- **Volume identity:** normalising share URLs (user, port, case,
  percent-encoding); the content probe accepts the same share under a new
  host or mount path and refuses a different disk at the old path; aliases
  and refusals are remembered.
- **Scanning:**
  - an offline, unresponsive or no-access volume writes no availability;
  - a folder that cannot be listed makes nothing under it missing;
  - a completed scan of a folder subtree marks only that subtree;
  - per-volume scans run in parallel and the shown folder goes first;
  - a fake slow file system (a test double that sleeps) never blocks the
    UI thread (the `ui_check` harness asserts frame times while a scan of
    it runs).
- **Move detection:** name + size + fingerprint + capture time; either
  order of events; grouped proposals; dismissal remembered; duplicates
  that are both present are not proposed.
- **UI (`ui_check`):** the sidebar with volumes in each state, counts,
  badges, the tree's keyboard, Tab, sources and the header label; the
  relink sheet; offline tiles with and without an offline preview (the ◌
  badge), the Loupe from an offline preview, from a thumbnail ("Thumbnail
  only") and from a Lightroom preview, Develop's read-only notice; the
  Offline Previews sheet; export's skip report; the 13" layout with the sidebar
  shown.
- **Control demo:** unplug a test disk image (`hdiutil detach`) while
  showing its folder; reattach it under another name; trash a folder
  after copying it into another registered folder and relink.
- **Offline previews:** each policy and rule decides the right photos;
  viewing makes a preview without an extra read of the original; the
  budget evicts the least recently shown unpinned previews and never a
  pinned one or one whose volume is offline; unpicking unpins; folder and
  collection marks override the volume (pin under *None*, exclude under
  *All*); the low-disk guard stops the background pass; developed
  previews go stale and re-render; a purge of `~/Library/Caches` leaves
  every offline photo viewable.
- **Lightroom:** a synthetic catalog with a root on an unmounted
  `/Volumes/<name>` imports as offline under one volume, with thumbnails
  from its previews; the `.lrcat` and previews stay byte-identical.

## Phasing

Each step is one PR with its own tests, measurements and user-guide
update.

```mermaid
flowchart LR
  S1["Step 1: volumes, v7,<br/>offline vs missing"] --> S2["Step 2: Library sidebar,<br/>Folders, sources, scheduler"]
  S1 --> S3["Step 3: offline previews,<br/>views offline"]
  S2 --> S4["Step 4: missing photos,<br/>relink, move detection"]
  S2 --> S5["Step 5: Lightroom roots<br/>and offline import"]
  S3 --> S5
  S4 --> S6["Later: Move to…,<br/>FSEvents catch-up,<br/>offline editing"]
```

| Step | Scope | Visible result |
|---|---|---|
| 1. Volumes | `volumes` table and library v7 (folders and photos rebuilt, derived paths, offline vs missing); the volume monitor (`NSWorkspace` notifications, no-wait `getmntinfo` poll, wake, probes with deadlines); identity binding and the content-probe question; no-access handling; Open Folder's canonicalisation off the UI thread; `library.volume.*`; `ui.inspect` `volumes` | Unplugging the NAS greys its photos without writing a row; remounting under another name just works; a trashed photo says *missing*, not offline |
| 2. Sidebar and Folders | The Library sidebar shell (ARCHIVE and FOLDERS; COLLECTIONS and KEYWORDS arrive with #228), the tree, counts, sources and the header label, Library ▸ Include Subfolders, Tab, Add Folder to Archive…, the Library menu, nested registered folders; the scan scheduler (per-volume walks, scopes, background sync on mount); `getattrlistbulk` listing and the SMB measurement; `library.source`, `library.folder.*`, `library.sidebar` | Every registered folder, grouped by volume, one click away |
| 3. Offline previews | The durable store (all thumbnails of network and external photos, and offline previews); the `preview` kind (2048 px, embedded and developed); the per-volume policy and rules, the budget with least-recently-shown eviction and the low-disk guard, the background pass, Offline Previews…, Available Offline and Not Offline on folders (and on collections once #228 has them), `library.previews.*`; stand-ins from the store; the Loupe, Compare and Survey offline with the "thumbnail only" and "Lightroom preview" cases; the availability filter's new choices; Develop's read-only notice with Connect; the export dialog's skip report; ↻ badges for settings applied offline; measured sizes and times on Thomas's share | Browsing his picks on the train at full size, and every other photo as a thumbnail that says so |
| 4. Missing and relinking | Find Missing Folder… and Locate…, the relink plan and sheet, merging duplicates, `move_candidates` and the banner, Missing Photos, Remove from Archive…, undo steps | rsync, trash, one click |
| 5. Lightroom roots and offline import | Roots as registered folders on volumes, the dry run's "not connected" roots, offline rows, thumbnails from Lightroom's previews, re-checking a Lightroom catalog copy for volume ids (none found) | His Lightroom tree, NAS included, while the NAS is off |
| Later | Move to… with its journal; FSEvents catch-up for local volumes; offline editing from stored proxies; choosing several folders as one source; duplicates | Each its own issue |

Steps 1 to 5 have landed; only *Later* remains, each part as its own
issue. Steps 3 and 4 are independent once step 2 has landed. #228's
Collections section needs step 2's sidebar shell; if collections are
wanted first, the shell can land with #228's step 1 instead and FOLDERS
joins it later.


## Decisions

Thomas reviewed the first draft on 2026-11-22. He took the recommended
answer to every question except 2 (offline previews), which he
redirected: with more than 100,000 photos on the NAS (2.8 TB including
some videos), rendering a large preview for every one at index time is
too much up front, so it became a setting. On 2026-11-23 he answered the
follow-up questions 13 to 18 that the redirection raised, all as **trial
defaults** to revisit after real use; nothing in them is hard to change
later (see [Changing the policy](#changing-the-policy) and
[Where it is stored](#where-it-is-stored)).

1. **Develop on an offline photo.** *Decided:* read-only, showing the
   offline preview (or the thumbnail) with an explanation and Connect.
   The Library can still paste, sync and apply presets to offline photos.
   Editable offline proxies are a later, opt-in step.
2. **Previews for offline browsing.** *Thomas:* not all 100,000+ at index
   time; a setting for when and what to render, from "all" through "as
   shown" to something in between. *Now:* a **preview policy per network
   or external volume** (None, As viewed, Selected, All), rules for
   Selected (picked, rating, recent, in a collection), **Available
   Offline** and **Not Offline** marks on folders and collections, pinned
   previews kept, viewed ones within a budget evicted least recently
   shown first, and never anything of an offline volume. Thumbnails of
   every NAS photo are kept durably, and an offline photo without a
   preview shows its thumbnail with a "thumbnail only" badge. See
   [Previews for offline photos](#previews-for-offline-photos), with the
   cost of each choice for 100,000 photos.
3. **Relinking detected moves.** *Decided:* ask, with a banner and a
   one-click Review…; an automatic option can follow if the proposals
   prove always right.
4. **Syncing a volume when it comes online.** *Decided:* all its
   registered folders, in the background at low priority, interrupted by
   anything Thomas does, with a spinner on the volume. For 100,000 photos
   in a few thousand folders this is a listing of the share (minutes over
   SMB, measured in step 2), not a re-read of the files.
5. **Folders include subfolders.** *Decided:* yes, with counts that
   include them, and Library ▸ Include Subfolders to turn it off.
6. **The sidebar's key and place.** *Decided:* **Tab** in the grid, and
   the sidebar shows in the grid only.
7. **Open Folder and Add Folder.** *Decided:* keep **Open Folder…**
   (Cmd-O) and add **Add Folder to Archive…** (Shift-Cmd-O). *Superseded
   by #305:* both, and Open Recent, gave way to **Import Photos…**
   (Shift-Cmd-I).
8. **Removing photos.** *Decided:* only by an explicit **Remove from
   Archive…**, with a confirmation that says what is lost, undoable for
   the session.
9. **A share under another host name.** *Decided:* ask once when the
   content matches, and remember the answer.
10. **Move to….** *Decided:* a later step, after relinking.
11. **Lightroom photos on an offline share.** *Decided:* import them as
    offline, with thumbnails and references from Lightroom's previews.
12. **Thomas's setup.** *Confirmed:* the share is mounted by Finder
    (`smb://…`), reached over gigabit Ethernet at home, and Lightroom's
    root folders on it start with `/Volumes/<share>`. It holds more than
    100,000 photos (2.8 TB including some videos). Step 2 measures listing
    and reading on the share before choosing the per-volume limits.
13. **The default preview policy for network volumes.** *Thomas:* "I
    think I'd like to keep previews for all. But I'm still not sure we
    should render/retain/background pass for [all]. Can we try with this
    and then change if needed?" *Decided, provisionally:* *Selected* with
    only the **Picked** rule on, plus whatever is viewed, within a
    **20 GB** budget for viewed previews, and the background pass stops
    when less than 10 GB of the disk is free. For 100,000 NAS photos with
    one in ten picked, that is about 5 GB of thumbnails, 8 GB of pinned
    previews and up to 20 GB of viewed ones, and a one-off background read
    of about 15 GB (3 minutes on Ethernet). He leans towards *All* (about
    80 GB of previews, a 25-minute pass on Ethernet), so the
    [cost table](#cost-for-100000-photos-on-the-nas) stays prominent here
    and in Offline Previews…, and switching a volume to *All* or back is
    one click that loses nothing: the background pass catches up or the
    eviction pass trims ([Changing the policy](#changing-the-policy)).
    To revisit after a few weeks of real use, with the measured sizes.
14. **Durable thumbnails.** *Thomas:* "Not sure about this either, but
    let's try it." *Decided, provisionally:* the 512 px thumbnail of
    every photo on a network or external volume is kept in the durable
    store, outside `~/Library/Caches`, whatever the policy (about 5 GB per
    100,000 photos). Reversible by a setting that moves them back to the
    purgeable cache or lets them be evicted under the budget
    ([Where it is stored](#where-it-is-stored)).
15. **The offline preview's size.** *Decided (trial):* 2048 px at JPEG
    quality 85, about 0.8 MB, the size the Loupe shows before the full
    render today.
16. **Developed previews.** *Decided (trial):* for photos with develop
    settings, the offline preview is rendered with the settings: captured
    from the screen when viewed, and rendered in the background for pinned
    photos, which reads the whole RAW (about 40 MB, 7 minutes on Ethernet
    per 1,000 edited photos).
17. **Videos.** *Decided (trial):* videos stay out of the archive, so they
    are not previewed, counted or read. If the archive ever holds them, a
    thumbnail and one poster frame each, never a video proxy.
18. **Lightroom previews as a fallback.** *Decided (trial):* an offline
    photo with no offline preview of its own shows the Lightroom preview
    the import extracted, labelled "Lightroom preview", rather than the
    thumbnail.
