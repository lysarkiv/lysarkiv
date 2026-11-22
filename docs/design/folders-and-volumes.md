# Design proposal: folders, volumes, offline originals and relinking (#227)

**Status:** proposal, waiting for Thomas's review. Nothing here is
implemented. The questions are under
[Questions for Thomas](#questions-for-thomas); each has a recommended
answer, and the phasing assumes those answers until he says otherwise.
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
catalog knows photos by their absolute path, a moved file becomes a new
photo while the old one goes offline, and "offline" means both "the disk
is not there" and "the file is gone". This proposal makes the catalog
understand **volumes**, shows every catalogued folder in a **Library
sidebar**, separates **offline** (the volume is away) from **missing**
(the volume is here but the file is not), keeps everything usable from the
catalog and the preview cache while the NAS is away, and **relinks** moved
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
- [Data model and catalog schema](#data-model-and-catalog-schema)
- [Scanning, slow shares and responsiveness](#scanning-slow-shares-and-responsiveness)
- [Previews for offline photos](#previews-for-offline-photos)
- [Commands and `ui.inspect`](#commands-and-uiinspect)
- [Menus](#menus)
- [Keys](#keys)
- [Undo](#undo)
- [Clean room](#clean-room)
- [Testing](#testing)
- [Phasing](#phasing)
- [Questions for Thomas](#questions-for-thomas)

## What we build on

| Piece | Where | What this proposal uses it for |
|---|---|---|
| Catalog `library` v6 | `crates/catalog-sqlite` (`schema.rs`, `library.rs`) | `library_roots` (opened folders, also the recent list), `folders` (one row per directory path), `photos` (UUID id, `source_path` unique, `folder_id`, file identity, `fingerprint`, `availability` online/offline), `scans` (per root, outcome `completed`/`cancelled`/`failed`/`root-offline`) |
| Photo ids are UUIDs | `Library::register` | Ids are not derived from paths, so a relink that keeps the id keeps everything keyed by it: `develop_state` and its history, culling, `photo_descriptive_edits`, `lightroom_links`, `preview_cache`, and #228's collections and keywords |
| Content fingerprint | `library_index::discover::fingerprint`, `sha256-headtail-v1` | SHA-256 over the size and the first and last 64 KiB. Cheap enough for every file over SMB (two small reads), and already computed for every indexed file. "Meant for later move detection" in the catalog docs |
| Cache keys | `thumbnail.rs`, `developed.rs` | Thumbnails and developed thumbnails are keyed by photo id + source fingerprint (+ settings), **not by path**, so a relinked photo with the same content finds its cached images unchanged |
| Offline rules | `Library::finish_scan` | Only a completed scan changes availability; a cancelled or failed one never hides photos; an unreachable root marks its photos offline. Offline photos keep metadata, thumbnail, culling and edits. Nothing deletes a row today |
| `IndexService` | `crates/library-index/src/service.rs` | Background walk, batched registering, a bounded worker pool, visible-first priority, generations so stale events are dropped. One scan at a time; a new scan cancels the old one |
| Library view | `apps/desktop/src/library/`, `ui/library.slint` | Virtualised grid, the filter bar (kept per folder for the session), the photo sequence that Develop, the Loupe, Compare, Survey and the filmstrip follow, the Info panel on the right (I), tile states including OFFLINE |
| Export | `apps/desktop/src/export.rs` | Already leaves out offline and unsupported photos and says why |
| Lightroom import | `crates/lightroom-import` (`catalog.rs`, `plan.rs`) | Lightroom's root folders (`absolutePath`, `name`), per-root remapping in the dry run (#212), `Found::Catalog` for photos this catalog already knows offline, pending rows for matched photos not yet seen, and reference previews read from `Previews.lrdata` beside the `.lrcat` |
| Native macOS calls | `objc2`, `objc2-app-kit`, `objc2-foundation` (already dependencies) | `NSOpenPanel` today; `NSWorkspace` volume notifications and `NSURL` volume resource keys in this proposal |
| Splitter | `ui/layout.slint` | The resizable pane edge the sidebar uses |

## Goals

1. **Every catalogued folder in one place**, grouped by volume, with
   counts, without opening folders one at a time.
2. **The NAS can be away.** Its photos stay in the catalog, greyed, with
   their thumbnails and previews; culling, metadata, keywords and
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
   catalogued volume runs on the UI thread.
7. **Lightroom's folder tree comes along**, and photos on a share that is
   offline during the import arrive offline, not missing.

Not goals here: multiple catalogs open at once, and transfers between
catalogs (both remain the policy in
[library-and-catalog.md](../library-and-catalog.md)); writing XMP sidecars
(#171); watching sidecars.

## User stories

- *The folder tree.* Thomas opens the app. The sidebar lists "This Mac"
  with his Pictures folders, "Samsung T7" with an archive, and "photo on
  nas" with fifteen years of shoots. He clicks 2024 ▸ Rome and sees its
  photos, including those in subfolders.
- *The NAS is off.* He is on the train. "photo on nas" is greyed with an
  offline badge. He still browses 2019 at full-window size from cached
  previews, gives five photos a red label and adds keywords. Develop says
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
- *Locating by hand.* The share was not catalogued, or he renamed the
  folder on the way. He right-clicks the missing folder, chooses Find
  Missing Folder…, picks the new folder, sees the same review, and
  relinks.
- *A different mount name.* The share mounts as `/Volumes/photo-1` because
  something else took `/Volumes/photo`. The catalog recognises the share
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
│ CATALOG                    │                                  │           │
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
| All Photos | Every photo in the catalog | CATALOG |
| Quick Collection | #228's default target collection | CATALOG |
| Missing Photos | Every missing photo (shown only while there are any) | CATALOG |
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
  folders.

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
- **Live counts.** Counts come from the catalog (see
  [Performance](#scanning-slow-shares-and-responsiveness)) and update in
  place as scans register photos, relinks move them and #228 changes
  memberships.

## Folders and volumes in the sidebar

### Volume rows

Each volume that holds a catalogued folder is a top-level row under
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
all its catalogued folders now), **Rename…**, **Volume Info…** (kind,
file system, identity, mount path, last seen, aliases), and **Remove from
Catalog…** (see [Removing photos from the catalog](#removing-photos-from-the-catalog)).

### Folder rows

Under each volume, the **catalogued folders** (today's library roots) are
the top level, shown by their path on the volume ("Pictures",
"Archive 2019", or "Users/tk/Pictures" in the hover hint). Below them, the
tree holds every folder with photos, and the folders between them.
Folders without supported photos anywhere below are not shown.

Folder badges and actions:

| State | Badge | Actions |
|---|---|---|
| Normal | none | Show in Finder, Synchronize Folder, Include Subfolders, Add Folder Inside… (catalog a subfolder of a not-yet-catalogued area), Remove from Catalog… |
| Some photos missing | ⚠ "23 missing" | Find Missing Photos… (Locate), Review Move… when a likely move was detected |
| The folder itself is gone | ⚠ name greyed, "missing folder" | Find Missing Folder…, Review Move… |
| On an offline volume | greyed | Connect (for its volume), Show Cached Only |

**Adding folders.** **File ▸ Add Folder to Catalog…** (Shift-Cmd-O) picks
a folder in `NSOpenPanel`, adds it as a catalogued folder on its volume
and scans it in the background, without changing the source.
**File ▸ Open Folder…** (Cmd-O) keeps its meaning: add the folder if
needed, and show it. A folder inside an existing catalogued folder is
already catalogued and is simply shown. A folder that contains catalogued
folders becomes their parent: the existing ones become ordinary folders
under it, keeping their photos.

## Volumes

### Identity

A catalogued folder belongs to a **volume**, and the catalog remembers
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
`/Volumes/photo-1`, the catalog moves the volume's mount path; every
folder and photo path under it follows, because paths are stored relative
to their volume (see [Data model](#data-model-and-catalog-schema)).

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
│ content. 47,772 photos in this catalog are on "photo on nas".│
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
mount event a **volume monitor** thread resolves the volume's identity
from its `NSURL` resource values and `statfs`, matches it against the
catalog, and publishes the new state to the UI.

**Unresponsive shares.** A mounted share whose server is gone can make a
`stat` wait for tens of seconds. The monitor probes each online network
volume with a `stat` of its mount point on its own I/O thread, with a
3-second deadline, when the app becomes active, on wake, and before a
scan starts. A probe that misses the deadline makes the volume
*unresponsive*: the UI treats it as offline, its scans pause, and no
availability is written. The probe keeps retrying in the background, with
back-off.

**FSEvents** is a later step (see [Phasing](#phasing)): for local and
external volumes it can tell the app which catalogued folders changed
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

Should the app ever be sandboxed, each catalogued folder would need a
stored security-scoped bookmark. The schema below leaves room for one, but
it is not part of this proposal.

## What each view does with offline and missing photos

| View or action | Online | Offline (volume away) | Missing (volume here, file gone) |
|---|---|---|---|
| Grid tile | Normal | Greyed, ⦸ badge, cached thumbnail (developed if it was) | ⚠ badge, cached thumbnail |
| Culling, ratings, labels | Yes | **Yes** | Yes |
| Info panel, Edit Metadata, keywords, collections (#228) | Yes | **Yes** | Yes |
| Loupe, Compare, Survey | Rendered from the original | **Cached preview**, with an "Original offline" chip; zoom up to the preview's size | Cached preview, "Original missing" chip with **Locate…** |
| Develop | Edit | **Read-only**: shows the cached preview with "The original is on 'photo on nas', which is not connected. Connect it to edit." and **Connect**; sliders disabled (see question 1) | Read-only: "The original is missing" with **Locate…** |
| Settings ▸ Paste, Sync, Apply Preset, Reset (Library) | Yes | **Yes**: settings are catalog data. The tile gets a small ↻ badge until a developed thumbnail can be rendered; parts of a preset that must be read from the original are skipped and reported | Yes, as offline |
| Copy Settings from the photo | Yes | Yes (from the catalog) | Yes |
| Export | Yes | **Skipped and reported**: the dialog says "40 photos will be skipped: the original is offline (photo on nas)" with **Connect**; a volume lost mid-export reports those photos as offline, not as failures | Skipped: "original missing" |
| Lightroom reference (O) | Yes | Yes, if extracted (it lives in this app's cache) | Yes |
| Developed thumbnail rendering | Yes | Waits for the volume | Waits for a relink |
| Indexing, re-reading metadata | Yes | Waits | Waits |

**Develop offline: why read-only.** The options were: read-only from the
cached preview (recommended); editing against the cached JPEG preview
(rejected: a display-referred 8-bit image has no raw headroom, so edits
made on it would not match the real render, and every thumbnail and
export would surprise); or a stored scene-referred proxy per photo that
the develop pipeline can run on (a later, opt-in step, "Make Available
Offline" per folder or collection, sized and measured first). The
Library's settings operations already cover "apply my look to these
offline photos" without a proxy.

## Missing photos and relinking

### When a photo is missing

A photo becomes **missing** only when a scan that listed its folder
completely, on an online volume with the expected identity, did not find
it. Nothing else makes a photo missing: not an offline or unresponsive
volume, not a permission error, not a cancelled scan. A **missing folder**
is a catalogued folder whose directory is gone from a volume that is
online.

Missing photos keep everything. They show in their folder with ⚠, in
**Missing Photos** in the sidebar's CATALOG section, and in the status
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

**Relink** is one catalog transaction: the photos' folder rows (and any
subfolders) are pointed at their new volume and relative path, each
relinked photo records its new file identity (size, modification time,
change token) with its verified fingerprint, and it becomes online. No
re-index is needed, because the content is the same; the metadata, the
thumbnail and the developed thumbnail stay valid (their cache keys hold
the photo id and the fingerprint, not the path). If the new place is not
inside a catalogued folder, the chosen folder becomes a catalogued folder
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
destination is catalogued (for example, the whole share is a catalogued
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
  indexed query per batch, not a scan of the catalog.
- Candidates are **grouped by folder pair**, so a moved folder is one
  proposal, not 412.
- A candidate needs name, size and fingerprint to match. The capture time
  must also match once the new file is indexed.
- Proposals are stored (`move_candidates`), so they survive a restart, and
  a dismissed proposal is not proposed again.
- **Proposals are never applied silently** (question 3): a banner on the
  missing folder and a line in the status bar offer **Review…**, which
  opens the relink plan. The review is one click when everything matched.
- Two copies that are both present (rsync done, nothing trashed yet) are
  duplicates, not a move: nothing is proposed. Finding duplicates is a
  separate, later feature.

### Thomas's workflow, step by step

| He does | The app does |
|---|---|
| rsync `~/Pictures/2024/Rome` (or a selection) to the share | Nothing yet; if the share's folder is catalogued and shown, its next scan registers the new files as new photos |
| Moves the local folder (or files) to the Trash | The next scan of `~/Pictures/2024` (when he shows it, or when a later FSEvents step notices) marks the files missing |
| Opens the app | Matching name, size, fingerprint and capture time; one proposal "Rome moved to photo on nas ▸ 2024 ▸ Rome" |
| Clicks Review…, then Relink 412 | One transaction; Rome is now under the NAS with all its work; the duplicate new rows are merged away |
| (Or, if the share's folder is not catalogued) Find Missing Folder… → picks the NAS folder | The same plan and relink, and the NAS folder becomes catalogued |

### Removing photos from the catalog

Nothing removes a photo from the catalog automatically, whether it is
offline or missing. Photos that Thomas deleted on purpose can be removed
explicitly: **Remove from Catalog…** on a photo selection, a folder, a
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
5. **Relink** in one catalog transaction, as above.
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
catalog's photos, and skips images found nowhere as missing. With volumes:

- **Lightroom's roots become catalogued folders.** Each root folder with
  importable images becomes a catalogued folder on its volume, so the
  sidebar's tree matches Lightroom's. Its volume is found from the path:
  an existing volume whose mount path is a prefix, or a new volume of
  unknown kind named after the `/Volumes/<name>` component. Lightroom's
  root folder table records an absolute path and a display name; no
  volume identifier was found in the columns studied so far. Step 5
  re-checks a copy of Thomas's catalog for one (read-only, by SQLite
  introspection, as the rest of the schema was learnt). If one exists,
  it seeds the volume's identity.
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
- **Already imported catalogs.** Photos imported before this step are
  already rows with paths. The volume migration gives them volumes like
  every other photo. Re-running the import adds Lightroom's roots as
  catalogued folders; its links make it idempotent.

## Data model and catalog schema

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
    uuid TEXT NOT NULL UNIQUE,            -- this catalog's own stable id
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
    added_unix_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX volumes_fs_uuid ON volumes(volume_uuid) WHERE volume_uuid IS NOT NULL;
CREATE UNIQUE INDEX volumes_share ON volumes(share_url) WHERE share_url IS NOT NULL;

-- library_roots: the catalogued folders.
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
values.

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
   was never another identity), and sets states.

No original is read, no row is deleted, and every id, setting, history
entry and cache key is unchanged.

## Scanning, slow shares and responsiveness

### Scan scheduling

`IndexService` scans one root at a time, and a new scan cancels the old
one. With many catalogued folders on several volumes it becomes a
**scheduler**:

- **Scopes.** A scan covers a folder subtree (a catalogued folder or any
  folder under it). Showing a folder queues a scan of that folder first;
  others wait.
- **Per volume.** At most one walk per volume runs at a time, so a local
  disk and the NAS scan in parallel without two walks thrashing the same
  disk or share. Indexing work (fingerprints, embedded previews) shares
  the existing worker pool, with a per-volume limit (two concurrent reads
  on a network volume, to start; measured in step 2).
- **No full rescan at launch.** The catalog is shown at once. The current
  source's folder is checked in the background, as today. When a volume
  comes online, its catalogued folders are synchronised in the background
  at low priority (question 4), shown by the spinner on its row, and
  interrupted at once by anything the user asks for.
- **Cancelling** a scan keeps today's rule: it writes no availability.

### Slow shares

| Concern | Rule |
|---|---|
| UI thread | No file-system call on a catalogued volume, ever. Today Open Folder canonicalises the chosen path on the UI thread (`library/mod.rs`); that moves to the volume monitor's thread. The grid, sidebar, filter and counts read only the catalog and the local cache |
| Directory listing | On macOS, list with `getattrlistbulk`, which returns names, types, sizes and times for many entries per call, instead of a `stat` per file. Over SMB this turns a round trip per file into a round trip per batch. To be measured against `read_dir` + `metadata` on Thomas's share in step 2 |
| Unchanged files | Cost one listing entry (size, modification time and change token compared in the catalog), as today's one `stat` |
| New files | Read only what indexing needs: the fingerprint's two 64 KiB reads, the metadata and the embedded preview |
| Timeouts | Every volume read runs with a deadline on a per-volume I/O thread; a missed deadline makes the volume unresponsive and pauses its work, rather than hanging a worker indefinitely |
| Opening a NAS photo | The cached preview shows at once (see below); the RAW is read on the preview worker as today. For a 50 MB RAF, about half a second on gigabit Ethernet, longer over Wi-Fi |

### Budgets

Targets for the implementation steps to measure, on Thomas's machines and
share (and on a synthetic catalog of 100,000 photos in 5,000 folders):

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
preview, read from the file). Offline browsing therefore needs:

- **A preview kind.** The `preview` kind that `preview_cache` already
  reserves: a 2048 px JPEG (the stand-in's size, `STANDIN_LONG_EDGE`),
  made by the indexer from the embedded preview it already decodes for the
  thumbnail, and a developed one rendered in the background like developed
  thumbnails when the photo has edits.
- **Which photos get one** (question 2). Recommended: every photo on a
  network or external volume, at index time, because those are the ones
  that go offline and are slow to read; photos on This Mac only lazily,
  when viewed. At about 0.5 MB each, 50,000 NAS photos need about 25 GB.
- **Where.** Previews and thumbnails of photos on volumes that can go
  offline are the only view of those photos while away, and the system or
  a cleaning tool may empty `~/Library/Caches`. Recommended: keep them in
  a **durable preview store** beside the catalog in Application Support
  (`catalog.sqlite3.previews/`), with the same sharding and atomic writes;
  never trim previews of a photo whose volume is offline; show the store's
  size in the Volume Info sheet with "Discard previews of this volume".
- **Use.** The stand-in loader reads the cached preview first, then the
  RAW's embedded preview, so stepping through NAS photos is fast even
  online. Offline, the Loupe, Compare and Survey show the preview at up to
  its size (zooming past it says "Preview only: the original is offline").

## Commands and `ui.inspect`

New commands, registered like the others (`src/commands/library.rs`), so
menus, keys, the control channel and scripts share them:

| Command | Parameters | Does |
|---|---|---|
| `library.source` | `kind` (`all`, `quick`, `missing`, `volume`, `folder`, `collection`, `keyword`), `id`, `subfolders` | Show a source |
| `library.folder.add` | `path`, `show` | Add a catalogued folder (File ▸ Add Folder to Catalog…; `library.open_folder` calls it with `show`) |
| `library.folder.sync` | `folder` | Rescan a folder subtree now |
| `library.folder.locate` | `folder` or `photos`, `to`, `apply` (false: return the plan) | Find Missing Folder… and Locate… |
| `library.folder.remove` | `folder`, `photos` | Remove from Catalog (an undoable step) |
| `library.move.review` | `from`, `to` | The plan for a detected move |
| `library.move.dismiss` | `from`, `to` | Dismiss a proposal |
| `library.volume.connect` | `volume` | Ask macOS to mount a share |
| `library.volume.rename` | `volume`, `label` | The app's own name for a volume |
| `library.volume.identify` | `volume`, `accept` | Answer the content-probe question |
| `library.sidebar` | `shown`, `section`, `expanded` | Show, hide, open and close sections and rows |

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
      "photos": 47772, "missing": 0, "previews": 47012, "last_online_ms": 1795330000000 }
  ],
  "missing": 412,
  "move_candidates": [ { "from": "This Mac ▸ Pictures ▸ 2024 ▸ Rome", "to": "photo on nas ▸ 2024 ▸ Rome", "photos": 412 } ],
  "scans": [ { "volume": 3, "folder": "2024", "state": "walking", "discovered": 1200 } ]
}
```

and each tile's entry gets `availability` (`online`, `offline`,
`missing`) and `volume`.

## Menus

The folder and volume actions are on the rows' context menus, and also in
a new **Library** menu between Photo and Settings, so they can be found
and the control channel's menu listing names them. #228 adds its
collection and keyword items to the same menu.

```text
File                          Library
  Open Folder…        ⌘O        Show Library Sidebar          Tab (grid)
  Add Folder to Catalog… ⇧⌘O    Include Subfolders
  Open Recent ▸                 ──────────────
  …                             Synchronize Folder
                                Find Missing Folder…
                                Review Detected Moves…
                                Show Missing Photos
                                ──────────────
                                Connect Volume
                                Volume Info…
                                ──────────────
                                Remove from Catalog…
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
| **Shift-Cmd-O** | Menu | Add Folder to Catalog… | No menu item uses it; Shift and Cmd only |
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
| Remove N photos from the catalog | The removed rows and everything keyed by them | Restores them; rows are purged when the app quits |
| Add folder to catalog | The new root | Removes it if nothing was edited since; otherwise not undoable (Remove from Catalog instead) |

Volume identity answers, renames and Connect are settings, not steps.
**Move to…** (later) is journaled, not undone; its summary offers Move
Back….

## Clean room

Behaviour is described in our own words from Thomas's issue and general
knowledge of macOS and of photo organisers; no code, text or assets from
other applications. Lightroom's catalog is read as data, read-only and
immutable, as #212 does. What is still unknown about it (whether its root
folder records carry a volume identifier) is learnt by inspecting the
schema and rows of a **copy** of Thomas's catalog with SQLite, never the
original, and only the facts needed to map data are written down.

## Testing

- **Catalog:**
  - the v7 migration on catalogs with photos online, offline after a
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
  relink sheet; offline tiles, the Loupe from a cached preview, Develop's
  read-only notice; export's skip report; the 13" layout with the sidebar
  shown.
- **Control demo:** unplug a test disk image (`hdiutil detach`) while
  showing its folder; reattach it under another name; trash a folder
  after copying it into another catalogued folder and relink.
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
| 2. Sidebar and Folders | The Library sidebar shell (CATALOG and FOLDERS; COLLECTIONS and KEYWORDS arrive with #228), the tree, counts, sources and the header label, Library ▸ Include Subfolders, Tab, Add Folder to Catalog…, the Library menu, nested catalogued folders; the scan scheduler (per-volume walks, scopes, background sync on mount); `getattrlistbulk` listing and the SMB measurement; `library.source`, `library.folder.*`, `library.sidebar` | Every catalogued folder, grouped by volume, one click away |
| 3. Offline previews | The `preview` kind (2048 px, embedded and developed), the durable preview store, trimming rules, stand-ins from the cache; the Loupe, Compare and Survey offline; Develop's read-only notice with Connect; the export dialog's skip report; ↻ badges for settings applied offline | Browsing and culling the NAS on the train |
| 4. Missing and relinking | Find Missing Folder… and Locate…, the relink plan and sheet, merging duplicates, `move_candidates` and the banner, Missing Photos, Remove from Catalog…, undo steps | rsync, trash, one click |
| 5. Lightroom roots and offline import | Roots as catalogued folders on volumes, the dry run's "not connected" roots, offline rows, thumbnails from Lightroom's previews, re-checking a catalog copy for volume ids | His Lightroom tree, NAS included, while the NAS is off |
| Later | Move to… with its journal; FSEvents catch-up for local volumes; offline editing from stored proxies; choosing several folders as one source; duplicates | Each its own issue |

Steps 3 and 4 are independent once step 2 has landed. #228's
Collections section needs step 2's sidebar shell; if collections are
wanted first, the shell can land with #228's step 1 instead and FOLDERS
joins it later.

## Questions for Thomas

1. **Develop on an offline photo.** Should Develop show the cached preview
   read-only and explain that the original is needed (with Connect), or
   should offline editing be possible? *Recommended:* read-only now. The
   Library can still paste, sync and apply presets to offline photos.
   Editable offline proxies ("Make Available Offline") are a later,
   opt-in step if you miss them.
2. **Previews for offline browsing.** Make a 2048 px preview for every
   photo on the NAS and external disks when it is indexed, kept in a
   durable store beside the catalog (about 0.5 MB a photo; about 25 GB
   per 50,000 photos), and only on demand for photos on this Mac?
   *Recommended:* yes, without a size limit for offline-capable volumes,
   and with the size shown and a per-volume Discard. Tell us roughly how
   many photos are on the NAS, and how much local disk you would give
   this.
3. **Relinking detected moves.** When a missing folder's photos turn up
   elsewhere (same name, size, content fingerprint and capture time),
   should the app ask (a banner with Review…, one click) or relink by
   itself? *Recommended:* ask. An automatic option can follow if the
   proposals are always right in practice.
4. **Syncing a volume when it comes online.** Re-check all its catalogued
   folders in the background at low priority, or only the folders you
   look at? *Recommended:* in the background, throttled and interrupted
   by anything you do, with a spinner on the volume. It is what makes
   missing photos and moves show up without visiting each folder.
5. **Folders include subfolders.** Should clicking a folder show its
   subfolders' photos too, with counts that include them? *Recommended:*
   yes, with Library ▸ Include Subfolders to turn it off.
6. **The sidebar's key and place.** **Tab** in the grid shows or hides the
   sidebar, and the sidebar shows in the grid only (the Loupe, Develop,
   Compare and Survey keep the space for the photo and name the source in
   the filmstrip). *Recommended:* yes to both.
7. **Open Folder and Add Folder.** Keep **Open Folder…** (Cmd-O: add and
   show), and add **Add Folder to Catalog…** (Shift-Cmd-O: add and scan
   in the background without switching)? *Recommended:* yes.
8. **Removing photos.** Photos are only removed from the catalog by an
   explicit **Remove from Catalog…** (never because they are offline or
   missing), with a confirmation that says what is lost, undoable for the
   session. *Recommended:* yes.
9. **A share under another host name.** When a share matches a known one
   by its content but has another host (an IP address instead of
   `nas.local`, say), ask once and remember the answer? *Recommended:*
   yes. Matching silently by content risks merging two different NAS
   shares that hold copies of the same photos.
10. **Move to….** Build the in-app move (copy, full read-back
    verification, relink, Trash, with a resumable journal) as a later step
    after relinking? *Recommended:* yes, later. Relinking first, because
    it serves your current rsync habit and is the foundation of the move.
11. **Lightroom photos on an offline share.** Import them as offline,
    with thumbnails and references from Lightroom's previews, so the NAS
    part of the tree is browsable before the NAS is connected?
    *Recommended:* yes.
12. **Your setup.** We assume the NAS share is mounted by Finder (Connect
    to Server, `smb://…`), possibly at login, reached over gigabit
    Ethernet at home, and that Lightroom's root folders on it start with
    `/Volumes/<share>`. *Recommended:* confirm or correct; step 2 measures
    listing and reading on your share before choosing the per-volume
    limits.
