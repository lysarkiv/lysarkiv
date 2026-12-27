### Roots and offline photos

Lightroom's root folders become folders of this archive: after the
import they are listed under **FOLDERS** in the Archive sidebar, each
under its volume, so the tree matches Lightroom's. A root on
`/Volumes/<name>` that this archive does not know yet adds a volume of
that name.

Photos on a volume that is not connected are imported as **offline**: they
are in the archive with their culling, metadata, keywords and collections,
and they show in the grid with the **OFFLINE** badge. Their thumbnails come
from Lightroom's own previews: after the import, a background task takes
a 512 px thumbnail of each from the Lightroom catalog's `… Previews.lrdata`, the
photos on screen first, then the next screen in the direction you scroll,
and the rest slowly so the computer stays quiet. For the photos the volume's offline-preview
policy keeps (by default the picked ones; see *Offline previews*) also
Lightroom's larger preview, for the Loupe. A photo Lightroom has no
preview of shows **No preview**. Nothing is written to Lightroom's files.

The photos you are looking at get their thumbnails at once. The rest are
made slowly, at low priority, so the computer stays quiet; with many
thousands of offline photos this can take hours. While it works, the
header says so, for example *Making thumbnails from Lightroom previews:
1,240 of 105,000*, and the text goes away when it is done.

When the disk or share is connected, the first scan finds the photos where
Lightroom said they are: they keep everything imported, and get
thumbnails of their own from the RAW files in place of Lightroom's.

Importing a Lightroom catalog again is safe: photos already imported are linked
again rather than added twice, and a catalog imported before roots became
folders gains its roots under **FOLDERS**.
