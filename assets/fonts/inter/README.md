# Inter (#260, the app's font since #264)

Inter 4.1 by Rasmus Andersson and the Inter Project Authors, under the SIL
Open Font License 1.1 (OFL.txt). The desktop app embeds all six files
(`crates/desktop-ui/ui/app-window.slint` imports them; Slint compiles them into
the binary), and `cargo xtask bundle-mac` puts OFL.txt in the bundle as
`Contents/Resources/Licenses/Inter-OFL.txt`. The style lab (apps/style-lab)
uses them too.

## Provenance

- `Inter-Regular.ttf`, `Inter-Medium.ttf` and `Inter-SemiBold.ttf` are
  `extras/ttf/` from the release archive `Inter-4.1.zip`
  (https://github.com/rsms/inter/releases/tag/v4.1, sha256
  `9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e`).
  They are unchanged.
- `OFL.txt` is the archive's `LICENSE.txt`.

## Inter Num

`InterNum-*.ttf` are Inter with tabular figures built in. Slint 1.17 cannot
turn on OpenType features such as `tnum`, so these copies map the digits,
and the other characters Inter's `tnum` feature substitutes, straight to
their tabular glyphs in the `cmap`. The family is renamed "Inter Num" so it
cannot be mistaken for Inter. The OFL allows modified versions under another
name, and Inter declares no Reserved Font Name. The copies carry the same
licence.

The recipe, with fontTools 4.60 (`python3 freeze.py SRC DST`):

```python
import sys
from fontTools.ttLib import TTFont

src, dst = sys.argv[1], sys.argv[2]
font = TTFont(src)
gsub = font["GSUB"].table
tabular = {}
for record in gsub.FeatureList.FeatureRecord:
    if record.FeatureTag == "tnum":
        for index in record.Feature.LookupListIndex:
            lookup = gsub.LookupList.Lookup[index]
            for table in lookup.SubTable:
                if lookup.LookupType == 7:
                    table = table.ExtSubTable
                if hasattr(table, "mapping"):
                    tabular.update(table.mapping)
for cmap in font["cmap"].tables:
    for code, glyph in list(cmap.cmap.items()):
        if glyph in tabular:
            cmap.cmap[code] = tabular[glyph]
for record in font["name"].names:
    if record.nameID in (1, 4, 16, 21):
        record.string = str(record).replace("Inter", "Inter Num", 1)
    elif record.nameID in (3, 6, 20):
        record.string = str(record).replace("Inter", "InterNum", 1)
font.save(dst)
```
