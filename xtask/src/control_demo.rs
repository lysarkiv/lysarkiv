//! `cargo xtask control-demo`: drives the real desktop app through its
//! control channel (#30), step by step as a person would, and checks what it
//! reports and shows at each step:
//!
//! 1. `01-library.png`: the folder opens in the Library;
//!    `01-info.png`: View ▸ Show Info (#191, I) shows the first photo's
//!    read-only metadata beside the grid, inside the 13" window: Camera &
//!    Lens, Exposure, Capture, the Fujifilm recipe for a RAF, IPTC when
//!    there is any, and File; `ui.inspect`'s `info` reports the same
//!    sections (also while the panel is hidden, as it starts), and hiding
//!    it gives the grid its width back; `01-info-edit.png`: Photo ▸ Edit
//!    Metadata (#191) opens the descriptive fields, `info.set` gives the
//!    first photo a title, keywords and a city, kept in the catalog; the
//!    filter bar's search (`library.filter`'s `text`) finds it by title
//!    and file name, and its `keyword` filter by keyword;
//!    `01-lightroom.png` and `01-lightroom-remapped.png`: File ▸ Import
//!    Lightroom Catalog… (#185) on a synthetic `.lrcat` shows the dry-run
//!    report inside the 13" window (found, missing, virtual copies, other
//!    formats, the per-field table); choosing the folder a missing root
//!    moved to matches one more photo; the COLLECTIONS AND KEYWORDS
//!    section (#228 step 4) counts Lightroom's keyword tree and
//!    collections, and "Also import unused keywords" adds the unused ones;
//!    Cancel writes nothing, to the Library or the catalog, which is
//!    opened read-only; Library ▸ Apply Lightroom Collections and
//!    Keywords… has nothing to apply to a Library with no earlier import;
//! 2. `02-culled.png`: the first photo is picked and rated, the second (if
//!    any) rejected; `library.filter` and the filter chips narrow the grid
//!    to them and clear again, and an index past the grid is an error;
//!    `02-collections-sidebar.png` and `02-collection-source.png`: the
//!    Library sidebar (#228) shows CATALOG and COLLECTIONS beside the
//!    grid, B puts the first photo in the Quick Collection and takes it
//!    out, New Collection… makes "Book" of the selection and its target;
//!    shown as the source the grid holds Book's photos only, removing one
//!    takes it out of the collection (undone in one step), and All Photos
//!    and the folder still show every photo;
//!    `02-keywords-add.png` and `02-keywords-denmark.png`: the keyword tree
//!    (#228 step 2): Add Keywords… (Cmd-K) opens and cancels; a typed `>`
//!    path and a pasted `|` path make Places › Denmark › Copenhagen and
//!    Aarhus in KEYWORDS with counts that include the levels below and the
//!    selection's checkboxes; Denmark as the source shows both photos; a
//!    rename is undone in one step; with Denmark left out of exports and
//!    København a synonym of Copenhagen, the photo exports (#228 step 3)
//!    as Copenhagen, Places and København with the path `Places` (cut at
//!    Denmark) with hierarchy, and as Copenhagen alone and no paths with
//!    leaves only, read back from the JPEGs; every keyword step is undone;
//!    the folder is the source again;
//!    `02-smart-sidebar.png` and `02-smart-editor.png`: smart collections
//!    (#228 step 5): one of this step's own rules (five stars in the
//!    opened folder) shows in COLLECTIONS with its gear and a count that
//!    follows a rating; Edit Rules… opens the editor with its live count
//!    and Cancel closes it; a rules change is one undo step; the rating is
//!    undone and the collection deleted again;
//!    `02-search-city.png` and `02-smart-descriptive-editor.png` (#191 D,
//!    `--only smart-descriptive`): the first photo gets a city and a
//!    country, the search finds it by the city, and a smart collection of
//!    City, Country and Has location counts it in its editor; undo takes
//!    it all back;
//! 3. `03-develop.png`: the first photo opens in Develop, exposure goes up,
//!    the zoom bar is clicked by widget id, a two-finger drag (`ui.scroll`)
//!    pans at 100 % without zooming (#119), Z glides Fit ↔ 100 % (#71)
//!    running only the final pass with every composition within a frame,
//!    and the render settles;
//!    `03-crop-0deg.png` and `03-crop-20deg.png`: the crop tool fits the
//!    photo (turned 20° in the second), not the whole square it turns in,
//!    so at 0° it is about as large as at Develop's Fit (#142);
//!    `03-ruler.png`: in the crop tool, the straighten ruler levels a line
//!    drawn 4° off (#120);
//!    `03-crop-zoomed-ruler.png`: at 100 % the ruler line is held mid-drag
//!    and, let go, levels the photo as at Fit (#142); Cancel drops it all;
//!    `03-crop-panel-aspect.png` and `03-crop-panel.png`: the crop tool's
//!    side panel, Crop & Straighten (#177), replaces the Develop panel
//!    (Crop, Transform and Lens, Cancel and Done below) without taking
//!    any height from the photo; the aspect list opens over it and a
//!    click picks 4:5, the lock and the overlay follow their commands, and
//!    Cancel brings the Develop panel back;
//!    `03-crop-hint-flip.png` and `03-crop-rotate-corner.png`: a moment's
//!    hover over Flip shows its hint (#186), and past a corner of the crop
//!    the pointer turns into the drawn rotate glyph;
//!    `03-guided.png`: guided perspective, with two guides drawn along the
//!    Ferry Building tower's edges (#129), solves Vertical and straighten,
//!    Done commits them as one step; `03-guided-kept.png`: the crop tool
//!    opened again shows the guides kept with the edit (#136), unsolved and
//!    re-running no develop stage, and `03-guided-turned.png`: a quarter
//!    turn in the tool keeps them on the tower, now level; Cancel drops the
//!    turn and undo takes the correction and the guides back;
//!    `03-reset-all.png`: Reset All Settings returns every control to its
//!    default as one undo step, and undo restores the edit (#118);
//!    `03-perspective-before.png`, `03-perspective.png` and
//!    `03-perspective-restored.png`: Vertical −60 and Distortion +40
//!    (#121) re-frame without re-developing, the crop auto-fits with no
//!    empty corner, the export is the corrected picture at the fitted
//!    crop's aspect (at a 1024 px long edge, #148), and back at 0 the
//!    framing and the export are exactly as before;
//!    `03-lens-on.png` and `03-lens-off.png`: the GFX 50R's RAF embeds a
//!    lens distortion profile, corrected from import under process 7
//!    (#92); the Lens heading's checkbox turns it off and
//!    `develop.lens.profile` on again, re-framing at the same size (and,
//!    from process 12, re-developing for its lateral colour profile, #167);
//!    the corrected export lines up with the camera's own
//!    JPEG along the corners (the median shift is reported, off and on),
//!    and on again the export is exactly as before;
//!    `03-crop-lens.png` and `03-reset-geometry.png`: in the crop tool
//!    Vertical −40 and the Lens heading's checkbox apply live (#170), the
//!    tool staying open with its crop inside the corrected frame; Cancel
//!    takes them back and Done commits them as one Crop step. The tool's
//!    Reset Geometry (#169) previews the as-shot framing and Cancel takes
//!    it back; `develop.reset_geometry` resets it as one step keeping the
//!    exposure, and undo restores it;
//!    `03-sharpen-before.png`, `03-sharpen-amount.png`,
//!    `03-sharpen-masking.png` and `03-sharpen-mask.png`: at 100 %, Amount
//!    150 and then Masking 80 (#127) re-run only the spatial stage, the
//!    mask preview (`view.detail_preview`) shows the edge mask in greys
//!    without touching the edits or the export, and back at the defaults
//!    the export is exactly as before;
//!    `03-presence-before.png`, `03-presence-texture.png`,
//!    `03-presence-clarity.png` and `03-presence-detail.png`: Texture 80
//!    at 100 % and Clarity 70 at Fit (#128), under Detail ▸ Presence,
//!    re-run only the spatial stage and reach the export, the detail
//!    preview shows what they add, and back at 0 the export is exactly as
//!    before; `03-presence-threshold.png` and `03-presence-size.png`: with
//!    Presence's Detail disclosure open, Texture ▸ Threshold 100 and
//!    Clarity ▸ Size 90 (#172, process 9) each re-run only the spatial
//!    stage and change the export;
//!    `03-vignetting-before.png`, `03-vignetting-lens.png`,
//!    `03-vignetting-lens-150.png`, `03-vignetting-falloff.png`,
//!    `03-vignette-effect.png`, `03-vignette-paint.png`,
//!    `03-vignette-preview.png`, `08-warm-vignetting.png` and
//!    `08-warm-vignetting-collapsed.png`: Lens ▸ Vignetting Correction +60
//!    (#189, process 10) brightens the export's corners, +150 (#204) more,
//!    and Effects' Post-Crop Vignette −60 darkens them, as an exposure
//!    offset or (#197)
//!    painted, each re-running only the final pass; the falloff and
//!    vignette previews are not edits; in Warm a collapsed Effects heading
//!    names the vignette; back at 0 the export is exactly as before;
//!    `03-grain-on.png` and `03-grain-collapsed.png`: Effects ▸ Grain
//!    (#265) Amount 50, Size 40, Roughness 70 at 100 % re-runs only the
//!    final pass and roughens the export, the same grain on a second
//!    export; the collapsed Effects heading names it; back at 0 the export
//!    is exactly as before;
//!    `03-defringe-before.png`, `03-defringe-on.png` and
//!    `03-defringe-collapsed.png`: Lens ▸ Defringe (#173) Purple 20 and
//!    Green 20 at 100 %, set with `develop.defringe` as one step, re-run
//!    only the spatial stage, show in `ui.inspect` and reach the export;
//!    the closed group and the collapsed Lens heading name the amounts;
//!    reset, the export is exactly as before;
//!    `03-bw-neutral.png`, `03-bw-red.png`, `03-bw-custom.png` and
//!    `03-bw-off.png`: the Black & White button (#130) converts the photo,
//!    the Red filter and a Blue mix change re-run only the final pass, the
//!    export is grey, and off again (and after undo) the export is exactly
//!    as before;
//!    `03-mixer-red.png`, `03-mixer-target.png`, `03-mixer-dragged.png` and
//!    `03-calibration.png`: Colour ▸ Mixer (#249) opens on the Red band, S
//!    shows every band's Saturation, the armed target tool's drag on the
//!    photo (and the target command at a point) is one step, Calibration's
//!    primaries and Shadows Tint change the export, each re-running only
//!    the final pass; undone, the export is exactly as before;
//!    `03-lut-before.png`, `03-lut-swap.png`, `03-lut-half.png` and
//!    `03-lut-flog2.png`: a generated channel-swap `.cube` is imported
//!    (#81) into the catalog's LUT library and applied as one step,
//!    re-running only the final pass; the export is the analytic swap of
//!    the plain export within JPEG tolerance, strength 0 is byte-identical
//!    to no LUT, 50 % and the F-Log2 input change it, and undo returns to
//!    no LUT with the plain export's bytes;
//!    `03-histogram.png`, `03-histogram-clipped.png` and `03-clipping.png`:
//!    the Develop panel's histogram (#144) counts the shown photo; exposure
//!    +3 lights the highlight triangle without re-running source, linear or
//!    spatial; `view.clipping` (J) marks the clipped pixels without
//!    changing the histogram, the edits or the export; hovering the shadows
//!    triangle shows that side until the pointer leaves, and a click on
//!    the highlights triangle turns its side off;
//!    `03-masks-before.png` and `03-masks-after.png`: a linear mask made by
//!    command (`develop.mask.add`, `develop.mask.set`, #198) darkens the
//!    top of the export and leaves the bottom, re-running neither the
//!    decode nor the linear stage; its Temp warms the top and leaves the
//!    bottom; its Texture and Clarity change the top's pixels and none of
//!    the bottom's; five undos remove it and the export is byte-identical
//!    to the one before;
//!    `03-mask-tool-drawn.png`, `03-mask-tool-overlay.png` and
//!    `08-warm-mask-tool.png`: the Masks tool (M, #198) swaps the side
//!    panel; a pointer drag on the photo draws a linear mask (L) and
//!    another a radial one (E), each one named step; a mask made by the
//!    pointer renders in the export; the overlay (O) tints the selected
//!    mask without being an edit or reaching the export; Cancel (Esc)
//!    undoes everything since the tool opened;
//!    `03-mask-presets.png`: a mask's edits saved as a mask preset (#417)
//!    show in the Masks panel's preset list, a click applies them to
//!    another mask as one undo step, and a rename and a delete leave the
//!    app-wide store empty (`--only mask-presets`);
//!    `08-graphite-develop.png`, `08-warm-develop.png`, `08-warm-crop.png`
//!    and `08-warm-library.png`: Graphite is the default theme (#94);
//!    `ui.theme` switches to Warm live (Develop with the histogram and
//!    black & white, the crop tool, the Library) and back; the renderer's
//!    surround beside the photo follows, and the export is byte-identical
//!    in either theme; `08-larger-text-develop.png`: Settings › Appearance ▸
//!    Larger Text (#264) sets the type one step larger, live, and off again;
//!    `settings-accent.png`, `settings-accent-custom.png`,
//!    `settings-accent-library.png` and `settings-accent-develop.png`: a
//!    click on Settings ▸ Appearance ▸ Accent's Lime swatch (#94) restyles
//!    Settings, the Library and Develop live, while Develop's surround
//!    stays neutral; a custom colour too dark to read is refused and a
//!    light one taken; then back to the theme's accent (`--only settings`
//!    or `--only appearance`);
//!    `settings-previews.png`: Settings ▸ Previews (#441), with *All
//!    photos* chosen, its space Unlimited and what previews use now; then
//!    back to *Photos I've viewed* and 20 GB (`--only previews`);
//! 4. `04-export-dialog.png`: File > Export… with a destination folder;
//! 5. `05-exported.png`: the export finished and wrote a JPEG, with the
//!    title, keywords and city from step 1 embedded as XMP and IPTC (#191);
//!    `03-tiers-opens-info.png` and `03-tiers-opens-develop.png`: the
//!    support tiers (#275), in a folder of their own: the Canon EOS 10D's
//!    CRW, a camera that opens but is not validated, says "Camera not
//!    validated" in Info and develops fully with no banner, and the
//!    validated K10D says nothing; an iPhone 16 Pro Max ProRAW DNG
//!    (LinearRaw, #279) is at the Opens tier too and develops with its own
//!    BaselineExposure, and from process 14 its ProfileGainTableMap and
//!    embedded profile (#284; `03-tiers-proraw-*.png`), and with no
//!    embedded preview its grid tile shows its developed look (#291); a
//!    film scan saved as NEF,
//!    unsupported, shows its picture marked UNSUPPORTED in the grid and
//!    read-only in Develop and the Loupe (`03-tiers-unsupported-*.png`,
//!    #282; `--only tiers` runs this alone);
//!    `03-process-old.png` and `03-process-updated.png`: the fixtures' last
//!    photo, seeded in the catalog with an edit under process 2, opens
//!    with Sharpening greyed out and an Update button on its heading,
//!    which moves it to the current process keeping the edit as one undo
//!    step (#140); undo and redo move it back and forth (`--only process`
//!    runs this step alone). That photo is
//!    the K10D, whose PEF has no lens profile: under process 7 and later
//!    nothing corrects it and the Lens checkbox and its command are
//!    unavailable; `03-presence-process-7.png` and
//!    `03-presence-process-updated.png`: the middle photo, seeded with
//!    Texture 60 and Clarity 50 under process 7, shows Threshold and Size
//!    greyed out with one Update button; a Threshold and Size stored under
//!    process 7 leave the export byte-identical, and Update enables them
//!    and changes the export (#172);
//! 6. `06-compare.png`: with two or more photos, the Library's Compare
//!    view (#106) picks the candidate (Shift+Right, Return) and swaps (S)
//!    with linked panes, then picks after an unlinked swap and relinking:
//!    each opens the other photo beside its comparison (#103).
//!    `06-compare-scrolled.png`: a two-finger drag at 100 % pans both
//!    linked panes (#119). D opens the active side in Develop; C there
//!    compares again, and the header's Done ends in the grid with the
//!    pair selected.
//!    `11-graphite-loupe.png` and `11-warm-loupe.png`: the Loupe (#190)
//!    shows the first photo large with the Info panel (#191, following
//!    the Loupe's photo) and the filmstrip and no develop controls; a
//!    rating there reaches the catalog, Right and Left step in the grid's
//!    order (the stand-in stays until a complete frame replaces it, #196),
//!    Space's `view.toggle_zoom` zooms in and back to Fit, and it returns
//!    to the grid, in Graphite and in Warm.
//!    `loupe-info-1.png` and `loupe-info-2.png`: the Loupe's info overlay
//!    (#317, I) shows Info 1 (file name, date and time, dimensions) and
//!    Info 2 (camera and lens, exposure) over the top left of the photo,
//!    set to always show; `settings-info-overlay.png`: Settings ▸ Info
//!    Overlay with both sets' templates and previews (`--only
//!    info-overlay` runs this alone).
//!    `loupe-info-overlay-small.png`, `-medium.png` and `-large.png`: Info
//!    1 at each size (#344), with no status chip above it.
//! 7. `07-survey-12.png`: Survey (#132), twelve photos (the fixtures
//!    hard-linked into `survey/`, one of them edited, in the first launch;
//!    `--only survey-folder` runs the Loupe, the info overlay and that)
//!    N-up at 1440×900 first thing in the second launch, each tile sharp
//!    (its preview at least the tile's physical size) and the process's
//!    peak resident memory within its budget, its open files within
//!    theirs and its open-file limit raised past macOS's 256 (#180); the
//!    arrows, culling, `/` and a tile's × (by `ui.click`) act on the
//!    active photo or take photos out while they stay selected;
//!    `07-survey-4.png`: four photos 2×2, then D opens the active photo in
//!    Develop and G returns to the grid with the four selected.
//! 8. `10-dr200-before.png` and `10-dr200-after.png`, in a third launch on
//!    a folder and catalog of their own: the as-shot dynamic range (#174).
//!    No fixture was shot at DR 200 %, so the demo copies the X-Pro2's RAF
//!    twice, rewriting one copy's maker notes to record DR 200 % (the
//!    pixels are the fixture's), and seeds both at process 7 with
//!    Sharpening Amount 0, Profile corrections off and nothing else edited. The DR 200 % copy's
//!    Light heading notes "DR 200 %: needs process 8"; Update to Current
//!    Process adds the +1 EV baseline, the note reads "DR 200 %: +1 EV",
//!    Exposure stays 0 and the export brightens. The DR 100 % copy shows
//!    no note and exports byte-identically at process 7 and after the
//!    update: the fixture is ISO 500, above the noise model's base ISO
//!    100, so from process 11 (#176) default sharpening is masked on it,
//!    and from process 12 (#167) its lens profile corrects colour fringes:
//!    Amount 0 and Profile corrections off keep those look changes out of
//!    the bytes compared.
//! 9. `12-lightroom-previews.png`, `12-lightroom-develop.png`,
//!    `12-lightroom-develop-info.png`, `12-reference.png` and
//!    `12-reference-missing.png`, in a fourth launch on a folder of its own
//!    beside a synthetic Lightroom catalog whose Previews.lrdata has a
//!    preview of one photo (the X-Pro2's camera JPEG standing in for
//!    Lightroom's render) and none of the other: the Lightroom reference
//!    (#185). The dry run counts the photos with a Lightroom preview and
//!    names the one without, and imports the first photo's develop
//!    settings (#319) without its AI mask; measuring their ΔE reads its
//!    preview into our cache once, so Info reports it cached, and O in
//!    Develop shows it from there beside our develop (both inside the 13"
//!    window), and for the other photo why there is none. The Lightroom
//!    catalog and its previews stay byte-identical.
//!
//! The window is 1440×900 logical px (a 13" MacBook; macOS may take a few
//! px for the menu bar). In Develop, `03-panels-hidden.png`: Tab hides the
//! side panel and Shift+Tab every panel, and they come back (#106);
//! `03-sections-collapsed.png`: a click on the Sharpening heading and
//! `develop.section` collapse two headings, then every one expands.
//! `03-panes-default.png`, `03-panes-resized.png` and
//! `03-panes-reset.png`: dragging the splitters (`ui.drag`) widens the
//! Develop panel by 160 px and heightens the filmstrip by 120 px (#160);
//! only the sliders' tracks grow, the thumbnails grow with the strip, the
//! photo refits without re-running a develop stage, `ui.layout` clamps a
//! size to the window's bound, and double-clicking each splitter resets
//! it. At the end the demo leaves the panes resized, quits, launches the
//! app again on the same catalog and checks that Develop
//! (`09-panes-relaunched.png`) and Compare remember them.
//! Each step saves an in-process screenshot and asserts on `ui.inspect`.
//! On the Library, Develop, the crop tool and the export dialog, it also
//! checks that `ui.widgets` reports no interactive element without an
//! accessible role and label (#104).
//! Nothing needs the window to be visible: the app renders offscreen when
//! macOS does not draw it. `cargo xtask control` sends single requests to an
//! app left running with `--keep-open`.
//!
//! The demo builds and runs the `demo` profile (#312): optimised, so
//! full-size renders do not dominate its time, but with debug assertions
//! and overflow checks; `--debug` runs the debug build. It logs each step's
//! time as the step ends ([`Steps`]) and a table of them at the end.

mod steps;

use std::cell::RefCell;
use std::error::Error;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use develop_settings::ProcessVersion;
use serde_json::{Value, json};

const PACKAGE: &str = "photo-workflow-desktop";
const FIXTURES: &str = "fixtures/raw";
/// The fixtures the demo's steps were written around, the validated bodies
/// of #274, which a default run opens through links in a folder of its
/// own. Fixtures added since (the Opens-tier Canon EOS 10D CRW, #275) have
/// their own step and folder (`tiers`), so the indices, counts,
/// sizes and first and last photos the other steps rely on stay as they
/// were.
const DEMO_FIXTURES: [&str; 5] = [
    "fujifilm-gfx-50r-iso100-compressed.raf",
    "fujifilm-x-pro2-iso500-compressed.raf",
    "nikon-z-50-iso250-12bit-lossless.nef",
    "nikon-z-50-iso250-14bit-lossless.nef",
    "pentax-k10d-iso100.pef",
];
/// How long the app gets to open the channel.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(120);
/// How long each settle may take; a debug build on a busy machine is slow.
const SETTLE_TIMEOUT_MS: u64 = 180_000;
const EXPOSURE: f64 = 1.0;
const CONTRAST: f64 = 20.0;
/// The Develop panel's headings collapsed by default, in panel order.
const DEFAULT_COLLAPSED: [&str; 16] = [
    "luts",
    "noise_reduction",
    "transform",
    "lens",
    "effects",
    "tone_curve",
    "color_grading",
    "calibration",
    "film",
    "profile",
    "presence_detail",
    "lens_vignetting",
    "lens_defringe",
    "effects_detail",
    "effects_grain",
    "color_mixer",
];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Skip `cargo build`, using the binary already in the target directory.
    no_build: bool,
    /// Build and run the unoptimised debug build (`target/debug`) instead
    /// of the `demo` profile (`target/demo`, #312).
    debug: bool,
    /// Leave the app running at the end instead of quitting it.
    keep_open: bool,
    /// The folder to open instead of the RAW fixtures ([`DEMO_FIXTURES`],
    /// linked into the demo's directory). Only read: the
    /// catalog, screenshots and exports go to the demo's directory.
    folder: Option<PathBuf>,
    /// Run only the steps registered for this key.
    only: Option<String>,
}

impl Options {
    pub fn parse(arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments.peekable();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--no-build" => options.no_build = true,
                "--debug" => options.debug = true,
                "--keep-open" => options.keep_open = true,
                "--only" => {
                    let step = arguments.next().ok_or("--only needs a step")?;
                    if !steps::supports_only(&step) {
                        return Err(format!("unknown control-demo step `{step}`"));
                    }
                    options.only = Some(step);
                }
                "--folder" => {
                    let folder = arguments.next().ok_or("--folder needs a path")?;
                    options.folder = Some(PathBuf::from(folder));
                }
                other => match other.strip_prefix("--folder=") {
                    Some(folder) => options.folder = Some(PathBuf::from(folder)),
                    None => return Err(format!("unknown control-demo argument `{other}`")),
                },
            }
        }
        Ok(options)
    }
}

/// `cargo xtask control DIR METHOD [PARAMS]`: one request to the app whose
/// control directory is `DIR`; prints the result as JSON.
pub fn request(arguments: impl Iterator<Item = String>) -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = arguments.collect();
    let [dir, method, rest @ ..] = arguments.as_slice() else {
        return Err("usage: cargo xtask control DIR METHOD [PARAMS-JSON]".into());
    };
    let params = match rest {
        [] => json!({}),
        [params] => serde_json::from_str(params)?,
        _ => return Err("PARAMS must be one JSON argument".into()),
    };
    let mut client = Client::open(&Path::new(dir).join("control.json"))?;
    let result = client.call(method, params)?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let steps = Steps::new();
    let result = run_steps(options, &steps);
    eprintln!("{}", steps.summary());
    result
}

fn run_steps(options: Options, steps: &Steps) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask is not inside the workspace")?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    // Cargo's profile, and the directory under `target` it builds into.
    let (profile, profile_dir) = if options.debug {
        ("dev", "debug")
    } else {
        ("demo", "demo")
    };
    if !options.no_build {
        steps.time("build", || {
            eprintln!("building {PACKAGE} (profile {profile})");
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let status = Command::new(cargo)
                .current_dir(root)
                .args([
                    "build",
                    "--locked",
                    "--profile",
                    profile,
                    "--package",
                    PACKAGE,
                ])
                // pwl too, beside the app as in the bundle, for Help ▸
                // Command Line Tool… (#255).
                .args(["--package", "photo-workflow-render-cli"])
                .status()?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("cargo build failed: {status}").into())
            }
        })?;
    }
    let binary = target
        .join(profile_dir)
        .join(format!("{PACKAGE}{}", std::env::consts::EXE_SUFFIX));

    // A fresh directory (and catalog) per run, inside this worktree's
    // target directory, so parallel worktrees never share anything.
    let dir = target.join("control-demo");
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    let export = dir.join("export");
    fs::create_dir_all(&export)?;
    // The camera profiles every launch reads (#254): the demo's own.
    let profile_dir = dir.join("camera-profiles");
    steps::write_synthetic_profiles(&profile_dir)?;
    let folder = match &options.folder {
        Some(folder) => folder.canonicalize()?,
        None => link_fixtures(
            &root.join(FIXTURES),
            &DEMO_FIXTURES,
            &dir.join("fixtures").join("raw"),
        )?,
    };
    // The fixtures' last photo was edited under process 2 (#140).
    let outdated = if options.folder.is_none() {
        Some(steps::seed_outdated(&folder, &dir.join("catalog.sqlite3"))?)
    } else {
        None
    };
    // The dynamic range step's own folder and catalog (#174).
    let dynamic_range_folder = if options.folder.is_none() {
        Some(steps::seed_dynamic_range(&folder, &dir)?)
    } else {
        None
    };
    // The Lightroom reference step's own folder and catalogs (#185).
    let reference = if options.folder.is_none() {
        Some(steps::seed_lightroom_reference(&folder, &dir)?)
    } else {
        None
    };
    let context = steps::LaunchContext {
        root,
        dir: &dir,
        binary: &binary,
        folder: &folder,
        export: &export,
        profile_dir: &profile_dir,
        outdated: outdated.as_deref(),
        dynamic_range_folder: dynamic_range_folder.as_deref(),
        reference: reference.as_ref(),
    };
    steps::run(&context, steps, options.only.as_deref(), options.keep_open)
}

/// Each step's wall time (#312): `step NAME: SECONDS s` as it ends, and a
/// table, longest first, at the end of the run. A step started inside
/// another is its sub-step, named `OUTER/INNER`.
struct Steps {
    started: Instant,
    /// The names of the steps under way, outermost first.
    open: RefCell<Vec<String>>,
    /// Each step that ended and how long it took, in the order they ended.
    done: RefCell<Vec<(String, Duration)>>,
}

/// A step under way; it ends, and is logged, when dropped (also when the
/// step fails with `?`).
struct Step<'a> {
    steps: &'a Steps,
    /// How many steps were under way when it started.
    depth: usize,
    name: String,
    started: Instant,
}

impl Steps {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            open: RefCell::new(Vec::new()),
            done: RefCell::new(Vec::new()),
        }
    }

    fn start(&self, name: &str) -> Step<'_> {
        let mut open = self.open.borrow_mut();
        let depth = open.len();
        open.push(name.to_owned());
        eprintln!("step {}: START", open.join("/"));
        Step {
            steps: self,
            depth,
            name: open.join("/"),
            started: Instant::now(),
        }
    }

    /// Runs `step` as the step `name`.
    fn time<T>(
        &self,
        name: &str,
        step: impl FnOnce() -> Result<T, Box<dyn Error>>,
    ) -> Result<T, Box<dyn Error>> {
        let _step = self.start(name);
        step()
    }

    fn summary(&self) -> String {
        summary_table(&self.done.borrow(), self.started.elapsed())
    }
}

impl Drop for Step<'_> {
    fn drop(&mut self) {
        let took = self.started.elapsed();
        self.steps.open.borrow_mut().truncate(self.depth);
        eprintln!("step {}: END {:.1} s", self.name, took.as_secs_f64());
        self.steps
            .done
            .borrow_mut()
            .push((std::mem::take(&mut self.name), took));
    }
}

/// The steps in `done`, longest first, each followed by its own sub-steps,
/// longest first, with their share of the run's `total` time.
fn summary_table(done: &[(String, Duration)], total: Duration) -> String {
    let sorted = |parent: Option<&str>| {
        let mut steps: Vec<(&str, Duration)> = done
            .iter()
            .filter_map(|(name, took)| {
                let leaf = match (parent, name.rsplit_once('/')) {
                    (None, None) => name.as_str(),
                    (Some(parent), Some((outer, leaf))) if outer == parent => leaf,
                    _ => return None,
                };
                Some((leaf, *took))
            })
            .collect();
        steps.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        steps
    };
    let mut rows = Vec::new();
    let mut counted = Duration::ZERO;
    for (name, took) in sorted(None) {
        counted += took;
        rows.push((name.to_owned(), took));
        for (inner, took) in sorted(Some(name)) {
            rows.push((format!("  {inner}"), took));
        }
    }
    rows.push((
        "outside the steps".to_owned(),
        total.saturating_sub(counted),
    ));
    let width = rows
        .iter()
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0);
    let share = |took: Duration| {
        if total.is_zero() {
            0.0
        } else {
            took.as_secs_f64() / total.as_secs_f64() * 100.0
        }
    };
    let mut table = format!("step times (whole run {:.1} s):", total.as_secs_f64());
    for (name, took) in rows {
        let pad = width - name.chars().count();
        table.push_str(&format!(
            "\n  {name}{:pad$}  {:>7.1} s  {:>5.1} %",
            "",
            took.as_secs_f64(),
            share(took)
        ));
    }
    table
}

/// The launched app, killed if the demo fails before quitting it.
struct App {
    child: Child,
    /// When `app.quit` was answered.
    quit: Option<Instant>,
    /// Its stderr, where it logs how quitting went.
    log: PathBuf,
    /// How long quitting may take ([`quit_budget`]).
    budget: Duration,
}

/// `app.quit` answers, then quits after this.
const QUIT_DELAY: Duration = Duration::from_millis(100);

/// How long quitting may take (#234), from `app.quit`'s delay to the
/// process's exit: 300 ms for a release build, whatever is in flight. The
/// demo runs on machines that may be heavily loaded, where it gets a
/// generous bound that still catches a quit that waits for a decode or
/// render: 1 s for the optimised `demo` profile (#312; quits take about
/// 30 ms), 3 s for a debug build.
fn quit_budget(binary: &Path) -> Duration {
    let profile = binary.parent().and_then(Path::file_name);
    match profile.and_then(|profile| profile.to_str()) {
        Some("release") => Duration::from_millis(300),
        Some("demo") => Duration::from_secs(1),
        _ => Duration::from_secs(3),
    }
}

impl App {
    /// Asks the app to quit; [`Self::stop`] then times it.
    fn quit(&mut self, client: &mut Client) -> Result<(), Box<dyn Error>> {
        client.call("app.quit", json!({}))?;
        self.quit = Some(Instant::now());
        Ok(())
    }

    /// Waits for an app asked to quit and reports how long it took; an
    /// error when that is over [`Self::budget`]. Kills an app not asked to
    /// quit or still running after 10 s.
    fn stop(&mut self) -> Result<(), Box<dyn Error>> {
        let Some(asked) = self.quit.take() else {
            let _ = self.child.kill();
            let _ = self.child.wait();
            return Ok(());
        };
        let deadline = asked + QUIT_DELAY + Duration::from_secs(10);
        let took = loop {
            if let Ok(Some(_)) = self.child.try_wait() {
                break asked.elapsed().saturating_sub(QUIT_DELAY);
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                return Err("the app did not quit within 10 s; killed it".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // The app's own account: what it left running, each step's time.
        let logged = fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = logged
            .lines()
            .filter(|line| line.starts_with("quit: "))
            .collect();
        eprintln!(
            "the app quit in {} ms (budget {} ms): {}",
            took.as_millis(),
            self.budget.as_millis(),
            if lines.is_empty() {
                "no quit lines in its log".to_owned()
            } else {
                lines.join("; ")
            }
        );
        check(
            took <= self.budget,
            &format!(
                "quitting takes at most {} ms (took {} ms)",
                self.budget.as_millis(),
                took.as_millis()
            ),
        )
    }
}

const DEMO_TITLE: &str = "Control demo harbour";
const DEMO_KEYWORD: &str = "pwl-control-demo";
const DEMO_CITY: &str = "København";

/// The side panel width and filmstrip height the first launch leaves.
const REMEMBERED_SIDE: f64 = 400.0;
const REMEMBERED_STRIP: f64 = 160.0;

/// Files and their bytes.
type FileBytes = Vec<(PathBuf, Vec<u8>)>;

/// Every file under `folder` with its bytes.
fn tree_bytes(folder: &Path) -> Result<FileBytes, Box<dyn Error>> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push((path.clone(), fs::read(&path)?));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// The median 8-bit luma of a JPEG.
fn median_luma(jpeg: &[u8]) -> Result<u8, Box<dyn Error>> {
    let mut luma = image::load_from_memory(jpeg)?.to_luma8().into_raw();
    let middle = luma.len() / 2;
    Ok(*luma.select_nth_unstable(middle).1)
}

/// `names` in `fixtures`, hard-linked (or copied) into `folder`, which is
/// returned canonical. Only read, like the fixtures.
fn link_fixtures(
    fixtures: &Path,
    names: &[&str],
    folder: &Path,
) -> Result<PathBuf, Box<dyn Error>> {
    fs::create_dir_all(folder)?;
    for name in names {
        let (source, target) = (fixtures.join(name), folder.join(name));
        if fs::hard_link(&source, &target).is_err() {
            fs::copy(&source, &target)?;
        }
    }
    Ok(folder.canonicalize()?)
}

/// The GFX fixture's lamp post (x 5060, y 4560 of 8256 × 6192), as a
/// fraction of the framed image.
const LAMP_POST: (f64, f64) = (0.613, 0.736);

/// Pans the view at its current zoom until its centre is near `target` (a
/// fraction of the framed image) with two-finger scrolls over `viewport`:
/// the first scroll measures how far the view moves per point, the rest
/// aim with it, and a scroll that no longer moves the view (the edge of
/// the photo) is an error rather than a silent miss.
fn pan_to(client: &mut Client, viewport: &str, target: (f64, f64)) -> Result<(), Box<dyn Error>> {
    const PROBE: f64 = -100.0;
    const STEP_LIMIT: f64 = 2000.0;
    const TOLERANCE: f64 = 0.01;
    let center = |shot: &Value| -> Option<(f64, f64)> {
        let view = &shot["inspect"]["views"][0];
        Some((view["center"][0].as_f64()?, view["center"][1].as_f64()?))
    };
    let settle = |client: &mut Client| {
        client
            .call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))
            .map(|shot| center(&shot).ok_or("no view"))
    };
    let mut at = settle(client)??;
    client.call(
        "ui.scroll",
        json!({ "id": viewport, "dx": PROBE, "dy": PROBE }),
    )?;
    let probed = settle(client)??;
    // Fraction of the image per scrolled point, per axis (negative scrolls
    // move the view right and down).
    let rate = ((probed.0 - at.0) / PROBE, (probed.1 - at.1) / PROBE);
    check(
        rate.0 < 0.0 && rate.1 < 0.0,
        &format!("a scroll pans the view: {at:?} -> {probed:?}"),
    )?;
    at = probed;
    for _ in 0..6 {
        let miss = (target.0 - at.0, target.1 - at.1);
        if miss.0.abs() < TOLERANCE && miss.1.abs() < TOLERANCE {
            eprintln!("panned {viewport} to {at:.3?}");
            return Ok(());
        }
        let dx = (miss.0 / rate.0).clamp(-STEP_LIMIT, STEP_LIMIT);
        let dy = (miss.1 / rate.1).clamp(-STEP_LIMIT, STEP_LIMIT);
        client.call("ui.scroll", json!({ "id": viewport, "dx": dx, "dy": dy }))?;
        let next = settle(client)??;
        check(
            (next.0 - at.0).abs() + (next.1 - at.1).abs() > 1e-4,
            &format!("{viewport} no longer pans at {next:?} towards {target:?}"),
        )?;
        at = next;
    }
    Err(format!("{viewport} never reached {target:?}, stopped at {at:?}").into())
}

/// How much darker (0..255, mean over channels) `after` is than `before`
/// in the top tenth and the bottom quarter of the picture.
fn band_difference(before: &[u8], after: &[u8]) -> Result<(f64, f64), Box<dyn Error>> {
    band_change(after, before, |pixel| {
        pixel.iter().map(|&value| f64::from(value)).sum::<f64>() / 3.0
    })
}

/// The share of pixels that differ between two exports of the same size,
/// in the top tenth and the bottom quarter.
fn band_changed(before: &[u8], after: &[u8]) -> Result<(f64, f64), Box<dyn Error>> {
    let before = image::load_from_memory(before)?.to_rgb8();
    let after = image::load_from_memory(after)?.to_rgb8();
    check(
        before.dimensions() == after.dimensions(),
        "the exports have the same size",
    )?;
    let height = before.height();
    let band = |rows: std::ops::Range<u32>| {
        let (mut changed, mut count) = (0u64, 0u64);
        for y in rows {
            for x in 0..before.width() {
                changed += u64::from(after.get_pixel(x, y) != before.get_pixel(x, y));
                count += 1;
            }
        }
        changed as f64 / count.max(1) as f64
    };
    Ok((band(0..height / 10), band(height * 3 / 4..height)))
}

/// The mean change of `value` from `before` to `after` in the top tenth
/// and the bottom quarter of two exports of the same size.
fn band_change(
    before: &[u8],
    after: &[u8],
    value: impl Fn([u8; 3]) -> f64,
) -> Result<(f64, f64), Box<dyn Error>> {
    let before = image::load_from_memory(before)?.to_rgb8();
    let after = image::load_from_memory(after)?.to_rgb8();
    check(
        before.dimensions() == after.dimensions(),
        "the exports have the same size",
    )?;
    let height = before.height();
    let band = |rows: std::ops::Range<u32>| {
        let (mut sum, mut count) = (0.0, 0u64);
        for y in rows {
            for x in 0..before.width() {
                sum += value(after.get_pixel(x, y).0) - value(before.get_pixel(x, y).0);
                count += 1;
            }
        }
        sum / count.max(1) as f64
    };
    Ok((band(0..height / 10), band(height * 3 / 4..height)))
}

/// A `.cube` 3D LUT of `size` points per axis that swaps the channels:
/// (r, g, b) becomes (b, r, g). Generated here: no third-party LUT is used.
fn channel_swap_cube(size: usize) -> String {
    let mut cube = format!(
        "# Generated by cargo xtask control-demo (#81)\nTITLE \"Channel Swap\"\nLUT_3D_SIZE {size}\n"
    );
    let step = |index: usize| index as f64 / (size - 1) as f64;
    for b in 0..size {
        for g in 0..size {
            for r in 0..size {
                let (r, g, b) = (step(r), step(g), step(b));
                cube.push_str(&format!("{b:.6} {r:.6} {g:.6}\n"));
            }
        }
    }
    cube
}

/// Scrolls the Develop panel until the row of slider `id` (its label,
/// `reset.<setting id>`), or any other panel widget such as a heading
/// (`develop.section.<id>`), is fully in the window, so the screenshots
/// show it. Scrolls towards the widget, and stops with an error once a
/// scroll no longer moves the panel. A widget out of view is not listed, so
/// one not seen yet is looked for below first, then above once the panel
/// stops moving: with sections B (#264) the panel scrolls on 13", and a
/// heading's toggle may lie above the fold. "In the window" means above the
/// panel's bottom, the bottom of the side splitter: a status strip such as
/// the export's sits under the main area and shortens the panel, and a row
/// behind it can be neither seen nor clicked.
fn show_panel_row(client: &mut Client, id: &str) -> Result<(), Box<dyn Error>> {
    let rect = |widget: &Value| -> Option<(f64, f64)> {
        let rect = &widget["rect"];
        Some((rect["y"].as_f64()?, rect["height"].as_f64()?))
    };
    let target = match id.strip_prefix("slider.") {
        Some(setting) => format!("reset.{setting}"),
        None => id.to_owned(),
    };
    // Once a section toggled just before has finished moving: its closing
    // rows are listed until it is shut, and a scroll over one would miss.
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let mut last: Option<f64> = None;
    let mut unseen_dy = -300;
    let mut turned = false;
    for _ in 0..32 {
        let found = client.call("ui.widgets", json!({ "contains": "reset." }))?;
        let window = found["window"]["height"].as_f64().unwrap_or(0.0);
        let splitter = client.call("ui.widgets", json!({ "contains": "splitter.side" }))?;
        let height = splitter["widgets"]
            .as_array()
            .and_then(|widgets| {
                widgets
                    .iter()
                    .find(|widget| widget["id"] == "splitter.side")
            })
            .and_then(rect)
            .map_or(window, |(y, h)| (y + h).min(window));
        let mut widgets = found["widgets"].as_array().cloned().unwrap_or_default();
        if !target.starts_with("reset.") {
            let own = client.call("ui.widgets", json!({ "contains": target.as_str() }))?;
            widgets.extend(own["widgets"].as_array().cloned().unwrap_or_default());
        }
        let shown =
            |widget: &Value| rect(widget).is_some_and(|(y, h)| y >= 0.0 && y + h < height - 8.0);
        let place = widgets
            .iter()
            .find(|widget| widget["id"] == target.as_str())
            .and_then(rect);
        if widgets
            .iter()
            .any(|widget| widget["id"] == target.as_str() && shown(widget))
        {
            return Ok(());
        }
        // A scroll that left the widget where it was: the panel is at its
        // limit (or the widget is not laid out at all).
        if let (Some((y, _)), Some(before)) = (place, last)
            && (y - before).abs() < 0.5
        {
            return Err(format!("{id} is at y {y} and the panel no longer scrolls").into());
        }
        last = place.map(|(y, _)| y);
        // Below the window (or not known yet): scroll the panel up; above
        // it: down.
        let dy = match place {
            Some((y, _)) if y < 0.0 => 300,
            Some(_) => -300,
            None => unseen_dy,
        };
        // Over a label (labels do not take scrolls) near the window's
        // middle: a status message's bar can cover the panel's last rows,
        // and a scroll there would go to the bar (#204).
        let over = widgets
            .iter()
            .filter(|widget| shown(widget))
            .min_by(|a, b| {
                let off = |widget: &Value| {
                    let label = widget["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("reset."));
                    let distance =
                        rect(widget).map_or(f64::MAX, |(y, h)| (y + h / 2.0 - height / 2.0).abs());
                    (!label, distance)
                };
                let (a, b) = (off(a), off(b));
                a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
            })
            .and_then(|widget| widget["id"].as_str().map(str::to_owned))
            .ok_or("no Develop panel label in view")?;
        let at = |client: &mut Client| -> Result<Option<f64>, Box<dyn Error>> {
            let list = client.call("ui.widgets", json!({ "contains": over.as_str() }))?;
            Ok(list["widgets"]
                .as_array()
                .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == over.as_str()))
                .and_then(rect)
                .map(|(y, _)| y))
        };
        let from = at(client)?;
        client.call("ui.scroll", json!({ "id": over, "dx": 0, "dy": dy }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        // Not found and the panel at its end: look the other way, once.
        if place.is_none() {
            let to = at(client)?;
            let stuck = matches!((from, to), (Some(a), Some(b)) if (a - b).abs() < 0.5);
            if stuck {
                if turned {
                    return Err(format!("{id} is not in the Develop panel").into());
                }
                unseen_dy = -unseen_dy;
                turned = true;
            }
        }
    }
    Err(format!("{id} never scrolled into view").into())
}

/// Exports the open photo into a new `folder` and returns the JPEG's bytes.
/// `size` is `original` or a long edge in pixels.
fn export_once(client: &mut Client, folder: &Path, size: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    export_with(client, folder, json!({ "size": size }))
}

/// [`export_once`] with `export.start`'s parameters. The template is
/// `{original}` unless `start` names one, so the file lands directly in
/// `folder` whatever the dialog remembers from earlier steps (#298), and
/// output sharpening is off unless `start` names a `sharpen` choice, so
/// the pixels are the render's (#300).
fn export_with(
    client: &mut Client,
    folder: &Path,
    mut start: Value,
) -> Result<Vec<u8>, Box<dyn Error>> {
    if let Some(choices) = start.as_object_mut() {
        choices
            .entry("template")
            .or_insert_with(|| json!("{original}"));
        if !choices.keys().any(|key| key.starts_with("sharpen")) {
            choices.insert("sharpen".to_owned(), json!("off"));
        }
    }
    fs::create_dir_all(folder)?;
    client.execute("export.open", json!({}))?;
    client.execute(
        "export.choose_folder",
        json!({ "path": folder.to_str().ok_or("the export path is not UTF-8")? }),
    )?;
    let started = Instant::now();
    client.execute("export.start", start)?;
    let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
    loop {
        let inspect = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        let export = &inspect["inspect"]["export"];
        if export["running"] == false && export["dialog_open"] == false {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("the export did not finish: {export}").into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let written: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    check(
        written.len() == 1,
        &format!("the export wrote one file into {}", folder.display()),
    )?;
    check_jpeg(&written[0])?;
    eprintln!(
        "exported {} in {:.0} ms",
        written[0].display(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(fs::read(&written[0])?)
}

/// The descriptive metadata `info_edit` stored is embedded in the export:
/// the title and keyword in XMP and IPTC, the city in UTF-8.
fn check_embedded(path: &Path) -> Result<(), Box<dyn Error>> {
    let bytes = fs::read(path)?;
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
    check(
        has(b"http://ns.adobe.com/xap/1.0/\0") && has(b"Photoshop 3.0\0"),
        "the export has XMP and IPTC",
    )?;
    check(
        has(DEMO_TITLE.as_bytes()) && has(DEMO_KEYWORD.as_bytes()) && has(DEMO_CITY.as_bytes()),
        "the export embeds the title, keyword and city",
    )
}

/// Whether `mount` lists a volume mounted at `path`.
fn mounted_at(path: &Path) -> bool {
    Command::new("mount")
        .output()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout).contains(&format!(" on {} (", path.display()))
        })
        .unwrap_or(false)
}

/// The widget `id` as `ui.widgets` lists it: it is laid out and visible.
fn widget(client: &mut Client, id: &str) -> Result<Value, Box<dyn Error>> {
    let widgets = client.call("ui.widgets", json!({ "contains": id }))?;
    widgets["widgets"]
        .as_array()
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
        .cloned()
        .ok_or_else(|| format!("no widget {id}").into())
}

fn half_zoom(client: &mut Client) -> Result<f64, Box<dyn Error>> {
    let view = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let zoom = number(&view["inspect"]["render"]["view"]["zoom"]).ok_or("no zoom")?;
    check(
        (zoom - 0.5).abs() < 1e-6,
        "1:2 shows the photo at half size",
    )?;
    Ok(zoom)
}

/// A non-empty file that starts and ends like a JPEG.
fn check_jpeg(path: &Path) -> Result<(), Box<dyn Error>> {
    let bytes = fs::read(path)?;
    check(
        bytes.len() > 1024 && bytes.starts_with(&[0xff, 0xd8]) && bytes.ends_with(&[0xff, 0xd9]),
        &format!("{} is a JPEG", path.display()),
    )
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64()
}

fn check(condition: bool, what: &str) -> Result<(), Box<dyn Error>> {
    if condition {
        Ok(())
    } else {
        Err(format!("check failed: {what}").into())
    }
}

/// The screenshot is a PNG of the reported size with real content: not one
/// flat colour, and with a bright developed photo in it.
fn check_image(path: &Path, shot: &Value) -> Result<(), Box<dyn Error>> {
    let decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    let mut reader = decoder.read_info()?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("the screenshot is too large")?
    ];
    let info = reader.next_frame(&mut pixels)?;
    check(
        Some(u64::from(info.width)) == shot["width"].as_u64()
            && Some(u64::from(info.height)) == shot["height"].as_u64(),
        "the screenshot has the reported size",
    )?;
    check(
        info.width > 0 && info.height > 0,
        "the screenshot is not empty",
    )?;
    let channels = info.color_type.samples();
    let pixels = &pixels[..info.buffer_size()];
    let first = &pixels[..channels];
    let varied = pixels.chunks_exact(channels).any(|pixel| pixel != first);
    check(varied, "the screenshot is not a single colour")?;
    Ok(())
}

/// A control-channel connection.
struct Client {
    token: String,
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
    next_id: u64,
}

impl Client {
    /// Waits for the app to write `control.json`, then connects.
    fn connect(app: &mut App, dir: &Path) -> Result<Self, Box<dyn Error>> {
        let info_path = dir.join("control.json");
        let deadline = Instant::now() + LAUNCH_TIMEOUT;
        loop {
            if let Some(status) = app.child.try_wait()? {
                return Err(format!("the app exited before opening the channel: {status}").into());
            }
            if let Ok(client) = Self::open(&info_path) {
                return Ok(client);
            }
            if Instant::now() > deadline {
                return Err("the app did not open the control channel".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Connects to the app that wrote `info_path` (`DIR/control.json`).
    fn open(info_path: &Path) -> Result<Self, Box<dyn Error>> {
        let info: Value = serde_json::from_str(&fs::read_to_string(info_path)?)?;
        let port = info["port"]
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .ok_or("control.json has no port")?;
        let token = info["token"]
            .as_str()
            .ok_or("control.json has no token")?
            .to_string();
        let stream = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        // The server answers within each request's timeout plus a grace.
        stream.set_read_timeout(Some(Duration::from_millis(SETTLE_TIMEOUT_MS + 30_000)))?;
        eprintln!("connected to the control channel on 127.0.0.1:{port}");
        Ok(Self {
            token,
            reader: BufReader::new(stream.try_clone()?),
            writer: BufWriter::new(stream),
            next_id: 1,
        })
    }

    fn execute(&mut self, id: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.call("commands.execute", json!({ "id": id, "params": params }))
    }

    /// Waits for the frame and render to settle, saves `DIR/{name}.png`,
    /// checks the image and returns the answer (with its `inspect`).
    fn screenshot(&mut self, name: &str) -> Result<Value, Box<dyn Error>> {
        let shot = self.call(
            "ui.screenshot",
            json!({ "name": format!("{name}.png"), "timeout_ms": SETTLE_TIMEOUT_MS }),
        )?;
        let path = PathBuf::from(shot["path"].as_str().ok_or("the screenshot has no path")?);
        eprintln!(
            "screenshot {} ({}x{}): settle {} ms, capture {} ms, encode {} ms",
            path.display(),
            shot["width"],
            shot["height"],
            shot["settle_ms"],
            shot["capture_ms"],
            shot["encode_ms"],
        );
        check_image(&path, &shot)?;
        Ok(shot)
    }

    /// Clicks the zoom-bar button labelled `label`, found by role and label
    /// in `ui.widgets`; returns its widget id.
    fn click_button(&mut self, label: &str) -> Result<String, Box<dyn Error>> {
        let widgets = self.call("ui.widgets", json!({ "role": "button" }))?;
        let id = widgets["widgets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|widget| widget["label"] == label)
            .and_then(|widget| widget["id"].as_str())
            .ok_or_else(|| format!("no `{label}` button in ui.widgets"))?
            .to_string();
        self.call("ui.click", json!({ "id": id }))?;
        Ok(id)
    }

    /// Fails when `ui.widgets` lists interactive elements on `screen`
    /// without an accessible role or label.
    fn check_labelled(&mut self, screen: &str) -> Result<(), Box<dyn Error>> {
        let widgets = self.call("ui.widgets", json!({}))?;
        let unlabelled = widgets["unlabelled"]
            .as_array()
            .ok_or("ui.widgets has no `unlabelled` list")?;
        check(
            unlabelled.is_empty(),
            &format!("every control in {screen} has a role and a label: {unlabelled:?}"),
        )
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "id": id, "token": self.token, "method": method, "params": params });
        writeln!(self.writer, "{request}")?;
        self.writer.flush()?;
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err(format!("{method}: the app closed the connection").into());
        }
        let response: Value = serde_json::from_str(&line)?;
        if response["id"] != json!(id) {
            return Err(format!("{method}: answer to another request: {line}").into());
        }
        if response["ok"] == json!(true) {
            Ok(response["result"].clone())
        } else {
            Err(format!("{method}: {}", response["error"]).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_parse() {
        let parse = |arguments: &[&str]| {
            Options::parse(arguments.iter().map(|argument| argument.to_string()))
        };
        assert_eq!(parse(&[]), Ok(Options::default()));
        assert_eq!(
            parse(&["--no-build", "--keep-open", "--folder", "/photos"]),
            Ok(Options {
                no_build: true,
                debug: false,
                keep_open: true,
                folder: Some(PathBuf::from("/photos")),
                only: None,
            })
        );
        assert_eq!(
            parse(&["--only", "offline"]).map(|options| options.only),
            Ok(Some("offline".to_owned()))
        );
        assert_eq!(
            parse(&["--only", "relink"]).map(|options| options.only),
            Ok(Some("relink".to_owned()))
        );
        assert_eq!(
            parse(&["--only", "import"]).map(|options| options.only),
            Ok(Some("import".to_owned()))
        );
        assert_eq!(
            parse(&["--only", "folder-sync"]).map(|options| options.only),
            Ok(Some("folder-sync".to_owned()))
        );
        assert_eq!(
            parse(&["--only", "lightroom-offline"]).map(|options| options.only),
            Ok(Some("lightroom-offline".to_owned()))
        );
        assert_eq!(
            parse(&["--only", "nef"]).map(|options| options.only),
            Ok(Some("nef".to_owned()))
        );
        assert_eq!(
            parse(&["--only", "tiers"]).map(|options| options.only),
            Ok(Some("tiers".to_owned()))
        );
        assert_eq!(
            parse(&["--only", "export-profiles"]).map(|options| options.only),
            Ok(Some("export-profiles".to_owned()))
        );
        assert!(parse(&["--only", "develop"]).is_err());
        assert_eq!(
            parse(&["--folder=/photos"]).map(|options| options.folder),
            Ok(Some(PathBuf::from("/photos")))
        );
        assert!(parse(&["--folder"]).is_err());
        assert!(parse(&["--release"]).is_err());
        assert_eq!(parse(&["--debug"]).map(|options| options.debug), Ok(true));
        assert_eq!(parse(&[]).map(|options| options.debug), Ok(false));
    }

    #[test]
    fn step_summary() {
        let steps = Steps::new();
        {
            let _develop = steps.start("03 develop");
            steps.time("masks", || Ok(())).unwrap();
            let failed: Result<(), _> = steps.time("lut", || Err("failed".into()));
            assert!(failed.is_err());
        }
        steps.time("01 library", || Ok(())).unwrap();
        let names: Vec<String> = steps
            .done
            .borrow()
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        assert_eq!(
            names,
            [
                "03 develop/masks",
                "03 develop/lut",
                "03 develop",
                "01 library"
            ]
        );
        assert!(steps.open.borrow().is_empty());

        let secs = Duration::from_secs;
        let done = [
            ("01 library".to_owned(), secs(5)),
            ("03 develop/masks".to_owned(), secs(10)),
            ("03 develop/lut".to_owned(), secs(30)),
            ("03 develop".to_owned(), secs(50)),
            ("build".to_owned(), secs(40)),
        ];
        let table = summary_table(&done, secs(100));
        assert_eq!(
            table,
            "step times (whole run 100.0 s):\n\
             \x20 03 develop            50.0 s   50.0 %\n\
             \x20   lut                 30.0 s   30.0 %\n\
             \x20   masks               10.0 s   10.0 %\n\
             \x20 build                 40.0 s   40.0 %\n\
             \x20 01 library             5.0 s    5.0 %\n\
             \x20 outside the steps      5.0 s    5.0 %"
        );
    }
}
