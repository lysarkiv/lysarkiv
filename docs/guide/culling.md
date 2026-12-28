## Culling

Culling works from the keyboard in the grid (on the selection), the
Loupe and Develop (on the open photo), and Compare and Survey (on the
active photo). The keys are also in the **Photo** menu.

| Key | Action |
|---|---|
| **P** | Toggle Pick |
| **X** | Toggle Reject |
| **U** | Unflag |
| **0**–**5** | Star rating (0 clears it) |
| **6**, **7**, **8**, **9** | Toggle the red, yellow, green or blue colour label |
| **Shift-P**, **Shift-X**, **Shift-U** | Flag and move to the next photo |

- **P**, **X** and the colour label keys toggle: on photos that all have
  that flag or label already, they clear it (the undo step and the message
  say **Unflag** or **Clear Label**). On a selection where only some have
  it, they set it on all. Star ratings do not toggle; **0** clears them.
  In Compare, **Return** always picks.
- With **Photo ▸ Auto Advance** or Caps Lock on, the next photo follows
  every culling key, including one that clears a flag.
- Badges show on the grid and filmstrip tiles and at the bottom left of
  the Loupe; in Develop a short message says what the key did. Rejected
  photos are dimmed in the grid.
- Culling is saved in the archive at once. **Cmd-Z** in the grid,
  Compare or the Loupe (and **Photo ▸ Undo Archive Step**, Option-Cmd-Z,
  anywhere) undoes the last culling change or multi-photo settings paste;
  Option-Shift-Cmd-Z redoes it. That undo lasts for the session and is
  separate from each photo's develop history.

### Deleting rejected photos

**Photo ▸ Delete Rejected Photos…** (**Cmd-Backspace**) acts on every
rejected photo of the folder, collection or other source the grid shows,
including those the filter hides (the dialog says how many are hidden),
as in Lightroom. **Photo ▸ Remove Photo…** (**Delete** or **Backspace** in
the grid and the Loupe; **Remove N Photos…** with several selected)
acts on the selection. With a collection shown, **Delete** still only takes
photos out of the collection; use the menu item to remove them.

The dialog shows a scrollable thumbnail grid, with hidden rejects marked.
Each tile lists related XMP sidecars or paired JPEGs, and says if the
original is offline or cannot be moved. Click **Included** on a tile to
leave it out without changing its reject flag. Select a thumbnail and
press **Space** to see it larger; press **Space** again to go back.

- **Remove from Archive** (the default, **Return**): the photos leave the
  archive with their culling, edits, keywords, collection memberships and
  snapshots. The files stay on disk, and synchronising or opening the
  folder again does not bring them back.
- **Move to Trash**: each photo's original goes to the Trash with its XMP
  sidecars and paired JPEG, and the photo leaves the archive. On a writable
  share without a Mac Trash, Lysarkiv moves the files to
  `.lysarkiv-deleted/` on the same share instead. Files already held in
  `.pwl-deleted/` can still be restored. Neither move deletes files.
- **Delete Permanently…**: review the full list of files, including hidden
  rejects and companions, then confirm. There is no shortcut, and Undo
  cannot restore the files. A share might have its own recycle bin, but
  Lysarkiv cannot detect it or count on it.
- **Cancel** (**Esc**).

Offline, missing and read-only originals can only be removed from the
archive. Originals shared by more than one version cannot be moved or
deleted from this dialog. Photos that could not be moved stay in the
archive, and Lysarkiv offers to remove them from the archive instead (**Keep**
leaves them). A failed move never causes a permanent deletion. If a file
has changed since review or could not be deleted, the results list says
what was left and why.

**Remove from Archive** and **Move to Trash** are undoable (**Cmd-Z** in
the grid, or **Photo ▸ Undo Archive Step**). Undo restores the archive
entries and, for Move to Trash, puts the files back if it can. A file
already put back with Finder's **Put Back** counts as back. Lysarkiv reports
files that are gone or can't be restored without replacing something else.

The grid header shows the number and size of files this archive has
on record as held on shares. **Archive ▸ Empty Deleted Photos…** shows
those totals per share. Choose **Put Back** to restore them, even after restarting
Lysarkiv. Choose **Empty…** and then confirm to permanently delete the files
held on connected, writable shares. Lysarkiv never empties the holding folder
automatically. If Lysarkiv finds that a held file is already back at its
original path, it restores the archive entry instead of removing it.

If Lysarkiv stopped in the middle of moving files to the holding folder, it
puts them back when it starts again or when you open Deleted Photos. A file
that can't go back (for example, another file now has its name) stays in
Deleted Photos, and the list says why.
