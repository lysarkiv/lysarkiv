### Roots and offline photos

Lightroom's root folders become folders of this catalog: after the
import they are listed under **FOLDERS** in the Library sidebar, each
under its volume, so the tree matches Lightroom's. A root on
`/Volumes/<name>` that this catalog does not know yet adds a volume of
that name.

Photos on a volume that is not connected are imported as **offline**: they
are in the catalog with their culling, metadata, keywords and collections,
and they show in the grid with the **OFFLINE** badge. Their thumbnails come
from Lightroom's own previews: after the import, a background task takes
a 512 px thumbnail of each from the catalog's `… Previews.lrdata`, the
photos on screen first, and for the photos the volume's offline-preview
policy keeps (by default the picked ones; see *Offline previews*) also
Lightroom's larger preview, for the Loupe. A photo Lightroom has no
preview of shows **No preview**. Nothing is written to Lightroom's files.

When the disk or share is connected, the first scan finds the photos where
Lightroom said they are: they keep everything imported, and get
thumbnails of their own from the RAW files in place of Lightroom's.

Importing a catalog again is safe: photos already imported are linked
again rather than added twice, and a catalog imported before roots became
folders gains its roots under **FOLDERS**.
