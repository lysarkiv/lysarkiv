### CRW ISO, process 16 (#288)

rawler gives a Canon CRW no EXIF, so its `CameraMetadata::iso` was `None`
and the spatial stage denoised every CRW as base ISO: chroma noise
reduction at its ISO 100 radius, Texture's noise gate and sharpening's
Masking at base ISO's noise and, from process 11, no automatic edge mask,
whatever the capture's ISO. Info already showed the CIFF ISO
(`crw::exposure`, `ShotInfo`'s `BaseISO` × `AutoISO`, ExifTool's
composite), but the develop did not use it, since that would change the
look of every edited CRW.

- **The ISO.** The decoder keeps the CIFF ISO apart, in
  `CameraMetadata::maker_note_iso`, set only when EXIF records no ISO
  (so only for CRWs); `iso` stays the EXIF value. `raw_loader::MakerNoteIso`
  decides whether it stands in: `Ignored` for process 15 and earlier,
  `Fallback` from process 16 (`ProcessVersion::denoises_by_maker_note_iso`).
- **Where it binds.** The choice rides in `DevelopOptions::maker_note_iso`
  (not a develop choice: the raw develop is unchanged) so a `MosaicSource`
  opened for a process sets its camera's `iso` before anything reads it.
  Both readers of the ISO, render-core's final renders and the preview
  session's spatial stage, take it from the source's metadata, so the
  viewport, thumbnails, offline previews and exports agree. A process
  change already reopens the source under a new `SourceId`, and
  `MosaicSource::develops_as` keeps a process 15 CRW source from serving a
  process 16 render or the reverse (`RenderError::SourceProcess`, tested);
  for a file with an EXIF ISO the choice changes nothing and is ignored.
- **The effect.** Only the spatial stage's ISO changes: chroma noise
  reduction widens 0.75 px a stop above ISO 100 (σ 1.75 px at ISO 200,
  the 4 px cap from ISO 1600), process 11's edge mask turns on
  (`0.015 · √(2^stops − 1)` stops), and the noise the spatial stage
  expects, `0.015 · 2^(stops/2)` stops, rises: Texture's gate (#172) then
  passes less of a high-ISO CRW's fine band, and a Masking the user set
  holds sharpening off more of its flat areas. A CRW at ISO 100 or with no
  `ShotInfo` ISO renders process 15's bytes exactly, as does every other
  file. Measured on full-size default renders, flat areas: the CC0 10D
  CRW at ISO 200 loses 22 % of its 9×9 chroma noise and keeps its
  luminance; four of Thomas's 10D CRWs lose 21 % (ISO 200), 32–43 % (ISO
  800) and 62 % (ISO 1600) of it, with the sharpened luminance noise down
  12–16 % at ISO 800 and 23 % at ISO 1600; the corpus's ISO 100 CRW is
  byte-identical. The wider chroma kernel costs what it costs any camera
  at that ISO: a full 6 MP render took 0.40 s at ISO 200 and 0.5–0.6 s at
  ISO 800–1600, against 0.3 s before (M2, release).
- **Look stability.** The 10D CRW's develop pin (`0xdf1f_a24b_00b0_9dbb`)
  is unchanged; edited CRWs keep their process until **Update to Current
  Process**.
