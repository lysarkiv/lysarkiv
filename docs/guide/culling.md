## Culling

Culling works from the keyboard in the Library (on the selection), the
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
- Culling is saved in the catalog at once. **Cmd-Z** in the Library,
  Compare or the Loupe (and **Photo ▸ Undo Library Step**, Option-Cmd-Z,
  anywhere) undoes the last culling change or multi-photo settings paste;
  Option-Shift-Cmd-Z redoes it. That undo lasts for the session and is
  separate from each photo's develop history.

### Deleting rejected photos

**Photo ▸ Delete Rejected Photos…** (**Cmd-Backspace**) acts on every
rejected photo of the folder, collection or other source the grid shows,
including those the filter hides (the dialog says how many are hidden),
as in Lightroom. **Photo ▸ Remove Photo…** (**Delete** or **Backspace** in
the Library grid and the Loupe; **Remove N Photos…** with several selected)
acts on the selection. With a collection shown, **Delete** still only takes
photos out of the collection; use the menu item to remove them.

The dialog names the photos and says what the catalog would lose. It
offers:

- **Remove from Catalog** (the default, **Return**): the photos leave the
  catalog with their culling, edits, keywords, collection memberships and
  snapshots. The files stay on disk, and synchronising or opening the
  folder again does not bring them back.
- **Move to Trash**: each photo's original goes to the Trash with its XMP
  sidecars and, for a RAW+JPEG pair, the JPEG, and the photo leaves the
  catalog. Nothing is ever deleted: empty the Trash yourself when you are
  sure.
- **Cancel** (**Esc**).

Offline or missing photos can only be removed from the catalog: when every
photo is, Move to Trash is not offered. A volume without a Trash (some
network shares, read-only media) cannot take the files either. Photos that
were not moved stay in the catalog, the status line says how many
were moved and why the rest were not, and a second dialog offers to remove
them from the catalog instead (**Keep** leaves them).

Either choice is one undo step (**Cmd-Z** in the Library, or **Photo ▸ Undo
Library Step**): it puts the photos back in the catalog with everything
they had and, after Move to Trash, moves their files back from the Trash.
A file you already put back with Finder's **Put Back** counts as back. With
many files, moving them (and an undo's moving back) runs in the background,
with progress in the status line; undo waits until it is done, and a
photo on its way to the Trash cannot be opened in Develop (the Loupe moves
on to the next photo). A flag or other change made while photos move to
the Trash is a step of its own: undo brings the photos back first, then
takes the change back. A photo
whose original is no longer in the Trash (or whose folder is gone, or whose
name is taken) stays out of the catalog, and the undo's status line says
so; a sidecar or JPEG that cannot come back is reported the same way. This is the one place the
app changes your files; originals are otherwise only read.
