# Fujifilm exposure bias, process 18 (#342)

Some Fujifilm cameras stop increasing analogue gain at high ISO. They
record a darker mosaic plus `RawExposureBias`, which the camera JPEG
compensates. Ignoring it made each further ISO stop progressively darker.

The tag is **not in the JPEG maker notes**: it is record `0x9650` in the
RAF header directory pointed to at `0x5c`. Its four bytes are a big-endian
signed 16-bit numerator and denominator. `raf.rs` reads it through the
existing bounded directory parser, rejecting wrong lengths, zero
denominators and values beyond +/-8 EV.

Process 18 uses `base - RawExposureBias` as its baseline EV, replacing
(not adding to) DR compensation. The tag already includes DR's one or
two stops. Corrections use the existing hue-preserving highlight roll-off.
A bias above the base (ISO 100 on the GFX bodies, extended low ISO on the
X-Pro2) gets no correction: darkening the public GFX 50R ISO 100 fixture
by 0.23 EV moved it from -0.06 to -0.18 stops against the camera JPEG.

The calibrated normal-ISO bases are **-0.72 EV** for GFX 50R, GFX 50S,
X-Pro1 and X-Pro2, and **0 EV** for XF10. These are the exact stored
values; ExifTool displays -0.7 after rounding. Unknown models, missing or
invalid tags retain DR-setting compensation. DNG baseline handling is
unchanged. No ISO cutoff is guessed.

Processes 1-17 keep their existing paths. New photos and full resets use
18; Update to Current Process is explicit and undoable. Settings schema
stays 25: the correction comes from file metadata, not an edit.

`cargo run --release -p render-core --example exposure_bias_probe -- FILE...`
prints camera-JPEG and V17/V18 brightness without writing images. It uses
the normal CPU render pipeline at 1536 pixels, binned source, default
settings, with median sRGB Rec.709 luma over the central half of each
framed image. Ratios are display-referred stops, not scene-linear EV.

The control-demo step `exposure-bias` uses only public fixture pixels
with a synthetic -2.72 EV tag, showing the explicit V17-to-V18 update.
