### DNG rendering, process 14 (#284)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

Apple ProRAW records how Apple renders it: a `ProfileGainTableMap` (a
local tone map, DNG 1.6, or `ProfileGainTableMap2` in IFD0, DNG 1.7) and
an embedded camera profile with a `ProfileToneCurve`. #279 developed the
linear frame without either, so ProRAWs came out flat and bright against
Apple's own preview.

- **Gain map** (`raw_loader::gain_map`). Written from the DNG
  specification and the DNG SDK's order of operations. Per pixel, a weight
  from its linear ProPhoto RGB (`MapInputWeights` over r, g, b, min, max)
  is scaled by `2^BaselineExposure`, then clamped to 0..1, then raised to
  the map's gamma; it picks a gain in the table, interpolated over the table and
  bilinearly over the grid at the pixel's centre relative to the active
  area. It applies after the lens vignetting gain and before the baseline,
  in the whole-frame develop and regions (bit-identical, pinned) and binned
  levels (gain at the block's centre).
- **Baseline under a map.** The SDK's exposure ramp is linear. With #279's
  roll-off on top of the map, Thomas's 13 Pro files (BaselineExposure
  +2.3 to +4.5 EV) had their highlights compressed twice and sat low
  against Apple's preview; with a plain gain the 95th percentiles land
  within 0.03 of it on 8 of 9. Without a map the roll-off stays.
- **Embedded profile** (`camera_profiles::parse_dng`,
  `CameraMetadata::embedded_profile_stage`). Parsed from IFD0 like a DCP,
  interned once per content, and bound when the photo has no profile of
  its own; a chosen profile replaces it. Three-channel frames with a tone
  curve only. Its `BaselineExposureOffset` is not applied again (the
  file's baseline already includes it), and a profile with forward
  matrices is skipped when the file's `AnalogBalance` is not unity (the
  forward matrices assume the unbalanced camera space).
- **Reference.** Core Image's `CIRAWFilter` with local tone mapping on
  matches the embedded previews (correlation 0.98–0.999) and uses the map
  (a constant-1 map renders as local tone mapping off). With a constant-1
  map our base develop equals Core Image's on the iPhone 12 Pro. Against
  the embedded previews, at 1024 px, luminance cube-root correlation and
  mean ratio:

  | File | Process 13 | Process 14 |
  |---|---|---|
  | CC0 iPhone 12 Pro (corpus) | 0.950, +0.01 EV | 0.996, +0.01 EV |
  | Thomas's iPhone 13 Pro, 8 of 9 | 0.915–0.988, +0.30 to +0.66 EV | 0.993–0.998, −0.07 to +0.09 EV |
  | Thomas's iPhone 13 Pro, the 9th | 0.945, +0.22 EV | 0.980, −0.44 EV (Core Image: −0.45 EV) |

- **Not covered.** Under process 14 a JPEG XL-compressed ProRAW is
  decoded tone-mapped by rawler/jxl-oxide, so neither stage binds for it
  (`dng::jpeg_xl_compressed`): on the CC0 iPhone 15 Pro the map on top of
  that tone map rendered +1.29 EV, against −0.18 EV without it. Process
  15 decodes it scene-linear and lifts the exclusion (#290, below). Auto
  tone still measures through the base curve.
- **Profile choice (#293).** While the embedded profile can bind, the
  Profile menu starts "Embedded (<name>)", then "None", then the camera's
  profiles. Without a choice the embedded profile renders, and the menu
  and the collapsed summary show "Embedded (<name>)", so every existing
  edit renders as before (its stored settings and render key unchanged).
  Choosing *Embedded* stores `{"embedded":true}`: the same render, now
  pinned, so it survives a sync or preset onto another photo. *None*
  stores `{"embedded":false}`: Lysarkiv's own colour, without the embedded
  profile. It drops the profile only: the ProfileGainTableMap is Apple's
  local tone, not colour, and stays (a named profile keeps it too), so
  *None* under process 14 is not process 13's render. A named profile
  clears either. Without an embedded profile the menu's "None" still
  clears the choice, as before. `develop.profile.set` takes "embedded"
  and "none"; a null `name` clears the choice. `pwl --profile embedded`
  chooses it, and `--profile off` (or `none`) is now the explicit *None*.
  Develop settings schema 24 adds the field; older documents have none
  and render as before. Lightroom's "Embedded" profile imports as
  *Embedded*, approximated, since Lysarkiv renders one only for a LinearRaw
  DNG under process 14 and later.
- **Look stability.** Process 13's develop of the CC0 fixture is pinned
  unchanged; CFA files render the same bytes under 14. Existing edits
  keep their process until **Update to Current Process**.
