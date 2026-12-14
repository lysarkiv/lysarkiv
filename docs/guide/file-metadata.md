# Keeping file metadata fresh

Folder scans also check existing `.xmp` sidecars. Adding, changing or removing
a sidecar updates the file's metadata, search and file-derived keywords.
Catalog edits and keywords you changed in the app still take priority. This
does not rebuild thumbnails or previews, and does not change originals.

The Info panel's File section shows the sidecar name and its last known
state: read, saved by this catalog, absent, or ignored because it is
unreadable, malformed or oversized. Position and altitude can come from
XMP, including a sidecar, as well as EXIF.

Import Photos has **Use ratings and colour labels from files**, checked by
default and remembered with the catalog's import choices. It applies only
when a photo is first indexed, and never replaces culling done in the app.
Photos that appear by browsing or rescanning a folder don't take marks from
their files. Adopted marks don't count as reviewed: the photo stays under
**Unreviewed** until you cull it here.
Only 1–5 stars are adopted; zero and reject (-1) are ignored. Standard Red,
Yellow, Green, Blue and Purple labels are recognised; custom names are not
guessed. Later sidecar changes are visible as file metadata but do not change
the catalog's stars or colour label.

Scans only read sidecars. To write them, use [Save to Sidecars](info-panel.md#saving-metadata-to-sidecars)
or turn on automatic saving for the catalog.
