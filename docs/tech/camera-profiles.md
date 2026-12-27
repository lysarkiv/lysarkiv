### Camera profiles (#254)

> Historical note: this page refers to the former `pwl` tool, removed in #503.

A camera profile is the colour rendering Lightroom and Camera Raw start
from: Adobe Standard, the camera-matching ones (Camera PROVIA/STANDARD …)
and third-party packs such as VSCO's. They are DNG camera profiles,
`.dcp` files (`crates/camera-profiles`). Since #368 Lysarkiv has its own
**profile store**, `Profiles/<camera>/<file>.dcp` in the per-user data
folder beside `Presets` and `LUTs` (`camera_profiles::ProfileStore`),
searched first, so it works without Lightroom or Camera Raw installed.
Adobe's folders (the user's and the system's Camera Raw profile folders
and Lightroom Classic's own,
`…/Adobe Lightroom Classic.app/Contents/Resources/CameraProfiles`) are
read in place only when **Settings › Profiles › Also read Adobe's
profile folders in place** is on (`profiles.adobe_folders`, off by
default); `LYSARKIV_CAMERA_PROFILE_DIRS` (colon-separated) replaces them (the
control demo and tests point it at synthetic profiles). Everything follows Adobe's
public DNG specification 1.7.1.0 (chapter 6, "Mapping Camera Color Space
to CIE XYZ Space", and the profile tags), clean room: no other raw
converter's or the DNG SDK's code.

**Reading.** `camera_profiles::parse` reads the file's IFD (TIFF layout
with the magic `0x4352`, "IIRC" or "MMCR"): UniqueCameraModel, ProfileName, CalibrationIlluminant1/2,
ColorMatrix1/2, ForwardMatrix1/2, ProfileHueSatMapDims/Data1/Data2/
Encoding, ProfileLookTableDims/Data/Encoding, ProfileToneCurve,
BaselineExposureOffset, DefaultBlackRender, ProfileEmbedPolicy and
ProfileCopyright, bounded (64 MB a file, a million entries a table, 8192
curve points) and validated (finite, invertible matrices, increasing
curve). Refused, with why: HDR profiles (ProfileDynamicRange 1), four-colour
matrices, a third illuminant. Of the 6708 `.dcp` files on the development
Mac (Lightroom's bundle and the VSCO packs) 6675 load; the other 33 are
HDR or four-colour. The index reads only each file's header and IFD (name
and camera, 1.6 s for all, once, in the background from launch); a
profile's tables are read when a photo uses it, hashed and interned for
the process (`EditParameters` is `Copy`, so it carries an interned
`ProfileChoice` and the final pass an interned `ProfileRef`; capped at
256 MB).

**Choosing.** A photo stores the profile's **name** and the chosen file's
**hash**. Per photo, the file with that hash wins if it is for the photo's
camera (UniqueCameraModel against `camera_model(make, model)`, compared
lower-case and alphanumeric only), else the camera's profile of that name,
else none: the photo renders with Lysarkiv's own colour and the panel, the
render key and `ui.inspect` say the profile is **missing**. So a choice
travels by name to other cameras and in presets, as Lightroom's does.
`DevelopSettings::render_key_for(camera)` keys the resolution for the
photo's camera: the resolved file's hash, `missing` or `pending`, so
installing or changing the file is a new key (`render_key()` keys the
choice alone). "Pending" is no lasting identity, so what is kept on disk
never uses it: the developed thumbnails, Survey's previews and the
offline previews key on `resolved_render_key_for(camera)` on their worker
threads (it waits for the resolution, as their render does) or, in the
grid, on `settled_render_key_for(camera)`, which is `None` while pending:
the tile keeps what it showed (else its framed embedded thumbnail) and is
asked for again when resolution settles. The camera comes from the
archive's make and model (`library_index::photo_camera`). A render whose
profile resolved differently by the time it finished (installed or
removed meanwhile) is shown but not written under the key.

**Never on the UI thread.** The index is read in the background from
launch, and a profile's file is read, hashed and parsed in the background
too: `camera_profiles::try_resolve` (and `try_stage_for`, which the
Develop view binds with) answers only what is known — resolved, missing
or pending — and resolves the rest on a worker thread. The view renders
without the profile while it is pending; when the background settles
(`camera_profiles::settled` moves) the app binds the visible views again
(the open photo and the compare companion, #57; a parked view binds when
it is shown), redraws, and asks the grid and Survey again. Every 10 s the
app checks the profile folders (`camera_profiles::refresh`: a `stat` of
each folder read and of each profile file in use, in the background) and
reads them again only when one changed, the old index answering
meanwhile; then every choice resolved so far is resolved again in place,
so installing, removing or replacing a profile (a Lightroom update) takes
effect without a restart. A loaded file is reused only while its size and
modification time are unchanged. Exports and the CLI resolve on their own worker threads and may
wait.

**Where it sits.** Lysarkiv develops white-balanced camera RGB to linear Rec.
709 (D65) through its own camera matrix `M` (`raw_loader`, from the
camera's colour matrix). The profile replaces that colour rendering in the
final pass, so the cached source, linear and spatial stages are shared
with and without one:

```
lens vignetting → profile: M⁻¹ → forward matrix (or colour matrix + Bradford) → ProPhoto → HueSatMap → Rec. 709, × 2^BaselineExposureOffset
  → exposure → masks / vignette → calibration → black & white | colour mixer → tone controls
  → profile: LookTable (ProPhoto) → ProfileToneCurve, else the base curve → sRGB → LUT → Tone Curve (#248) → Colour Grading (#267)
```

1. **Matrices**, before exposure: the working pixel is taken back to
   white-balanced camera RGB (`M⁻¹`), through the forward matrix
   interpolated for the photo's white balance to XYZ D50 (or, without
   forward matrices, the inverse colour matrix and a linear Bradford
   adaptation to D50) and on to linear ProPhoto RGB: one 3×3 matrix
   (`ProfileStage::input`), rows normalised so a neutral stays neutral.
   The weight between the two calibrations is the spec's: the neutral's
   xy found by iterating colour matrix → XYZ → xy → correlated colour
   temperature, linear in inverse temperature between the illuminants.
2. **HueSatMap** in ProPhoto, the two tables blended by the same weight,
   trilinear in hexcone HSV (hue wrapping). When ProfileHueSatMapEncoding
   (or ProfileLookTableEncoding) is 1 and the table has value divisions,
   V is sRGB-encoded for the index **and the table's value scale applies
   to the encoded V**, decoded after (`decode(encode(V) · scale)`, the
   curve continued above 1), as the spec says; a 2.5D table scales the
   linear V. Back to Rec. 709 (linear
   Bradford D50 → D65), times 2^BaselineExposureOffset. Scene values above
   1 are kept (V is clamped for the lookup only), so highlight headroom
   survives for the tone controls and the curve.
3. **LookTable** after exposure and the tone and colour controls, where
   the spec puts it ("after any exposure compensation … but before any
   tone curve"), in ProPhoto.
4. **ProfileToneCurve**, when the profile has one, replaces the process's
   base curve (#55), applied the same hue-preserving way (largest and
   smallest channel, the middle one following) in ProPhoto. Without one
   (Adobe Standard has none) the base curve stays: it plays the part of a
   converter's default curve, which the spec does not define.

Range masks (#198) read the exposed pixel **before** the profile, in the
final pass as in the spatial stage (`RangeScene`, which has no profile)
and as the colour range eyedropper samples, so a local Texture or Clarity
and the mask's other edits select the same pixels; the profile only
recolours what they select. The LUT's log inputs (#81) see
the profiled, adjusted pixel. The CPU reference (`viewport-renderer`
`reference.rs`, `image_domain::ProfileStage`) and the GPU
(`profile.wgsl`; the tables in one RGBA32F texture, 1024 texels wide, the
constants in eight `vec4`s) are twins; `tiled_gpu.rs` checks them on a
synthetic profile with a tone curve and two maps, without a curve and one
map, with a curve and no maps, and without a curve and one 3D sRGB-encoded
map whose value scale differs from 1, at several exposures and with a LUT.
No profile is bit-identical to before (no process bump, schema 21).

**Measured** (private, `~/Desktop/pwl-quality-check/p254`): a separate
implementation of steps 1–2 written from the spec reproduces
`ProfileStage::scene` to four decimals on the GFX 50R's Adobe Standard.
Against Lightroom's previews of DSCF1659 and DSCF1577 (Thomas's settings
and VSCO preset, Adobe Standard, L*-matched) ΔE00 moves from 5.90 to 5.93
and 9.07 to 9.37: Adobe Standard's scene colour is close to Lysarkiv's own, and
the remaining gap is Lightroom's own default tone curve and process.

**Lightroom and presets.** `CameraProfile` maps to the Profile section by
name (#252's shared mapping): Mapped when a profile of that name is
installed, Approximated (with a note) when not. "Embedded" and the legacy
"ACR x.y" names are skipped (no `.dcp`). A `Look` (Adobe Color and the
other creative `.xmp` profiles) is kept by its name when it is one of
Adobe's (#368), so the Profile section can say what Lightroom used;
another creative profile is reported as the missing tool "Creative
profiles (Look)". A preset's profile applies at any Amount above 0 (a
choice, not a value to blend). A preset names its profile by name only,
so each photo's camera finds its own file.

**The store and Settings › Profiles (#368).** Settings › Profiles lists
the store's profiles by camera, with **Import Profile…** (a `.dcp` or a
folder of them; `profiles.import {path?, folder?}`), **Show Profiles
Folder** (`profiles.reveal`) and each profile's **Remove…**
(`profiles.remove {camera, name, confirm?}`). An import validates the
file, refuses Adobe's own (copyright Adobe, or inside an app), files it
under the camera it is for, skips a file already there (same bytes) and
gives a different file of the same name the next free name. The copy is
written under a hidden name, checked, then linked into its free name, so
it never replaces a file another copy of the app put there. Remove asks
first and says which photos in **this archive** and which presets name a
profile of that name, and that other archives were not checked.
`ui.inspect`'s `profiles_store` reports the store, its profiles, a
pending removal and the last status. File › **Import from Lightroom /
Camera Raw…** brings profiles, presets and curves over in one review (see
[importing Lightroom presets](importing-lightroom-presets.md)).

**When a profile is not here (#368).** The Profile section explains a
named profile the photo's camera lacks (`ui.inspect`'s `profile.note`,
with `kind`):

- `adobe`, one of Adobe's own (Adobe Color, Adobe Standard, Camera …,
  Artistic/B&W/Modern/Vintage NN): "Lightroom used X; shown with Lysarkiv
  colour." Calm: its collapsed heading names the profile, not "Missing".
  Imports correct `KAdobe Standard` to `Adobe Standard`; the note also
  corrects the spelling for existing archive entries.
  Re-importing an otherwise identical preset with the old spelling does
  not create a duplicate or change the saved preset.
- `other_camera`, a profile installed for other cameras only: "X is not
  made for this camera (C); shown with Lysarkiv colour." Calm too.
- `not_installed`: "Profile not installed: X. Shown with Lysarkiv colour until
  it is imported (Settings › Profiles)." Flagged as missing.

The photo keeps the name either way and uses the profile as soon as one
of that name for its camera is in the store.

**Front doors.** The Develop panel's **Profile** section (last, after
Calibration, where Lightroom 6's Camera Calibration panel held the
profile, so the 13-inch panel keeps its fit; collapsed by default, its
heading names the photo's profile) lists
"None" and the camera's profiles, Adobe Standard first, then the
camera-matching ones, then the rest (a DNG whose process renders the
profile it embeds lists "Embedded (<name>)" first, #284 and #293); `develop.profile.set {name | path}`
and `ui.inspect`'s `profile` and `camera_profiles` drive and report it.
`pwl render|export --profile NAME|FILE.dcp|embedded|none|off` (`off` is
`none`, the explicit *None*, #293) and `--camera-profiles DIRS` do the
same from the CLI (a file without a ProfileName is named by
its file name), and warn for each photo whose camera has none of it.

**Not yet.** `.xmp` camera and creative profiles (Lightroom's newer
camera-matching profiles for many Fujifilm bodies are only `.xmp`), HDR
profiles, the third illuminant.
