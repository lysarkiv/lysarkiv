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
//!    `08-graphite-develop.png`, `08-warm-develop.png`, `08-warm-crop.png`
//!    and `08-warm-library.png`: Graphite is the default theme (#94);
//!    `ui.theme` switches to Warm live (Develop with the histogram and
//!    black & white, the crop tool, the Library) and back; the renderer's
//!    surround beside the photo follows, and the export is byte-identical
//!    in either theme; `08-larger-text-develop.png`: Settings window’s Appearance section ▸
//!    Larger Text (#264) sets the type one step larger, live, and off again;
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
//!    step (#140); undo and redo move it back and forth. That photo is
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
//! 7. `07-survey-12.png`: Survey (#132), twelve photos (the fixtures
//!    hard-linked into `survey/`, one of them edited, in the first launch)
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
/// their own step and folder ([`support_tiers`]), so the indices, counts,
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
const DEFAULT_COLLAPSED: [&str; 14] = [
    "lut",
    "transform",
    "lens",
    "effects",
    "tone_curve",
    "color_grading",
    "calibration",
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
    /// Run only this step (`offline`, `relink`, `import`,
    /// `lightroom-offline`, `lightroom-reference`, `presets-help`, `nef`,
    /// `tiers`, `remove-photos`, `export-profiles`, `settings` or
    /// `appearance`), in one launch, or `relaunch` (step 09: a launch that
    /// leaves Develop open and one that reopens it, #315).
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
                    if !matches!(
                        step.as_str(),
                        "offline"
                            | "relink"
                            | "import"
                            | "lightroom-offline"
                            | "lightroom-reference"
                            | "presets-help"
                            | "nef"
                            | "tiers"
                            | "export-profiles"
                            | "relaunch"
                            | "settings"
                            | "appearance"
                            | "info-overlay"
                            | "remove-photos"
                    ) {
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
    write_synthetic_profiles(&profile_dir)?;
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
        Some(seed_outdated(&folder, &dir.join("catalog.sqlite3"))?)
    } else {
        None
    };
    // The dynamic range step's own folder and catalog (#174).
    let dynamic_range_folder = if options.folder.is_none() {
        Some(seed_dynamic_range(&folder, &dir)?)
    } else {
        None
    };
    // The Lightroom reference step's own folder and catalogs (#185).
    let reference = if options.folder.is_none() {
        Some(seed_lightroom_reference(&folder, &dir)?)
    } else {
        None
    };
    // Without a folder, the app reopens where the last launch on the
    // catalog left off (#315).
    let launch_with =
        |log: &Path, catalog: &Path, folder: Option<&Path>| -> Result<App, Box<dyn Error>> {
            eprintln!("launching {} (log: {})", binary.display(), log.display());
            let child = Command::new(&binary)
                .current_dir(root)
                .arg("--control")
                .arg(&dir)
                .arg("--catalog")
                .arg(catalog)
                // Never the user's presets folder (#188).
                .arg("--presets-root")
                .arg(dir.join("presets"))
                .args(folder)
                .env_remove("PHOTO_WORKFLOW_CONTROL")
                // Never the machine's Adobe or VSCO profiles (#254).
                .env(camera_profiles::ENV_DIRS, &profile_dir)
                // Help's pages are recorded, never opened in a browser (#255).
                .env("PHOTO_WORKFLOW_NO_OPEN", "1")
                .env("PHOTO_WORKFLOW_PREFERENCES", dir.join("preferences"))
                // Move to Trash moves into the demo's folder, never the
                // user's Trash (#316).
                .env("PHOTO_WORKFLOW_TRASH_DIR", dir.join("trash"))
                .stdout(Stdio::null())
                .stderr(File::create(log)?)
                .spawn()?;
            Ok(App {
                child,
                quit: None,
                log: log.to_path_buf(),
                budget: quit_budget(&binary),
            })
        };
    let launch_on =
        |log: &Path, catalog: &Path, folder: &Path| launch_with(log, catalog, Some(folder));
    // The Lightroom offline import's own catalog, folder and volume
    // (#227 step 5): nothing another step catalogues.
    let offline_import = dir.join("lightroom-offline");
    let launch_offline_import = |log: &Path| -> Result<App, Box<dyn Error>> {
        let _ = fs::remove_file(dir.join("control.json"));
        let start = offline_import.join("start");
        fs::create_dir_all(&start)?;
        launch_on(log, &offline_import.join("catalog.sqlite3"), &start)
    };
    if options.only.as_deref() == Some("lightroom-offline") {
        let log = dir.join("app-lightroom-offline.log");
        let mut app = launch_offline_import(&log)?;
        let result = steps.time("lightroom-offline", || {
            lightroom_offline(&mut app, &dir, &offline_import, &root.join(FIXTURES))
                .and_then(|()| app.stop())
        });
        app.stop()?;
        if result.is_err() {
            eprintln!("app log: {}", log.display());
        }
        return result;
    }
    if options.only.as_deref() == Some("lightroom-reference") {
        let (photos, catalog) = reference
            .as_ref()
            .ok_or("the Lightroom reference step needs the RAW fixtures, not --folder")?;
        let log = dir.join("app-lightroom-reference.log");
        let _ = fs::remove_file(dir.join("control.json"));
        let mut app = launch_on(&log, &dir.join(REFERENCE_CATALOG), photos)?;
        let result = steps.time("12 lightroom reference", || {
            lightroom_reference(&mut app, &dir, catalog).and_then(|()| app.stop())
        });
        app.stop()?;
        if result.is_err() {
            eprintln!("app log: {}", log.display());
        }
        return result;
    }
    // Delete Rejected Photos… (#316) on its own catalog and on copies of
    // the fixtures, never the fixtures (or their links) themselves.
    let removal = dir.join("remove-photos");
    let launch_removal = |log: &Path| -> Result<App, Box<dyn Error>> {
        let _ = fs::remove_file(dir.join("control.json"));
        let shoot = copy_removal_fixtures(&root.join(FIXTURES), &removal.join("Shoot"))?;
        launch_on(log, &removal.join("catalog.sqlite3"), &shoot)
    };
    if options.only.as_deref() == Some("remove-photos") {
        let log = dir.join("app-remove-photos.log");
        let mut app = launch_removal(&log)?;
        let result = steps.time("remove-photos", || {
            remove_photos(&mut app, &dir, &removal.join("Shoot")).and_then(|()| app.stop())
        });
        app.stop()?;
        if result.is_err() {
            eprintln!("app log: {}", log.display());
        }
        return result;
    }
    let launch = |log: &Path| launch_on(log, &dir.join("catalog.sqlite3"), &folder);
    // Step 09's launch: no folder, so the last session reopens (#315).
    let reopen = |log: &Path| {
        let _ = fs::remove_file(dir.join("control.json"));
        launch_with(log, &dir.join("catalog.sqlite3"), None)
    };
    let mut log = dir.join("app.log");
    let mut app = launch(&log)?;
    if options.only.as_deref() == Some("relaunch") {
        let mut result = steps.time("09 leave develop", || {
            leave_develop(&mut app, &dir, &folder).and_then(|()| app.stop())
        });
        if result.is_ok() {
            log = dir.join("app-relaunched.log");
            app = reopen(&log)?;
            result = steps.time("09 relaunched", || {
                relaunched(&mut app, &dir, &folder, steps).and_then(|()| app.stop())
            });
        }
        app.stop()?;
        if result.is_err() {
            eprintln!("app log: {}", log.display());
        }
        return result;
    }
    if let Some(step) = options.only.as_deref() {
        let result = steps.time(step, || {
            only_step(&mut app, &dir, &folder, step).and_then(|()| app.stop())
        });
        app.stop()?;
        if result.is_err() {
            eprintln!("app log: {}", log.display());
        }
        return result;
    }
    // Each launch's step ends by quitting the app, timed by `stop` (#234).
    let mut result = demo(&mut app, &dir, &export, &folder, outdated.as_deref(), steps)
        .and_then(|()| app.stop());
    if result.is_ok() {
        // The second launch on the same catalog (#160), without a folder:
        // it reopens where the first left off (#315).
        log = dir.join("app-relaunched.log");
        app = reopen(&log)?;
        result = steps.time("09 relaunched", || {
            relaunched(&mut app, &dir, &folder, steps).and_then(|()| app.stop())
        });
    }
    if let (true, Some(dynamic_range_folder)) = (result.is_ok(), &dynamic_range_folder) {
        // The third launch, on the synthesised DR 200 % copy (#174).
        log = dir.join("app-dynamic-range.log");
        let _ = fs::remove_file(dir.join("control.json"));
        app = launch_on(&log, &dir.join(DYNAMIC_RANGE_CATALOG), dynamic_range_folder)?;
        result = steps.time("10 dynamic range", || {
            dynamic_range(&mut app, &dir).and_then(|()| app.stop())
        });
    }
    if let (true, Some((photos, catalog))) = (result.is_ok(), &reference) {
        // The fourth launch, on a folder imported from a synthetic
        // Lightroom catalog with previews (#185).
        log = dir.join("app-lightroom-reference.log");
        let _ = fs::remove_file(dir.join("control.json"));
        app = launch_on(&log, &dir.join(REFERENCE_CATALOG), photos)?;
        result = steps.time("12 lightroom reference", || {
            lightroom_reference(&mut app, &dir, catalog).and_then(|()| app.stop())
        });
    }
    if result.is_ok() {
        // Delete Rejected Photos… and Move to Trash on copies (#316).
        log = dir.join("app-remove-photos.log");
        app = launch_removal(&log)?;
        result = steps.time("remove-photos", || {
            remove_photos(&mut app, &dir, &removal.join("Shoot")).and_then(|()| app.stop())
        });
    }
    if result.is_ok() {
        // The fifth launch: a Lightroom catalog with a root on a volume
        // that is not connected (#227 step 5).
        log = dir.join("app-lightroom-offline.log");
        app = launch_offline_import(&log)?;
        result = steps.time("lightroom-offline", || {
            lightroom_offline(&mut app, &dir, &offline_import, &root.join(FIXTURES))?;
            if options.keep_open {
                Ok(())
            } else {
                app.stop()
            }
        });
    }
    if result.is_ok() {
        eprintln!("control demo passed; screenshots in {}", dir.display());
    }
    if result.is_err() {
        // Kills an app the failed step left running.
        let _ = app.stop();
        eprintln!("app log: {}", log.display());
    } else if options.keep_open {
        eprintln!(
            "the app is still running; drive it with `cargo xtask control {} METHOD [PARAMS]`",
            dir.display()
        );
    }
    result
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
        eprintln!("step {}: {:.1} s", self.name, took.as_secs_f64());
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

fn demo(
    app: &mut App,
    dir: &Path,
    export: &Path,
    folder: &Path,
    outdated: Option<&str>,
    steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    let library_step = steps.start("01 library");
    let mut client = Client::connect(app, dir)?;
    // A 13" MacBook's window (#106).
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;

    // 1. The Library.
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &settled["inspect"]["library"];
    eprintln!(
        "library settled in {} ms: {} photos, first thumbnail {} ms",
        settled["settle_ms"], library["photos"], library["first_thumbnail_ms"]
    );
    let window = &settled["inspect"]["window"];
    let scale = number(&window["scale_factor"]).unwrap_or(1.0);
    eprintln!(
        "window {:.0}x{:.0} logical px",
        number(&window["width"]).unwrap_or(0.0) / scale,
        number(&window["height"]).unwrap_or(0.0) / scale,
    );
    let photos = library["photos"].as_u64().unwrap_or(0);
    check(photos >= 1, "the folder has photos")?;
    check(
        settled["inspect"]["mode"] == "library",
        "the folder opens in the Library",
    )?;
    // The status is the Library's own, not Develop's before a photo opens.
    let status = settled["inspect"]["status"].as_str().unwrap_or_default();
    eprintln!("status: {status}");
    check(
        status == library["status"] && !status.is_empty() && status != "No photo open",
        "the Library reports its own status",
    )?;
    client.screenshot("01-library")?;
    client.check_labelled("the Library")?;
    steps.time("info", || info(&mut client))?;
    steps.time("lightroom", || {
        lightroom(&mut client, &dir.join("lightroom"))
    })?;
    drop(library_step);

    // 2. Culling: pick and rate the first photo, reject the second.
    let culling_step = steps.start("02 culling");
    if photos >= 2 {
        client.execute("library.select", json!({ "index": 1 }))?;
        client.execute("cull.flag", json!({ "flag": "reject" }))?;
        let rejected = client.call("ui.inspect", json!({}))?;
        check(
            rejected["library"]["culling"]["flag"] == "reject",
            "the second photo is rejected",
        )?;
    }
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("cull.flag", json!({ "flag": "pick" }))?;
    client.execute("cull.rate", json!({ "stars": 4 }))?;
    let culled = client.screenshot("02-culled")?;
    let culling = &culled["inspect"]["library"]["culling"];
    eprintln!("culled: {culling}");
    check(
        culling["flag"] == "pick" && culling["rating"] == 4,
        "the first photo is picked with four stars",
    )?;
    steps.time("filter", || filter(&mut client, photos))?;
    steps.time("collections", || collections(&mut client, photos, folder))?;
    steps.time("folders", || folders(&mut client, photos, folder, dir))?;
    steps.time("keywords", || keywords(&mut client, photos, folder, dir))?;
    steps.time("smart_collections", || {
        smart_collections(&mut client, folder)
    })?;
    drop(culling_step);
    steps.time("relink", || relink(&mut client, photos, folder, dir))?;
    steps.time("import", || import(&mut client, photos, folder, dir))?;
    steps.time("import copy", || {
        import_copy(&mut client, photos, folder, dir)
    })?;

    // 3. Develop.
    let develop_step = steps.start("03 develop");
    let open_step = steps.start("open");
    client.execute("library.open", json!({}))?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let render = &opened["inspect"]["render"];
    eprintln!(
        "opened {} in {} ms on {}; first frame {} ms",
        opened["inspect"]["file"],
        opened["settle_ms"],
        render["adapter"],
        render["timings"]["first_frame_ms"],
    );
    check(
        opened["inspect"]["mode"] == "develop",
        "the photo opens in Develop",
    )?;
    let started = Instant::now();
    client.execute(
        "develop.set",
        json!({ "light.exposure": EXPOSURE, "light.contrast": CONTRAST }),
    )?;
    let edited = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let edit_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "exposure {EXPOSURE:+} EV, contrast {CONTRAST:+} settled in {} ms (round trip {edit_ms:.0} ms)",
        edited["settle_ms"]
    );

    // The zoom bar's buttons have widget ids: click "1:2" and back to "Fit"
    // by id, as a person would, to show pointer input reaching the real UI.
    let half = client.click_button("1:2")?;
    eprintln!("clicked {half}: zoom {:.3}", half_zoom(&mut client)?);
    let fit = client.click_button("Fit")?;
    let view = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let fit_zoom = number(&view["inspect"]["render"]["view"]["zoom"]).ok_or("no zoom")?;
    eprintln!("clicked {fit}: zoom {fit_zoom:.3}");
    check(fit_zoom < 0.5, "Fit zooms out from 1:2")?;
    scroll_pans(&mut client, "develop.viewport", None)?;
    zoom_glides(&mut client)?;
    let slider = client.call("ui.widgets", json!({ "contains": "slider.light.exposure" }))?;
    check(
        slider["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.len() == 1),
        "the exposure slider has a widget id",
    )?;
    client.check_labelled("Develop")?;

    let shot = client.screenshot("03-develop")?;
    let inspect = &shot["inspect"];
    let render = &inspect["render"];
    eprintln!(
        "render: {} on {}; decode {} ms, draft {} ms, fit {} ms, first frame {} ms; frames {} (mean {} ms), offscreen {}; window visible: {}",
        render["status"],
        render["adapter"],
        render["timings"]["decode_ms"],
        render["timings"]["draft_ready_ms"],
        render["timings"]["fit_ready_ms"],
        render["timings"]["first_frame_ms"],
        inspect["frames"]["rendered"]["count"],
        inspect["frames"]["rendered"]["mean_ms"],
        inspect["frames"]["offscreen"],
        inspect["window"]["visible"],
    );
    check(render["renderer"] == "gpu", "the GPU renderer runs")?;
    check(render["status"] == "settled", "the render settled")?;
    check(
        render["view"]["quality"] == "settled",
        "the settled frame is on screen",
    )?;
    check(
        inspect["controls"]["light.exposure"].as_f64() == Some(EXPOSURE)
            && inspect["controls"]["light.contrast"].as_f64() == Some(CONTRAST),
        "exposure is +1 EV and contrast +20",
    )?;
    check(
        inspect["library"]["culling"]["flag"] == "pick",
        "Develop shows the open photo's culling",
    )?;
    check(
        number(&render["timings"]["first_frame_ms"]).is_some_and(|ms| ms > 0.0),
        "the first frame time is reported",
    )?;
    check(
        number(&inspect["frames"]["rendered"]["count"]).is_some_and(|count| count > 0.0),
        "frames were rendered",
    )?;
    check(
        number(&shot["settle_ms"]).is_some_and(|ms| ms < SETTLE_TIMEOUT_MS as f64),
        "the screenshot settled within its timeout",
    )?;
    drop(open_step);
    steps.time("panels", || panels(&mut client))?;
    steps.time("panes", || panes(&mut client))?;

    // The crop tool's controls are labelled too; Cancel leaves no step.
    let crop_step = steps.start("crop");
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    let develop_fit =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    client.execute("crop.toggle", json!({}))?;
    let crop = client.call("ui.widgets", json!({}))?;
    check(
        crop["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.iter().any(|widget| widget["id"] == "crop.done")),
        "the crop tool is open",
    )?;
    client.check_labelled("the crop tool")?;
    crop_view(&mut client, &develop_fit)?;
    straighten_ruler(&mut client)?;
    crop_zoomed_ruler(&mut client)?;
    client.execute("crop.cancel", json!({}))?;
    drop(crop_step);
    steps.time("crop_panel", || crop_panel(&mut client))?;
    steps.time("guided_perspective", || guided_perspective(&mut client))?;
    steps.time("reset_all", || reset_all(&mut client))?;
    steps.time("perspective", || {
        perspective(&mut client, &dir.join("perspective"))
    })?;
    steps.time("lens_profile", || {
        lens_profile(&mut client, &dir.join("lens"), folder)
    })?;
    steps.time("crop_lens_and_reset_geometry", || {
        crop_lens_and_reset_geometry(&mut client)
    })?;
    steps.time("sharpening", || {
        sharpening(&mut client, &dir.join("sharpening"))
    })?;
    steps.time("presence", || presence(&mut client, &dir.join("presence")))?;
    steps.time("vignetting", || {
        vignetting(&mut client, &dir.join("vignetting"))
    })?;
    steps.time("grain", || grain(&mut client, &dir.join("grain")))?;
    steps.time("defringe", || defringe(&mut client, &dir.join("defringe")))?;
    steps.time("black_white", || {
        black_white(&mut client, &dir.join("black-white"))
    })?;
    steps.time("colour_mixer", || {
        colour_mixer(&mut client, &dir.join("colour-mixer"))
    })?;
    steps.time("camera_profile", || {
        camera_profile(&mut client, &dir.join("camera-profile"))
    })?;
    steps.time("lut", || lut(&mut client, &dir.join("lut")))?;
    steps.time("tone_curve", || {
        tone_curve(&mut client, &dir.join("tone-curve"))
    })?;
    steps.time("colour_grading", || {
        colour_grading(&mut client, &dir.join("colour-grading"))
    })?;
    steps.time("presets", || presets(&mut client, &dir.join("presets")))?;
    steps.time("preset_import", || {
        preset_import(
            &mut client,
            &dir.join("preset-import"),
            &dir.join("presets"),
        )
    })?;
    steps.time("preset_formats", || {
        preset_formats(
            &mut client,
            &dir.join("preset-formats"),
            &dir.join("presets"),
        )
    })?;
    steps.time("help_menu", || help_menu(&mut client, &dir.join("help")))?;
    steps.time("clipping", || clipping(&mut client, &dir.join("clipping")))?;
    steps.time("spots", || spots(&mut client, &dir.join("spots")))?;
    steps.time("masks", || masks(&mut client, &dir.join("masks")))?;
    steps.time("mask_tool", || {
        mask_tool(&mut client, &dir.join("mask-tool"))
    })?;
    steps.time("appearance", || {
        appearance(&mut client, &dir.join("appearance"))
    })?;
    steps.time("settings", || app_settings(&mut client))?;
    drop(develop_step);

    // 4. Export the open photo to the demo's directory.
    let export_step = steps.start("04 export");
    client.execute("export.open", json!({}))?;
    client.execute(
        "export.choose_folder",
        json!({ "path": export.to_str().ok_or("the export path is not UTF-8")? }),
    )?;
    let dialog = client.screenshot("04-export-dialog")?;
    let state = &dialog["inspect"]["export"];
    check(state["dialog_open"] == true, "the export dialog is open")?;
    client.check_labelled("the export dialog")?;
    check(
        state["problem"] == "",
        &format!("the export dialog has no problem ({})", state["problem"]),
    )?;
    let started = Instant::now();
    // The dialog's default size; the perspective step exported others.
    client.execute("export.start", json!({ "size": "2048" }))?;
    let done = client.screenshot("05-exported")?;
    let state = &done["inspect"]["export"];
    eprintln!(
        "exported in {:.0} ms: {}",
        started.elapsed().as_secs_f64() * 1000.0,
        state["status"]
    );
    check(state["running"] == false, "the export finished")?;
    let written: Vec<PathBuf> = fs::read_dir(export)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    check(written.len() == 1, "the export wrote one file")?;
    check_jpeg(&written[0])?;
    check_embedded(&written[0])?;
    eprintln!("wrote {}", written[0].display());
    drop(export_step);
    // Export profiles and path templates (#298).
    steps.time("export-profiles", || {
        export_profiles(
            &mut client,
            &dir.join("export-profiles"),
            &dir.join("presets"),
        )
    })?;

    // The Nikon Z 50's NEFs (#274).
    steps.time("nef", || nikon_nef(&mut client, &dir.join("nef"), folder))?;
    // The support tiers (#275), in a folder of their own.
    steps.time("tiers", || {
        support_tiers(&mut client, &dir.join("tiers"), folder)
    })?;

    if let Some(name) = outdated {
        let _process_step = steps.start("03 process");
        update_process(&mut client, photos, name)?;
        if photos >= 3 {
            presence_on_older_process(&mut client, photos, &dir.join("presence-process-7"))?;
        }
    }

    // 6. Compare, then the Loupe.
    if photos >= 2 {
        steps.time("06 compare", || compare(&mut client))?;
        steps.time("11 loupe", || loupe(&mut client))?;
        steps.time("11 info overlay", || info_overlay(&mut client))?;
    }

    // 7. Survey's folder; the second launch surveys it.
    steps.time("07 survey folder", || {
        survey_folder(&mut client, folder, dir)
    })?;

    // 8. Offline previews on a disk image standing in for a share.
    steps.time("offline", || offline_previews(&mut client, folder, dir))?;

    // Leave the panes resized for the next launch to remember (#160).
    client.execute("view.develop", json!({}))?;
    for (pane, size) in [("side", REMEMBERED_SIDE), ("filmstrip", REMEMBERED_STRIP)] {
        client.call("ui.layout", json!({ "pane": pane, "size": size }))?;
    }
    app.quit(&mut client)?;
    Ok(())
}

/// `--only relaunch`'s first launch: as the full demo's ends, the survey's
/// folder made and Develop open on a photo of the demo folder with its
/// panes resized.
fn leave_develop(app: &mut App, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    survey_folder(&mut client, folder, dir)?;
    client.execute("library.select", json!({ "index": 1 }))?;
    client.execute("library.open", json!({}))?;
    for (pane, size) in [("side", REMEMBERED_SIDE), ("filmstrip", REMEMBERED_STRIP)] {
        client.call("ui.layout", json!({ "pane": pane, "size": size }))?;
    }
    app.quit(&mut client)?;
    Ok(())
}

/// The second launch, without a folder, reopens where the first left off
/// (#315), as it kept it in `CATALOG_PATH.session`: the view, the source
/// and the photo.
fn reopened(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    let path = dir.join("catalog.sqlite3.session");
    let saved: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
    let shot = client.screenshot("09-reopened")?;
    let inspect = &shot["inspect"];
    let source = &inspect["library"]["source"];
    let grid = &saved["grid"];
    eprintln!(
        "reopened: {} {} on {}",
        inspect["mode"], source["path"], inspect["library"]["current"]["file"]
    );
    check(
        saved["view"] == "develop" && inspect["mode"] == "develop",
        &format!("the relaunch reopens Develop ({})", saved["view"]),
    )?;
    check(
        source["kind"] == grid["source"]["kind"] && source["path"] == grid["source"]["path"],
        &format!("the relaunch reopens the source ({source})"),
    )?;
    let file = grid["current"]["path"]
        .as_str()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .ok_or("the session keeps the current photo")?;
    check(
        inspect["library"]["current"]["file"] == file,
        &format!("the relaunch reopens {file}"),
    )?;
    let filter = &inspect["library"]["filter"];
    check(
        ["flags", "rating", "labels", "unreviewed", "availability"]
            .iter()
            .all(|part| filter[part] == grid["filter"][part]),
        &format!("the relaunch reopens the filter ({filter})"),
    )?;
    Ok(())
}

/// The side panel width and filmstrip height the first launch leaves.
const REMEMBERED_SIDE: f64 = 400.0;
const REMEMBERED_STRIP: f64 = 160.0;

/// The second launch (#160): it reopens where the first left off (#315),
/// Develop shows the panes at the sizes the first launch left, and Compare
/// its filmstrip at its own default.
fn relaunched(
    app: &mut App,
    dir: &Path,
    folder: &Path,
    steps: &Steps,
) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    reopened(&mut client, dir)?;
    // 7. Survey, first, so the peak memory is the survey's.
    steps.time("07 survey", || survey(&mut client, folder, dir))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.open", json!({}))?;
    let shot = client.screenshot("09-panes-relaunched")?;
    let panes = &shot["inspect"]["layout"]["panes"];
    eprintln!("relaunched: {panes}");
    check(
        shot["inspect"]["mode"] == "develop"
            && number(&panes["side"]["size"]) == Some(REMEMBERED_SIDE)
            && number(&panes["filmstrip"]["size"]) == Some(REMEMBERED_STRIP),
        "the next launch remembers Develop's pane sizes",
    )?;
    if client.call("ui.inspect", json!({}))?["library"]["photos"].as_u64() >= Some(2) {
        client.execute("view.grid", json!({}))?;
        client.execute("library.select", json!({ "index": 0 }))?;
        client.execute("library.compare", json!({}))?;
        let layout = client.call("ui.layout", json!({}))?;
        check(
            layout["view"] == "compare"
                && layout["panes"]["side"].is_null()
                && number(&layout["panes"]["filmstrip"]["size"]) == Some(80.0),
            &format!("Compare keeps its own filmstrip height: {layout}"),
        )?;
    }
    app.quit(&mut client)?;
    Ok(())
}

/// The fixture the dynamic range step copies (#174), and the copies'
/// names: the plain copy records DR 100 %, as shot; the other is rewritten
/// to record DR 200 % set by hand.
const DYNAMIC_RANGE_FIXTURE: &str = "fujifilm-x-pro2-iso500-compressed.raf";
const DR100_COPY: &str = "x-pro2-dr100.raf";
const DR200_COPY: &str = "x-pro2-dr200.raf";
const DYNAMIC_RANGE_CATALOG: &str = "dynamic-range.sqlite3";

/// Writes the dynamic range step's folder (#174): no committed fixture was
/// shot at DR 200 % or 400 %, so it holds a copy of the X-Pro2 fixture and
/// a second copy whose maker notes record DR 200 %
/// (`raw_loader::set_development_dynamic_range`; the pixels are the
/// fixture's). Both are seeded at process 7 in the step's own catalog, so
/// the demo can show process 8 arriving, with Sharpening Amount 0, lens
/// Profile corrections off and nothing else edited: the fixture is ISO 500,
/// above base ISO, where process 11 masks default sharpening (#176), its
/// lens records a lateral chromatic aberration profile that process 12
/// corrects (#167), and the step checks that the DR 100 % copy's export
/// does not change when it updates.
fn seed_dynamic_range(folder: &Path, dir: &Path) -> Result<PathBuf, Box<dyn Error>> {
    use catalog_sqlite::EditCatalog;
    use develop_settings::{DevelopSettings, EditDocument, EditHistory, ProcessVersion};

    let source = folder.join(DYNAMIC_RANGE_FIXTURE);
    let target = dir.join("dynamic-range");
    fs::create_dir_all(&target)?;
    let plain = target.join(DR100_COPY);
    fs::copy(&source, &plain)?;
    let mut bytes = fs::read(&source)?;
    raw_loader::set_development_dynamic_range(&mut bytes, 200)
        .ok_or("the X-Pro2 fixture records no dynamic range setting")?;
    let dr200 = target.join(DR200_COPY);
    fs::write(&dr200, &bytes)?;
    let mut edits = EditCatalog::open(&dir.join(DYNAMIC_RANGE_CATALOG))?;
    for path in [&plain, &dr200] {
        let photo = edits.photo_for_source(path)?;
        let mut settings = DevelopSettings {
            process_version: ProcessVersion::V7,
            ..DevelopSettings::default()
        };
        settings.adjustments.detail.sharpen_amount = 0.0;
        settings.adjustments.geometry.profile_corrections = false;
        let document = EditDocument::new(settings, EditHistory::default());
        edits.save(&photo, &document)?;
    }
    eprintln!(
        "wrote {DR100_COPY} and {DR200_COPY} (DR 200 %) into {}, seeded at process 7, Amount 0, profile off",
        target.display()
    );
    Ok(target)
}

/// Process 8's as-shot dynamic range (#174), in a third launch on
/// [`seed_dynamic_range`]'s folder. `10-dr200-before.png`: the DR 200 %
/// copy at process 7, its Light heading noting "DR 200 %: needs process
/// 8"; `10-dr200-after.png`: Update to Current Process adds the +1 EV
/// baseline with its highlight roll-off, the note reads "DR 200 %: +1 EV",
/// Exposure stays at 0 and its export's median is brighter than the DR
/// 100 % copy's (the same pixels without a baseline). The DR 100 % copy
/// shows no note, applies no baseline, and exports byte-identically at
/// process 7 and after the update (process 8 and later; Presence is off,
/// the seeded Sharpening Amount 0 leaves out process 11's masked
/// sharpening above base ISO, #176, and Profile corrections off process
/// 12's lateral chromatic aberration correction, #167).
fn dynamic_range(app: &mut App, dir: &Path) -> Result<(), Box<dyn Error>> {
    const NOTE: &str = "develop.light.dynamic_range";
    const EDGE: &str = "768";
    let latest = ProcessVersion::LATEST.number();
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        settled["inspect"]["library"]["photos"] == 2,
        "the dynamic range folder has its two copies",
    )?;
    let note = |client: &mut Client| -> Result<Option<Value>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": NOTE }))?;
        Ok(found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == NOTE).cloned()))
    };
    let open = |client: &mut Client, index: u64, name: &str| -> Result<Value, Box<dyn Error>> {
        if client.call("ui.inspect", json!({}))?["mode"] != "library" {
            client.execute("view.grid", json!({}))?;
        }
        client.execute("library.select", json!({ "index": index }))?;
        client.execute("library.open", json!({}))?;
        show_panel_row(client, "slider.light.exposure")?;
        let inspect = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        let inspect = inspect["inspect"].clone();
        check(
            inspect["file"]
                .as_str()
                .is_some_and(|file| file.ends_with(name)),
            &format!("{name} opens in Develop"),
        )?;
        eprintln!("dynamic range: {name}: {}", inspect["dynamic_range"]);
        Ok(inspect)
    };
    let update = |client: &mut Client| -> Result<(), Box<dyn Error>> {
        client.execute("develop.update_process", json!({}))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        Ok(())
    };

    // DR 200 % under process 7: the note says what it needs.
    let inspect = open(&mut client, 1, DR200_COPY)?;
    let dr = &inspect["dynamic_range"];
    check(
        inspect["process_version"] == 7
            && dr["setting"] == "manual"
            && dr["percent"] == 200
            && dr["baseline_ev"] == 1.0
            && dr["applied"] == false
            && dr["applied_ev"] == 0.0
            && dr["note"] == "DR 200 %: needs process 8",
        &format!("the DR 200 % copy at process 7 notes what it needs: {dr}"),
    )?;
    let before = client.screenshot("10-dr200-before")?;
    let shown = note(&mut client)?.ok_or("no dynamic range note")?;
    check(
        shown["role"] == "text" && shown["label"] == "DR 200 %: needs process 8",
        &format!("the Light heading shows the note: {shown}"),
    )?;
    client.check_labelled("Develop with the dynamic range note")?;

    // Update to Current Process: +1 EV, with the roll-off; Exposure stays 0.
    update(&mut client)?;
    let after = client.screenshot("10-dr200-after")?;
    let inspect = &after["inspect"];
    let dr = &inspect["dynamic_range"];
    check(
        inspect["process_version"] == latest
            && dr["applied"] == true
            && dr["applied_ev"] == 1.0
            && dr["note"] == "DR 200 %: +1 EV",
        &format!("process {latest} applies the +1 EV baseline: {dr}"),
    )?;
    check(
        inspect["controls"]["light.exposure"].as_f64() == Some(0.0)
            && inspect["controls"] == before["inspect"]["controls"],
        "the baseline moves no slider",
    )?;
    check(
        note(&mut client)?.is_some_and(|note| note["label"] == "DR 200 %: +1 EV"),
        "the note reads +1 EV",
    )?;
    let light = export_once(&mut client, &dir.join("dr200-updated"), EDGE)?;

    // DR 100 %: no note, no baseline, the same bytes under either process
    // (Sharpening Amount 0, seeded: process 11 masks it at this ISO, #176).
    let inspect = open(&mut client, 0, DR100_COPY)?;
    let dr = &inspect["dynamic_range"];
    check(
        inspect["process_version"] == 7
            && dr["percent"] == 100
            && dr["baseline_ev"] == 0.0
            && dr["applied"] == false
            && dr["note"].is_null(),
        &format!("the DR 100 % copy has no baseline: {dr}"),
    )?;
    check(note(&mut client)?.is_none(), "DR 100 % shows no note")?;
    let seven = export_once(&mut client, &dir.join("dr100-process-7"), EDGE)?;
    update(&mut client)?;
    let inspect = client.call("ui.inspect", json!({}))?;
    check(
        inspect["process_version"] == latest && inspect["dynamic_range"]["applied"] == false,
        &format!("the DR 100 % copy updates to process {latest} without a baseline"),
    )?;
    let eight = export_once(&mut client, &dir.join("dr100-updated"), EDGE)?;
    check(
        seven == eight,
        &format!("the DR 100 % copy exports byte-identically at process 7 and {latest}"),
    )?;
    // The two copies hold the same pixels, so the DR 100 % export is also
    // what the DR 200 % copy rendered before its baseline (one export
    // fewer under the settle timeout).
    let (dark, light) = (median_luma(&seven)?, median_luma(&light)?);
    eprintln!("dynamic range: export median luma {dark} without the baseline, {light} with +1 EV");
    check(
        light >= dark + 16,
        &format!("process {latest} brightens the DR 200 % copy's mid-tones"),
    )?;

    app.quit(&mut client)?;
    Ok(())
}

/// The Lightroom reference step's catalog (#185).
const REFERENCE_CATALOG: &str = "lightroom-reference.sqlite3";

/// A folder for the Lightroom reference step (#185): the X-Pro2's RAF as
/// `ferry.raf` and the K10D's PEF as `forest.pef`, and beside it a
/// synthetic Lightroom catalog of the two, `Old Photos.lrcat`, whose
/// `Old Photos Previews.lrdata` has a preview of ferry (its camera JPEG,
/// standing in for Lightroom's render) and none of forest, and ferry has
/// [`REFERENCE_DEVELOP`] (#319). Returns the photos' folder and the
/// catalog.
fn seed_lightroom_reference(
    folder: &Path,
    dir: &Path,
) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    use lightroom_import::synthetic::{self, SyntheticPreview};

    let target = dir.join("lightroom-reference");
    let photos = target.join("Photos");
    fs::create_dir_all(&photos)?;
    let photos = photos.canonicalize()?;
    let ferry = photos.join("ferry.raf");
    fs::copy(folder.join(DYNAMIC_RANGE_FIXTURE), &ferry)?;
    fs::copy(
        folder.join("pentax-k10d-iso100.pef"),
        photos.join("forest.pef"),
    )?;
    let catalog = target.join("Old Photos.lrcat");
    synthetic::links_only(&catalog, &photos, &["ferry.raf", "forest.pef"])?;
    synthetic::add_develop(&catalog, 1, REFERENCE_DEVELOP, true, Some((6000, 4000)))?;
    let mut preview = SyntheticPreview::new(1, raw_loader::ExifOrientation::Normal, "sRGB", 1, 1);
    preview.image = raf_camera_jpeg(&fs::read(&ferry)?)?;
    // One file per level, as recent Lightroom versions write previews.
    preview.layout = synthetic::PreviewLayout::LevelFiles;
    synthetic::write_previews(&catalog, &[preview])?;
    eprintln!(
        "wrote {} with ferry.raf's preview and none of forest.pef",
        lightroom_import::previews_beside(&catalog).display()
    );
    Ok((photos, catalog))
}

/// Ferry's Lightroom develop in the reference step (#319): a little
/// exposure and contrast, a radial mask brightening the middle, a heal
/// spot, and an AI Sky mask, which is never carried (no AI). No crop, so
/// the ΔE against the uncropped camera JPEG stays meaningful.
const REFERENCE_DEVELOP: &str = r#"s = {
	ProcessVersion = "11.0",
	Exposure2012 = 0.1,
	Contrast2012 = 8,
	Shadows2012 = 15,
	CircularGradientBasedCorrections = {
		{
			What = "Correction",
			CorrectionName = "Middle",
			CorrectionAmount = 1,
			CorrectionActive = true,
			LocalExposure2012 = 0.1,
			CorrectionMasks = {
				{
					What = "Mask/CircularGradient",
					Left = 0.25,
					Right = 0.75,
					Top = 0.2,
					Bottom = 0.8,
					Angle = 0,
					Feather = 60,
					Flipped = true,
				},
			},
		},
	},
	RetouchInfo = {
		"centerX = 0.2, centerY = 0.3, radius = 0.01, sourceState = sourceSetExplicitly, sourceX = 0.24, sourceY = 0.3, spotType = heal",
	},
	MaskGroupBasedCorrections = {
		{
			What = "Correction",
			CorrectionName = "Sky",
			CorrectionAmount = 1,
			CorrectionActive = true,
			LocalExposure2012 = -0.3,
			CorrectionMasks = {
				{
					What = "Mask/Image",
					MaskSubType = 2,
					MaskName = "Sky 1",
				},
			},
		},
	},
}
"#;

/// A RAF's embedded camera JPEG: its offset and length are the big-endian
/// words at bytes 84 and 88 of the RAF header.
fn raf_camera_jpeg(raf: &[u8]) -> Result<image::RgbImage, Box<dyn Error>> {
    let word = |at: usize| -> Option<usize> {
        let bytes: [u8; 4] = raf.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(bytes) as usize)
    };
    let (offset, length) = word(84).zip(word(88)).ok_or("not a RAF")?;
    let jpeg = raf
        .get(offset..offset + length)
        .ok_or("the RAF's JPEG is out of range")?;
    Ok(image::load_from_memory(jpeg)?.to_rgb8())
}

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

/// The Lightroom reference (#185), in a fourth launch on
/// [`seed_lightroom_reference`]'s folder. `12-lightroom-previews.png`: the
/// dry run counts the photos Lightroom has a preview of and names forest,
/// which has none; the import links both. `12-reference.png`: O in Develop
/// (`view.reference`) shows ferry's Lightroom preview on the left, our
/// develop on the right, both inside the 13" window, from our cache: the
/// ΔE of the develop settings imported to ferry (#319) read it once;
/// `12-reference-missing.png`: forest says Lightroom never rendered it;
/// back on ferry the reference comes from our cache, and off again the
/// photo has the stage to itself. The Lightroom catalog and its previews
/// are byte-identical throughout.
fn lightroom_reference(app: &mut App, dir: &Path, catalog: &Path) -> Result<(), Box<dyn Error>> {
    let previews = lightroom_import::previews_beside(catalog);
    let untouched = (fs::read(catalog)?, tree_bytes(&previews)?);
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        settled["inspect"]["library"]["photos"] == 2,
        "the reference folder has its two photos",
    )?;
    let catalog_path = catalog.to_str().ok_or("the catalog path is not UTF-8")?;
    client.execute("lightroom.open", json!({ "path": catalog_path }))?;
    let shot = client.screenshot("12-lightroom-previews")?;
    let state = &shot["inspect"]["lightroom"];
    let notes = state["notes"].to_string();
    eprintln!(
        "lightroom reference: dry run: previews {}, {}",
        state["counts"]["Lightroom previews"], notes
    );
    check(
        state["counts"]["Lightroom previews"] == "1",
        "the dry run counts one photo with a Lightroom preview",
    )?;
    check(
        notes.contains("no preview of 1 photo") && notes.contains("forest.pef"),
        "the dry run names forest.pef, which has no Lightroom preview",
    )?;

    // Import develop settings (#319): ferry's develop, without its AI mask.
    client.execute("lightroom.develop", json!({ "import": true }))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.call("ui.inspect", json!({}))?["lightroom"]["busy"] == true {
        check(Instant::now() < deadline, "the develop settings are read")?;
        std::thread::sleep(Duration::from_millis(100));
    }
    let shot = client.screenshot("12-lightroom-develop")?;
    let develop = &shot["inspect"]["lightroom"]["develop"];
    let counts = &develop["counts"];
    eprintln!(
        "lightroom reference: develop: {}",
        serde_json::to_string(counts)?
    );
    check(
        counts["With settings"]["value"] == "1" && counts["Will import"]["value"] == "1",
        "the dry run brings ferry's develop",
    )?;
    check(
        counts["Carried"]["detail"]
            .as_str()
            .is_some_and(|carried| carried.contains("1 mask") && carried.contains("1 spot")),
        "the dry run carries ferry's radial mask and spot",
    )?;
    check(
        counts["Not carried"]["detail"]
            .as_str()
            .is_some_and(|line| line.contains("AI masks (never carried: no AI)")),
        "the dry run lists the AI mask as never carried",
    )?;
    check(
        develop["warning"] == false && develop["policy"] == 0,
        "by default only photos not edited here, without a warning",
    )?;
    let notes = shot["inspect"]["lightroom"]["notes"].to_string();
    check(
        notes.contains(
            "right after the import for a photo given develop settings whose original is \
             connected, to measure its ΔE",
        ),
        &format!("the dry run says the ΔE reads the previews: {notes}"),
    )?;
    client.check_labelled("the develop settings option")?;
    client.execute("lightroom.import", json!({}))?;
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.call("ui.inspect", json!({}))?["lightroom"]["dialog_open"] == true {
        check(Instant::now() < deadline, "the import finishes")?;
        std::thread::sleep(Duration::from_millis(100));
    }
    // ΔE against Lightroom's preview, measured in the background.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(120);
    let measured = loop {
        let inspect = client.call("ui.inspect", json!({}))?;
        if inspect["lightroom"]["delta_e"].is_null() {
            break inspect;
        }
        check(Instant::now() < deadline, "ΔE is measured")?;
        std::thread::sleep(Duration::from_millis(100));
    };
    let status = measured["library"]["status"].as_str().unwrap_or_default();
    eprintln!(
        "lightroom reference: {status} ({:.1} s)",
        started.elapsed().as_secs_f64()
    );
    check(
        status.starts_with("Imported develop settings: mean ΔE ") && status.contains("(1 photo)"),
        "the status says the mean ΔE against Lightroom's preview",
    )?;

    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.info", json!({ "shown": true }))?;
    let shot = client.screenshot("12-lightroom-develop-info")?;
    let lightroom_row = |inspect: &Value, label: &str| -> Option<String> {
        inspect["info"]["sections"]
            .as_array()?
            .iter()
            .find(|section| section["title"] == "Lightroom")?["rows"]
            .as_array()?
            .iter()
            .find(|row| row["label"] == label)?["value"]
            .as_str()
            .map(str::to_owned)
    };
    let info = &shot["inspect"];
    eprintln!(
        "lightroom reference: Info: Develop {:?}; Not carried {:?}; ΔE {:?}",
        lightroom_row(info, "Develop"),
        lightroom_row(info, "Not carried"),
        lightroom_row(info, "ΔE")
    );
    check(
        lightroom_row(info, "Develop").is_some_and(|develop| develop.contains("1 mask")),
        "Info says what came from Lightroom",
    )?;
    check(
        lightroom_row(info, "Not carried").as_deref() == Some("AI masks (never carried: no AI)"),
        "Info says the AI mask was not carried",
    )?;
    check(
        lightroom_row(info, "ΔE").is_some_and(|row| row.ends_with("against Lightroom's preview")),
        "Info has ferry's ΔE",
    )?;
    client.execute("view.info", json!({ "shown": false }))?;

    // Measuring the ΔE read ferry's Lightroom preview into our cache, once:
    // O shows it from there.
    let grid = client.call("ui.inspect", json!({}))?;
    let reference_row = |inspect: &Value| lightroom_row(inspect, "Reference");
    let row = reference_row(&grid);
    check(
        row.as_deref() == Some("Cached, 1920 × 1280 (O in Develop)"),
        &format!("Info reports ferry's Lightroom preview, cached by the ΔE: {row:?}"),
    )?;
    check(
        grid["reference"]["shown"] == false,
        "the reference is off by default",
    )?;
    client.execute("library.open", json!({}))?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        opened["inspect"]["file"]
            .as_str()
            .is_some_and(|file| file.ends_with("ferry.raf")),
        "ferry.raf opens in Develop",
    )?;
    check(
        opened["inspect"]["reference"]["status"] == "off",
        "Develop shows one pane",
    )?;
    let started = Instant::now();
    client.execute("view.reference", json!({}))?;
    let shot = client.screenshot("12-reference")?;
    let reference = &shot["inspect"]["reference"];
    eprintln!(
        "lightroom reference: {} {}x{} level {} {} {}, extract {} ms, load {} ms (round trip {:.0} ms)",
        reference["source"],
        reference["width"],
        reference["height"],
        reference["level"],
        reference["color_profile"],
        reference["orientation"],
        reference["extract_ms"],
        reference["load_ms"],
        started.elapsed().as_secs_f64() * 1000.0,
    );
    check(
        reference["visible"] == true
            && reference["status"] == "shown"
            && reference["source"] == "cache"
            && reference["extracted"] == 0,
        &format!(
            "O shows ferry's Lightroom preview from our cache, not read again: \
             visible {}, status {}, source {}, extracted {}",
            reference["visible"], reference["status"], reference["source"], reference["extracted"]
        ),
    )?;
    check(
        reference["width"] == 1920 && reference["height"] == 1280,
        "the reference is Lightroom's largest level, 1920x1280",
    )?;
    let window = &shot["inspect"]["window"];
    let scale = number(&window["scale_factor"]).unwrap_or(1.0);
    let (width, height) = (
        number(&window["width"]).unwrap_or(0.0) / scale,
        number(&window["height"]).unwrap_or(0.0) / scale,
    );
    let rect = |client: &mut Client, id: &str| -> Result<(f64, f64, f64, f64), Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        let rect = found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .map(|widget| widget["rect"].clone())
            .ok_or_else(|| format!("no {id} in ui.widgets"))?;
        Ok((
            number(&rect["x"]).unwrap_or(-1.0),
            number(&rect["y"]).unwrap_or(-1.0),
            number(&rect["width"]).unwrap_or(0.0),
            number(&rect["height"]).unwrap_or(0.0),
        ))
    };
    let pane = rect(&mut client, "reference.pane")?;
    let develop = rect(&mut client, "develop.viewport")?;
    for (id, (x, y, w, h)) in [("reference.pane", pane), ("develop.viewport", develop)] {
        check(
            x >= 0.0 && y >= 0.0 && x + w <= width + 0.5 && y + h <= height + 0.5 && w > 300.0,
            &format!("{id} fits the {width:.0}x{height:.0} window"),
        )?;
    }
    check(
        pane.0 + pane.2 <= develop.0 + 0.5 && (pane.2 - develop.2).abs() < 1.0,
        "Lightroom on the left, ours on the right, the same size",
    )?;
    client.check_labelled("the Lightroom reference")?;

    client.execute("nav.step", json!({ "delta": 1 }))?;
    let shot = client.screenshot("12-reference-missing")?;
    let reference = &shot["inspect"]["reference"];
    check(
        reference["status"] == "none" && reference["reason"] == "not_rendered",
        "forest.pef has no Lightroom reference, and says why",
    )?;
    check(
        reference_row(&shot["inspect"]).as_deref()
            == Some("None: Lightroom never rendered a preview"),
        "Info reports forest.pef has no Lightroom preview",
    )?;
    client.execute("nav.step", json!({ "delta": -1 }))?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let reference = &back["inspect"]["reference"];
    check(
        reference["source"] == "cache" && reference["extracted"] == 0,
        &format!(
            "back on ferry, the reference comes from our cache: source {}, extracted {}",
            reference["source"], reference["extracted"]
        ),
    )?;
    client.execute("view.reference", json!({ "shown": false }))?;
    let off = client.call("ui.inspect", json!({}))?;
    check(
        off["reference"]["status"] == "off" && rect(&mut client, "reference.pane").is_err(),
        "off again, Develop has one pane",
    )?;
    check(
        (fs::read(catalog)?, tree_bytes(&previews)?) == untouched,
        "the Lightroom catalog and its previews are unchanged",
    )?;
    Ok(())
}

/// The median 8-bit luma of a JPEG.
fn median_luma(jpeg: &[u8]) -> Result<u8, Box<dyn Error>> {
    let mut luma = image::load_from_memory(jpeg)?.to_luma8().into_raw();
    let middle = luma.len() / 2;
    Ok(*luma.select_nth_unstable(middle).1)
}

/// The two sides of a comparison and the active one, once the open photo
/// has settled and the candidate shows its first frame.
#[derive(Debug, PartialEq, Eq)]
struct Sides {
    select: String,
    candidate: String,
    active_pane: i64,
}

impl Sides {
    fn swapped(&self) -> (String, String) {
        (self.candidate.clone(), self.select.clone())
    }

    fn names(&self) -> (String, String) {
        (self.select.clone(), self.candidate.clone())
    }
}

fn compare_settled(client: &mut Client, stage: &str) -> Result<Sides, Box<dyn Error>> {
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
    loop {
        let inspect = client.call("ui.inspect", json!({}))?;
        check(inspect["mode"] == "compare", &format!("{stage}: comparing"))?;
        let compare = &inspect["compare"];
        if compare["candidate_ready"] == true {
            let name = |key: &str| compare[key].as_str().unwrap_or_default().to_owned();
            let sides = Sides {
                select: name("select"),
                candidate: name("candidate"),
                active_pane: compare["active_pane"].as_i64().unwrap_or(-1),
            };
            eprintln!("{stage}: {sides:?}, linked {}", compare["linked"]);
            return Ok(sides);
        }
        if Instant::now() > deadline {
            return Err(format!("{stage}: the candidate never showed a frame: {compare}").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Develop's panels (#106): Tab hides the side panel, Shift+Tab every
/// panel; both come back. Headings of the Develop panel collapse and
/// expand.
fn panels(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let layout = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["layout"].clone())
    };
    let shown = layout(client)?;
    check(
        shown["view"] == "develop"
            && shown["header"] == true
            && shown["side_panel"] == true
            && shown["filmstrip"] == true
            // LUT (#81), Transform and Effects (#189), Tone Curve (#248),
            // Calibration (#249), Profile (#254) and the disclosures
            // (#172, #189, #265) start collapsed.
            && shown["collapsed"] == json!(DEFAULT_COLLAPSED),
        &format!("Develop shows its panels: {shown}"),
    )?;
    client.execute("view.side_panel", json!({}))?;
    let side = layout(client)?;
    check(
        side["side_panel"] == false && side["header"] == true,
        "Tab hides the side panel",
    )?;
    client.execute("view.side_panel", json!({}))?;
    client.execute("view.toggle_panels", json!({}))?;
    let hidden = client.screenshot("03-panels-hidden")?;
    let hidden = &hidden["inspect"]["layout"];
    check(
        hidden["all_hidden"] == true
            && hidden["header"] == false
            && hidden["side_panel"] == false
            && hidden["filmstrip"] == false,
        &format!("Shift+Tab hides every panel: {hidden}"),
    )?;
    client.execute("view.toggle_panels", json!({}))?;
    check(layout(client)? == shown, "Shift+Tab shows the panels again")?;

    // A click on a heading collapses its sliders; `develop.section`
    // expands them all again.
    let sliders = |client: &mut Client, id: &str| -> Result<usize, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        Ok(found["widgets"].as_array().map_or(0, Vec::len))
    };
    check(
        sliders(client, "slider.detail.sharpen_")? == 4,
        "Sharpening shows its four sliders",
    )?;
    client.call("ui.click", json!({ "id": "develop.section.sharpening" }))?;
    // Lens starts collapsed (#204): toggled, it opens.
    client.execute("develop.section", json!({ "section": "lens" }))?;
    let collapsed = client.screenshot("03-sections-collapsed")?;
    let collapsed = &collapsed["inspect"]["layout"]["collapsed"];
    check(
        *collapsed
            == json!([
                "lut",
                "sharpening",
                "transform",
                "effects",
                "tone_curve",
                "color_grading",
                "calibration",
                "profile",
                "presence_detail",
                "lens_vignetting",
                "lens_defringe",
                "effects_detail",
                "effects_grain",
                "color_mixer"
            ]),
        &format!("the clicked heading collapses and Lens opens: {collapsed}"),
    )?;
    check(
        sliders(client, "slider.detail.sharpen_")? == 0
            && sliders(client, "slider.detail.")? == 2
            && sliders(client, "slider.light.")? == 6,
        "a collapsed heading hides only its own sliders",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "all", "expanded": true }),
    )?;
    check(
        layout(client)?["collapsed"] == json!([]),
        "every heading expands again",
    )?;
    for section in DEFAULT_COLLAPSED {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    check(
        layout(client)? == shown,
        "the headings collapsed by default collapse again",
    )
}

/// Develop's resizable panes (#160): dragging the splitters widens the side
/// panel and heightens the filmstrip live; the sliders' tracks take the
/// width and the thumbnails grow with the strip; the photo refits without
/// re-running source, linear or spatial; `ui.layout` clamps to the
/// window's bounds; a double-click on each splitter resets its pane.
fn panes(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const WIDER: f64 = 160.0;
    const TALLER: f64 = 120.0;
    let rect = |client: &mut Client, id: &str| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .map(|widget| widget["rect"].clone())
            .ok_or_else(|| format!("no widget `{id}`").into())
    };
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let before = client.screenshot("03-panes-default")?;
    let panes = before["inspect"]["layout"]["panes"].clone();
    eprintln!("panes: {panes}");
    let size = |panes: &Value, pane: &str| number(&panes[pane]["size"]).unwrap_or(-1.0);
    check(
        size(&panes, "side") == 280.0 && size(&panes, "filmstrip") == 80.0,
        "the panes start at today's sizes",
    )?;
    let slider = rect(client, "slider.light.exposure")?;
    let side = client.call("ui.widgets", json!({ "contains": "splitter." }))?;
    check(
        side["widgets"].as_array().is_some_and(|widgets| {
            widgets.len() == 2 && widgets.iter().all(|widget| widget["role"] == "slider")
        }),
        "both splitters are labelled sliders",
    )?;

    client.call(
        "ui.drag",
        json!({ "id": "splitter.side", "dx": -WIDER, "dy": 0 }),
    )?;
    client.call(
        "ui.drag",
        json!({ "id": "splitter.filmstrip", "dx": 0, "dy": -TALLER }),
    )?;
    let resized = client.screenshot("03-panes-resized")?;
    let panes = resized["inspect"]["layout"]["panes"].clone();
    eprintln!("resized: {panes}");
    check(
        size(&panes, "side") == 280.0 + WIDER && size(&panes, "filmstrip") == 80.0 + TALLER,
        "dragging the splitters resizes the panes",
    )?;
    check(
        number(&panes["filmstrip"]["thumbnail"]) == Some(56.0 + TALLER),
        "the thumbnails grow with the filmstrip",
    )?;
    let wide = rect(client, "slider.light.exposure")?;
    check(
        number(&wide["width"]) == number(&slider["width"]).map(|width| width + WIDER),
        "only the sliders' tracks take the width",
    )?;
    eprintln!(
        "panes: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&resized)
    );
    check(
        runs(&resized) == runs(&before) && runs(&before).iter().all(Option::is_some),
        "resizing the panes re-runs no develop stage",
    )?;

    // `ui.layout` clamps to the window's bounds: thumbnails never grow
    // past their stored 512 px.
    let largest = client.call("ui.layout", json!({ "pane": "filmstrip", "size": 2000 }))?;
    let scale = number(&resized["inspect"]["window"]["scale_factor"]).unwrap_or(1.0);
    let strip = &largest["panes"]["filmstrip"];
    eprintln!("largest filmstrip: {strip} at scale {scale}");
    check(
        number(&strip["size"]) == number(&strip["max"])
            && number(&strip["thumbnail"]).is_some_and(|thumb| thumb * scale <= 512.5),
        "the filmstrip stops where its thumbnails would need more than 512 px",
    )?;
    client.call(
        "ui.layout",
        json!({ "pane": "filmstrip", "size": 80.0 + TALLER }),
    )?;

    for id in ["splitter.side", "splitter.filmstrip"] {
        client.call("ui.click", json!({ "id": id, "count": 2 }))?;
    }
    let reset = client.screenshot("03-panes-reset")?;
    let panes = &reset["inspect"]["layout"]["panes"];
    check(
        size(panes, "side") == 280.0 && size(panes, "filmstrip") == 80.0,
        "double-clicking each splitter resets its pane",
    )?;
    check(
        rect(client, "slider.light.exposure")? == slider,
        "the sliders are as before",
    )?;
    check(
        runs(&reset) == runs(&before),
        "resetting the panes re-runs no develop stage",
    )
}

/// Compare in the Library (#106): the first photo and the next side by
/// side; the candidate wins a pick (Shift+Right, Return) and S swaps with
/// linked panes; then a pick after an unlinked swap and relinking. Each
/// opens a prefetched photo beside the comparison, which crashed the app
/// (#103). D opens the active side in Develop, C compares again, and the
/// header's Done ends in the grid with the pair selected.
fn compare(client: &mut Client) -> Result<(), Box<dyn Error>> {
    client.execute("view.grid", json!({}))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.compare", json!({}))?;
    let start = compare_settled(client, "compare")?;
    check(start.active_pane == 0, "the select's side is active")?;
    let layout = client.call("ui.inspect", json!({}))?["layout"].clone();
    check(
        layout["view"] == "compare"
            && layout["header"] == true
            && layout["side_panel"] == false
            && layout["filmstrip"] == true,
        &format!("Compare shows the header and the filmstrip: {layout}"),
    )?;
    client.check_labelled("Compare")?;

    client.execute("compare.switch", json!({ "side": "right" }))?;
    client.execute("compare.pick", json!({}))?;
    let picked = compare_settled(client, "switch and pick")?;
    check(
        picked.select == start.candidate,
        "the picked candidate moves to the left",
    )?;

    client.execute("compare.swap", json!({}))?;
    let swapped = compare_settled(client, "swap")?;
    check(swapped.names() == picked.swapped(), "S swaps the sides")?;

    client.execute("compare.link", json!({ "linked": false }))?;
    client.execute("compare.swap", json!({}))?;
    let unlinked = compare_settled(client, "unlinked swap")?;
    check(
        unlinked.names() == swapped.swapped(),
        "S swaps unlinked sides",
    )?;
    if unlinked.active_pane == 0 {
        client.execute("compare.switch", json!({ "side": "right" }))?;
    }
    client.execute("compare.link", json!({ "linked": true }))?;
    client.execute("compare.pick", json!({}))?;
    let relinked = compare_settled(client, "relinked pick")?;
    check(
        relinked.select == unlinked.candidate,
        "the picked candidate moves to the left of relinked sides",
    )?;

    scroll_pans(client, "compare.select", Some("06-compare-scrolled"))?;

    let shot = client.screenshot("06-compare")?;
    check(
        shot["inspect"]["library"]["culling"]["flag"] == "pick",
        "the picked photo is flagged",
    )?;

    // D opens the active side, the candidate here, in Develop.
    client.execute("compare.switch", json!({ "side": "right" }))?;
    client.execute("compare.develop", json!({}))?;
    let developed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let developed = &developed["inspect"];
    check(developed["mode"] == "develop", "D opens Develop")?;
    check(
        developed["file"]
            .as_str()
            .is_some_and(|file| file.ends_with(&relinked.candidate)),
        &format!(
            "D opens the active side, {} ({})",
            relinked.candidate, developed["file"]
        ),
    )?;

    // C compares the open photo with the next; Done ends in the grid with
    // both selected.
    client.execute("library.compare", json!({}))?;
    compare_settled(client, "compare from Develop")?;
    client.call("ui.click", json!({ "id": "compare.done" }))?;
    let ended = client.call("ui.inspect", json!({}))?;
    check(ended["mode"] == "library", "Done ends in the grid")?;
    check(
        ended["library"]["selection"] == 2,
        &format!("the pair is selected: {}", ended["library"]),
    )
}

/// The Loupe (#190): one photo large, the Info panel beside it, the
/// filmstrip below and no develop controls. Culling and stepping work as
/// in the Library. Ends in the grid in Graphite with the photo unrated.
fn loupe(client: &mut Client) -> Result<(), Box<dyn Error>> {
    // Compare's Done has ended in the grid, where `view.grid` is disabled.
    if client.call("ui.inspect", json!({}))?["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.loupe", json!({}))?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let inspect = &settled["inspect"];
    check(inspect["mode"] == "loupe", "E opens the Loupe")?;
    let first = inspect["file"].as_str().unwrap_or_default().to_owned();
    let layout = &inspect["layout"];
    check(
        layout["view"] == "loupe" && layout["side_panel"] == true && layout["filmstrip"] == true,
        &format!("the Loupe shows the Info panel and the filmstrip: {layout}"),
    )?;
    // #191's Info panel shows the Loupe's photo.
    let info = &inspect["info"];
    check(
        info["shown"] == true
            && info["photo"]
                .as_str()
                .is_some_and(|photo| first.ends_with(photo)),
        &format!("the Info panel shows {first}: {info}"),
    )?;
    let widgets = client.call("ui.widgets", json!({}))?;
    let ids: Vec<&str> = widgets["widgets"]
        .as_array()
        .map(|widgets| {
            widgets
                .iter()
                .filter_map(|widget| widget["id"].as_str())
                .collect()
        })
        .unwrap_or_default();
    check(
        ids.contains(&"info") && ids.contains(&"cull.status"),
        "the Info panel and the culling chip show",
    )?;
    check(
        !ids.iter().any(|id| id.starts_with("slider.")),
        "no develop control shows in the Loupe",
    )?;
    client.check_labelled("the Loupe")?;

    client.execute("cull.rate", json!({ "stars": 2 }))?;
    let rated = client.call("ui.inspect", json!({}))?;
    check(
        rated["library"]["culling"]["rating"] == 2,
        &format!("2 rates the Loupe's photo: {}", rated["library"]["culling"]),
    )?;
    client.execute("nav.step", json!({ "delta": 1 }))?;
    let stepped = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        stepped["inspect"]["mode"] == "loupe" && stepped["inspect"]["file"] != first.as_str(),
        "Right steps to the next photo in the Loupe",
    )?;
    // #196: the step's first frame replaced the stand-in only once complete.
    let handover = &stepped["inspect"]["render"]["handover"];
    check(
        handover["shown"]["complete"] == true,
        &format!("a complete frame replaced the stand-in: {handover}"),
    )?;
    let stepped_file = stepped["inspect"]["file"].as_str().unwrap_or_default();
    check(
        stepped["inspect"]["info"]["photo"]
            .as_str()
            .is_some_and(|photo| stepped_file.ends_with(photo)),
        "the Info panel follows the step",
    )?;
    client.execute("nav.step", json!({ "delta": -1 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let shot = client.screenshot("11-graphite-loupe")?;
    check(
        shot["inspect"]["file"] == first.as_str(),
        "Left steps back to the first photo",
    )?;

    client.call("ui.theme", json!({ "name": "warm" }))?;
    let warm = client.screenshot("11-warm-loupe")?;
    check(
        warm["inspect"]["appearance"]["theme"] == "warm" && warm["inspect"]["mode"] == "loupe",
        "the Loupe in Warm",
    )?;
    client.call("ui.theme", json!({ "name": "graphite" }))?;
    client.execute("cull.rate", json!({ "stars": 0 }))?;

    // Space in the Loupe toggles the zoom (#196), and back to Fit.
    let commands = client.call("commands.list", json!({}))?;
    let space = |id: &str| {
        commands.as_array().into_iter().flatten().any(|command| {
            command["id"] == id
                && command["keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|key| key["scope"] == "loupe" && key["key"] == "Space")
        })
    };
    check(
        space("view.toggle_zoom") && !space("view.grid"),
        "Space is view.toggle_zoom in the Loupe",
    )?;
    let zoom = |settled: &Value| number(&settled["inspect"]["render"]["view"]["zoom"]);
    let fit = zoom(&client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?)
        .ok_or("no Loupe zoom")?;
    client.execute("view.toggle_zoom", json!({}))?;
    let zoomed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        zoomed["inspect"]["mode"] == "loupe" && zoom(&zoomed).is_some_and(|zoom| zoom > fit),
        &format!(
            "view.toggle_zoom zooms in the Loupe from {fit}: {:?}",
            zoom(&zoomed)
        ),
    )?;
    client.execute("view.toggle_zoom", json!({}))?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        zoom(&back).is_some_and(|zoom| (zoom - fit).abs() < 1e-9),
        "and back to Fit",
    )?;

    client.execute("view.grid", json!({}))?;
    let grid = client.call("ui.inspect", json!({}))?;
    check(grid["mode"] == "library", "the Loupe returns to the grid")?;
    eprintln!("loupe: shown, rated, stepped, zoomed, graphite and warm");
    Ok(())
}

/// The Loupe's info overlay (#317): Info 1 and Info 2 over the first
/// photo, always shown for the screenshots, and Settings ▸ Info Overlay.
/// Ends in the grid with the overlay off and shown briefly again.
fn info_overlay(client: &mut Client) -> Result<(), Box<dyn Error>> {
    if client.call("ui.inspect", json!({}))?["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    let grid = client.call("ui.inspect", json!({}))?;
    check(
        grid["info_overlay"]["visible"] == false,
        "no info overlay in the grid",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("view.loupe", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("info_overlay.briefly", json!({ "enabled": false }))?;
    for (show, name) in [("info1", "loupe-info-1"), ("info2", "loupe-info-2")] {
        // I cycles Off, Info 1, Info 2: one press per set.
        client.execute("view.info_overlay", json!({}))?;
        let shot = client.screenshot(name)?;
        let overlay = &shot["inspect"]["info_overlay"];
        let lines = overlay["lines"].as_array().map_or(0, Vec::len);
        check(
            overlay["mode"] == show && overlay["visible"] == true && (1..=3).contains(&lines),
            &format!("I shows {show} over the Loupe's photo: {overlay}"),
        )?;
        let file = shot["inspect"]["file"].as_str().unwrap_or_default();
        if show == "info1" {
            check(
                overlay["lines"][0]
                    .as_str()
                    .is_some_and(|line| !line.is_empty() && file.ends_with(line)),
                &format!("Info 1 starts with the file name of {file}: {overlay}"),
            )?;
        } else {
            check(
                overlay["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .all(|line| !line.contains('{') && line.trim() == line),
                &format!("Info 2's missing values collapse: {overlay}"),
            )?;
        }
    }
    client.execute("view.info_overlay", json!({}))?;
    let off = client.call("ui.inspect", json!({}))?;
    check(
        off["info_overlay"]["mode"] == "off" && off["info_overlay"]["visible"] == false,
        "a third I turns it off",
    )?;
    client.execute("app.settings", json!({}))?;
    let shot = client.call(
        "ui.screenshot",
        json!({ "name": "settings-info-overlay", "window": "settings" }),
    )?;
    let settings = &shot["inspect"]["settings"];
    check(
        settings["visible"] == true
            && settings["info_overlay"]["show"] == "always"
            && settings["info_overlay"]["info1"][0] == "{filename}",
        &format!("Settings shows the Info Overlay section: {settings}"),
    )?;
    client.execute("info_overlay.briefly", json!({ "enabled": true }))?;
    client.execute("app.settings", json!({ "shown": false }))?;
    client.execute("view.grid", json!({}))?;
    eprintln!("info overlay: Info 1, Info 2, off, and Settings");
    Ok(())
}

/// The process memory budget (docs/technical-direction.md).
const MEMORY_BUDGET: f64 = 1.5 * 1024.0 * 1024.0 * 1024.0;
const SURVEY_PHOTOS: usize = 12;
/// The soft open-file limit macOS starts the app with, which it raises at
/// launch (#180).
const LAUNCH_OPEN_FILES: u64 = 256;

/// Survey's folder (#132): [`SURVEY_PHOTOS`] photos of `folder` (repeated
/// as needed), hard-linked into `dir/survey` (copied where links fail),
/// the second one edited so its tile is a render of its settings. Ends in
/// the grid of `folder` again.
fn survey_folder(client: &mut Client, folder: &Path, dir: &Path) -> Result<(), Box<dyn Error>> {
    let mut sources: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    sources.retain(|path| raw_loader::formats::is_raw_path(path));
    sources.sort();
    check(!sources.is_empty(), "the folder has RAW files to survey")?;
    let survey_dir = dir.join("survey");
    fs::create_dir_all(&survey_dir)?;
    for index in 0..SURVEY_PHOTOS {
        let source = &sources[index % sources.len()];
        let name = source.file_name().ok_or("a RAW file has no name")?;
        let target = survey_dir.join(format!("{index:02}-{}", name.to_string_lossy()));
        if fs::hard_link(source, &target).is_err() {
            fs::copy(source, &target)?;
        }
    }
    client.execute(
        "library.open_folder",
        json!({ "path": survey_dir.to_str().ok_or("the survey path is not UTF-8")? }),
    )?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        opened["inspect"]["library"]["photos"] == SURVEY_PHOTOS,
        &format!("the survey folder has {SURVEY_PHOTOS} photos"),
    )?;
    // An edited photo: its tile renders its settings.
    client.execute("library.select", json!({ "index": 1 }))?;
    client.execute("library.open", json!({}))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute(
        "develop.set",
        json!({ "light.exposure": EXPOSURE, "light.contrast": CONTRAST }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.grid", json!({}))?;
    client.execute(
        "library.open_folder",
        json!({ "path": folder.to_str().ok_or("the folder path is not UTF-8")? }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(())
}

/// Survey (#132), first thing in a fresh launch so the peak resident
/// memory is the survey's: the folder [`survey_folder`] made. Twelve survey
/// 4×3 at 1440×900, each tile sharp; the arrows, culling, `/` and a tile's
/// × act on the survey; then four survey 2×2 and D opens the active one in
/// Develop. Ends in the grid of `folder`.
fn survey(client: &mut Client, folder: &Path, dir: &Path) -> Result<(), Box<dyn Error>> {
    let survey_dir = dir.join("survey");
    client.execute(
        "library.open_folder",
        json!({ "path": survey_dir.to_str().ok_or("the survey path is not UTF-8")? }),
    )?;
    let before = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        before["inspect"]["library"]["photos"] == SURVEY_PHOTOS,
        &format!("the survey folder has {SURVEY_PHOTOS} photos"),
    )?;
    let resident = |inspect: &Value, key: &str| number(&inspect["memory"][key]).unwrap_or(0.0);
    let mib = |bytes: f64| bytes / (1024.0 * 1024.0);
    eprintln!(
        "before the survey: resident {:.0} MiB, peak {:.0} MiB",
        mib(resident(&before["inspect"], "resident")),
        mib(resident(&before["inspect"], "peak_resident")),
    );

    client.execute("library.select_all", json!({}))?;
    let started = Instant::now();
    client.execute("library.survey", json!({}))?;
    let twelve = survey_settled(client, "survey of 12")?;
    eprintln!(
        "survey of 12 sharp in {:.0} ms: {}×{} tiles, {} previews made, {:.1} MiB of previews",
        started.elapsed().as_secs_f64() * 1000.0,
        twelve["survey"]["columns"],
        twelve["survey"]["rows"],
        twelve["survey"]["previews_made"],
        mib(number(&twelve["survey"]["preview_bytes"]).unwrap_or(0.0)),
    );
    check_survey(&twelve, SURVEY_PHOTOS)?;
    let edited = &twelve["survey"]["tiles"][1];
    check(
        edited["id"].is_string() && edited["sharp"] == true,
        &format!("the edited photo's tile is sharp: {edited}"),
    )?;
    let shot = client.screenshot("07-survey-12")?;
    check(
        shot["inspect"]["mode"] == "survey",
        "the screenshot shows the survey",
    )?;
    client.check_labelled("Survey")?;

    // The arrows move the active photo; culling culls it (Shift moves on).
    let survey_of = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["survey"].clone())
    };
    let active = number(&twelve["survey"]["active"]).unwrap_or(-1.0);
    client.execute("survey.move", json!({ "to": "home" }))?;
    client.execute("survey.move", json!({ "to": "right" }))?;
    client.execute("survey.move", json!({ "to": "down" }))?;
    let moved = survey_of(client)?;
    let columns = moved["columns"].as_u64().unwrap_or(0);
    check(
        moved["active"] == 1 + columns,
        &format!(
            "Right and Down move the active photo ({active} → {})",
            moved["active"]
        ),
    )?;
    client.execute("cull.flag", json!({ "flag": "pick" }))?;
    client.execute("cull.rate", json!({ "stars": 3, "advance": true }))?;
    let culled = survey_of(client)?;
    let tile = &culled["tiles"][1 + columns as usize];
    check(
        tile["culling"]["flag"] == "pick" && tile["culling"]["rating"] == 3,
        &format!("culling applies to the active photo: {tile}"),
    )?;
    check(
        culled["active"] == 2 + columns,
        "Shift (advance) moves on to the next photo",
    )?;
    // `/` (survey.remove) and a tile's × take photos out; they stay
    // selected.
    client.execute("survey.remove", json!({}))?;
    client.call("ui.click", json!({ "id": "survey.remove.0" }))?;
    let removed = client.call("ui.inspect", json!({}))?;
    check(
        removed["survey"]["count"] == SURVEY_PHOTOS - 2
            && removed["library"]["selection"] == SURVEY_PHOTOS,
        &format!(
            "two photos leave the survey, not the selection: {}",
            removed["survey"]["count"]
        ),
    )?;
    let peak = resident(&removed, "peak_resident");
    eprintln!(
        "surveying 12: resident {:.0} MiB, peak resident {:.0} MiB (budget {:.0} MiB)",
        mib(resident(&removed, "resident")),
        mib(peak),
        mib(MEMORY_BUDGET),
    );
    check(
        peak == 0.0 || peak <= MEMORY_BUDGET,
        "the process stays within its memory budget",
    )?;
    let open_files = &removed["open_files"];
    eprintln!(
        "surveying 12: {} open files (budget {}), limit {}",
        open_files["count"], open_files["budget"], open_files["limit"],
    );
    check(
        open_files["count"].as_u64().is_none_or(|count| {
            open_files["budget"]
                .as_u64()
                .is_some_and(|budget| count <= budget)
        }),
        &format!("the process stays within its open-file budget: {open_files}"),
    )?;
    // Unless the hard limit (`ulimit -Hn`) is no higher.
    check(
        open_files["limit"].as_u64().is_none_or(|limit| {
            limit > LAUNCH_OPEN_FILES || open_files["hard_limit"].as_u64() == Some(limit)
        }),
        &format!("the app raised macOS's open-file limit: {open_files}"),
    )?;
    client.execute("survey.end", json!({}))?;
    let ended = client.call("ui.inspect", json!({}))?;
    check(
        ended["mode"] == "library" && ended["library"]["selection"] == SURVEY_PHOTOS,
        "Esc returns to the grid with the selection",
    )?;

    // Four photos survey 2×2; D opens the active one in Develop.
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.select", json!({ "index": 3, "extend": true }))?;
    client.execute("library.survey", json!({}))?;
    let four = survey_settled(client, "survey of 4")?;
    check_survey(&four, 4)?;
    check(
        four["survey"]["columns"] == 2 && four["survey"]["rows"] == 2,
        &format!(
            "four photos survey 2×2: {}×{}",
            four["survey"]["columns"], four["survey"]["rows"]
        ),
    )?;
    client.screenshot("07-survey-4")?;
    client.execute("survey.move", json!({ "to": "end" }))?;
    let name = survey_of(client)?["active_name"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    client.execute("survey.develop", json!({}))?;
    let developed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        developed["inspect"]["mode"] == "develop"
            && developed["inspect"]["file"]
                .as_str()
                .is_some_and(|file| !name.is_empty() && file.ends_with(&name)),
        &format!("D opens the active photo, {name}, in Develop"),
    )?;
    client.execute("view.grid", json!({}))?;
    let back = client.call("ui.inspect", json!({}))?;
    check(
        back["mode"] == "library" && back["library"]["selection"] == 4,
        "G returns to the grid with the surveyed photos selected",
    )?;
    client.execute(
        "library.open_folder",
        json!({ "path": folder.to_str().ok_or("the folder path is not UTF-8")? }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(())
}

/// Waits until every survey tile shows its sized preview.
fn survey_settled(client: &mut Client, stage: &str) -> Result<Value, Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
    loop {
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        let inspect = client.call("ui.inspect", json!({}))?;
        check(inspect["mode"] == "survey", &format!("{stage}: surveying"))?;
        if inspect["survey"]["sharp"] == true {
            return Ok(inspect);
        }
        if Instant::now() > deadline {
            return Err(
                format!("{stage}: the tiles never got sharp: {}", inspect["survey"]).into(),
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `count` tiles, inside the stage and apart, each preview at least the
/// size its photo shows at (physical px).
fn check_survey(inspect: &Value, count: usize) -> Result<(), Box<dyn Error>> {
    let survey = &inspect["survey"];
    check(
        survey["count"] == count,
        &format!("{count} photos surveyed: {}", survey["count"]),
    )?;
    let (width, height) = (
        number(&survey["stage"]["width"]).unwrap_or(0.0),
        number(&survey["stage"]["height"]).unwrap_or(0.0),
    );
    let tiles = survey["tiles"]
        .as_array()
        .ok_or("the survey has no tiles")?;
    check(tiles.len() == count, "every photo has a tile")?;
    let rect = |value: &Value| -> [f64; 4] {
        ["x", "y", "width", "height"].map(|key| number(&value[key]).unwrap_or(f64::NAN))
    };
    let mut long_edges = Vec::new();
    for (index, tile) in tiles.iter().enumerate() {
        let cell = rect(&tile["cell"]);
        check(
            cell[0] >= 0.0
                && cell[1] >= 0.0
                && cell[0] + cell[2] <= width + 1.0
                && cell[1] + cell[3] <= height + 1.0,
            &format!("tile {index} is inside the {width}×{height} stage: {cell:?}"),
        )?;
        for other in &tiles[index + 1..] {
            let other = rect(&other["cell"]);
            check(
                cell[0] + cell[2] <= other[0] + 1.0
                    || other[0] + other[2] <= cell[0] + 1.0
                    || cell[1] + cell[3] <= other[1] + 1.0
                    || other[1] + other[3] <= cell[1] + 1.0,
                "tiles do not overlap",
            )?;
        }
        let long_edge = number(&tile["long_edge_px"]).unwrap_or(f64::INFINITY);
        let pixels = tile["pixels"].as_array().ok_or("a tile has no pixels")?;
        let shown = pixels.iter().filter_map(number).fold(0.0, f64::max);
        check(
            tile["sharp"] == true && shown + 1.0 >= long_edge,
            &format!("tile {index} is sharp: {shown} px for {long_edge} px"),
        )?;
        long_edges.push(long_edge);
    }
    eprintln!(
        "survey of {count} in a {width:.0}×{height:.0} stage at {}x: tiles {:.0}–{:.0} px long (physical)",
        survey["scale_factor"],
        long_edges.iter().copied().fold(f64::INFINITY, f64::min),
        long_edges.iter().copied().fold(0.0, f64::max),
    );
    Ok(())
}

/// The crop tool's straighten ruler (#120): its button turns it on, a line
/// drawn 4° down to the right turns the photo 4° anticlockwise and the
/// ruler goes off, with the tool still open; leaving a ruler turned on
/// again (Esc) turns nothing. The caller cancels the tool.
/// The crop tool's view (#142): it fits the photo turned at the largest
/// angle so far, not the whole square the photo turns in, so at 0° the
/// photo is about as large as at Develop's Fit; at 20° it fits the turned
/// photo, within the viewport.
fn crop_view(client: &mut Client, develop_fit: &Value) -> Result<(), Box<dyn Error>> {
    let size =
        |index: usize| number(&develop_fit["framing"]["output"][index]).ok_or("no framing output");
    let (width, height) = (size(0)?, size(1)?);
    let develop_zoom = number(&develop_fit["views"][0]["zoom"]).ok_or("no Develop zoom")?;
    check(
        develop_fit["views"][0]["fit"] == true,
        "Develop is at Fit before the crop tool",
    )?;
    let develop_width = width * develop_zoom;
    let level = client.screenshot("03-crop-0deg")?;
    let view = level["inspect"]["crop"]["view"].clone();
    eprintln!("crop view at 0°: {view} (Develop's Fit: {develop_width:.0} px wide)");
    let rect = |value: &Value| -> Option<[f64; 4]> {
        Some([
            number(&value[0])?,
            number(&value[1])?,
            number(&value[2])?,
            number(&value[3])?,
        ])
    };
    let photo = rect(&view["photo_on_screen"]).ok_or("no photo rect")?;
    let viewport = (
        number(&view["viewport"][0]).ok_or("no viewport")?,
        number(&view["viewport"][1]).ok_or("no viewport")?,
    );
    check(view["fit"] == true, "the crop tool opens at Fit")?;
    let shown = photo[2] - photo[0];
    // Fitting the whole square the photo turns in showed it at about
    // 55-60 % of Develop's Fit.
    let side = width.hypot(height).ceil();
    let square = width * viewport.0.min(viewport.1) / side;
    check(
        shown > 0.75 * develop_width && shown > 1.3 * square,
        "at 0° the photo is about as large as at Develop's Fit",
    )?;
    let inside = |photo: [f64; 4]| {
        photo[0] >= -0.5
            && photo[1] >= -0.5
            && photo[2] <= viewport.0 + 0.5
            && photo[3] <= viewport.1 + 0.5
    };
    check(inside(photo), "the photo is all in the viewport")?;
    // A lens profile (#92) bends the photo's outline past the output at its
    // corners, so the turned extent comes from the outline fitted at 0°.
    let level_fit = rect(&view["fit_rect"]).ok_or("no fit rect")?;
    let (width, height) = (level_fit[2] - level_fit[0], level_fit[3] - level_fit[1]);
    check(
        width + 0.5 >= size(0)? && height + 0.5 >= size(1)?,
        "at 0° the view fits at least the output",
    )?;

    client.execute("crop.straighten", json!({ "degrees": 20.0 }))?;
    let turned = client.screenshot("03-crop-20deg")?;
    let view = turned["inspect"]["crop"]["view"].clone();
    eprintln!("crop view at 20°: {view}");
    let fitted = rect(&view["fit_rect"]).ok_or("no fit rect")?;
    let (sin, cos) = 20_f64.to_radians().sin_cos();
    check(
        view["fit"] == true
            && (fitted[2] - fitted[0] - (width * cos + height * sin)).abs() < 2.0
            && (fitted[3] - fitted[1] - (width * sin + height * cos)).abs() < 2.0,
        "at 20° the view fits the turned photo",
    )?;
    let turned_photo = rect(&view["photo_on_screen"]).ok_or("no photo rect")?;
    check(
        inside(turned_photo) && turned_photo[2] - turned_photo[0] < shown,
        "the turned photo fits in the viewport",
    )?;
    client.execute("crop.straighten", json!({ "degrees": 0.0 }))?;
    let level_again = client.call("ui.inspect", json!({}))?;
    check(
        level_again["crop"]["view"]["zoom"] == view["zoom"],
        "back at 0° the view keeps the 20° fit and does not breathe",
    )?;
    client.check_labelled("the crop tool's view")
}

/// The crop tool's side panel (#177): Crop & Straighten replaces the
/// Develop panel while the tool is open, the photo keeps its viewport,
/// the aspect list opens over the panel and picks by a click, `crop.lock`
/// and `crop.overlay` change what the panel shows, and Cancel brings the
/// Develop panel back with nothing recorded.
fn crop_panel(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let ids = |client: &mut Client| -> Result<Vec<String>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({}))?;
        Ok(found["widgets"]
            .as_array()
            .ok_or("no widgets")?
            .iter()
            .filter_map(|widget| widget["id"].as_str().map(str::to_owned))
            .collect())
    };
    let viewport = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": "develop.viewport" }))?;
        Ok(found["widgets"][0]["rect"].clone())
    };
    let before =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    let photo_area = viewport(client)?;
    client.execute("crop.toggle", json!({}))?;
    let shown = ids(client)?;
    for id in [
        "crop.reset_geometry",
        "crop.aspect",
        "crop.lock",
        "slider.crop.straighten",
        "crop.overlay",
        "crop.section.transform",
        "slider.geometry.perspective_vertical",
        "crop.section.lens",
        "slider.geometry.distortion",
        "crop.cancel",
        "crop.done",
    ] {
        check(
            shown.iter().any(|shown| shown == id),
            &format!("the crop panel shows {id}"),
        )?;
    }
    check(
        !shown.iter().any(|id| id == "slider.light.exposure"),
        "the tone sections are hidden while cropping",
    )?;
    check(
        viewport(client)? == photo_area,
        "nothing sits under the photo: its viewport is as in Develop",
    )?;

    client.call("ui.click", json!({ "id": "crop.aspect" }))?;
    let listed = client.screenshot("03-crop-panel-aspect")?;
    check(
        ids(client)?.iter().any(|id| id == "crop.aspect.as_shot"),
        "the aspect list opens with As Shot",
    )?;
    client.check_labelled("the aspect list")?;
    client.call("ui.click", json!({ "id": "crop.aspect.4:5" }))?;
    client.execute("crop.overlay", json!({ "overlay": "grid" }))?;
    let shot = client.screenshot("03-crop-panel")?;
    let crop = &shot["inspect"]["crop"];
    check(
        crop["preset"] == "4:5" && crop["locked"] == true && crop["overlay"] == "grid",
        &format!("a click picks 4:5, locked, under a grid: {crop}"),
    )?;
    check(
        listed["inspect"]["history"] == before["history"],
        "opening the list records nothing",
    )?;
    client.execute("crop.lock", json!({ "locked": false }))?;
    let unlocked = client.call("ui.inspect", json!({}))?["crop"].clone();
    check(
        unlocked["locked"] == false && unlocked["preset"] == "Free",
        "crop.lock frees the ratio",
    )?;
    client.execute("crop.overlay", json!({ "overlay": "thirds" }))?;

    // Hover hints and the rotate zone (#186).
    let widget = |client: &mut Client, id: &str| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        Ok(found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .cloned()
            .unwrap_or(Value::Null))
    };
    client.call("ui.hover", json!({ "id": "crop.flip" }))?;
    check(
        widget(client, "ui.hint")?.is_null(),
        "a hint waits a moment before it shows",
    )?;
    // The hint's own delay is short; wait for it to show, not for a time.
    let deadline = Instant::now() + Duration::from_secs(10);
    while widget(client, "ui.hint")?.is_null() {
        check(
            Instant::now() < deadline,
            "hovering Flip shows a hint within 10 s",
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    client.screenshot("03-crop-hint-flip")?;
    let hint = widget(client, "ui.hint")?;
    check(
        hint["label"]
            .as_str()
            .is_some_and(|label| label.starts_with("Flip Horizontal")),
        &format!("hovering Flip names it: {hint}"),
    )?;
    let scale =
        number(&client.call("ui.inspect", json!({}))?["window"]["scale_factor"]).unwrap_or(1.0);
    let area = viewport(client)?;
    let rect = client.call("ui.inspect", json!({}))?["crop"]["rect"].clone();
    let (Some(width), Some(height), Some(right), Some(top)) = (
        number(&area["width"]),
        number(&area["height"]),
        number(&rect[2]),
        number(&rect[1]),
    ) else {
        return Err(format!("no crop rect in {area} {rect}").into());
    };
    // Diagonally past the top-right handle, in the band the fit keeps free.
    const PAST_CORNER: f64 = 14.0;
    client.call(
        "ui.hover",
        json!({
            "id": "develop.viewport",
            "x": (right / scale + PAST_CORNER) / width,
            "y": (top / scale - PAST_CORNER) / height,
        }),
    )?;
    let corner = client.screenshot("03-crop-rotate-corner")?;
    check(
        corner["inspect"]["crop"]["cursor"] == "rotate"
            && !widget(client, "crop.rotate_cursor")?.is_null()
            && widget(client, "ui.hint")?.is_null(),
        &format!(
            "past a corner the pointer turns into the rotate glyph: {}",
            corner["inspect"]["crop"]
        ),
    )?;
    client.execute("crop.cancel", json!({}))?;
    let after =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    check(
        after["crop"].is_null()
            && after["history"] == before["history"]
            && after["framing"] == before["framing"],
        "Cancel leaves no step",
    )?;
    check(
        ids(client)?.iter().any(|id| id == "slider.light.exposure"),
        "the Develop panel is back",
    )
}

/// At 100 % in the crop tool (#142), the ruler draws at the pointer: the
/// screenshot holds the line mid-drag, and letting go levels it as at Fit.
fn crop_zoomed_ruler(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const TILT_DEGREES: f64 = 3.0;
    client.execute("crop.straighten", json!({ "degrees": 0.0 }))?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    // As a person would, once the zoom has glided there (#71).
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("crop.ruler", json!({}))?;
    let run = 360.0;
    let (dx, dy) = (run, -run * TILT_DEGREES.to_radians().tan());
    let canvas = json!({ "id": "crop.ruler.canvas", "x": 0.25, "y": 0.5 });
    let mut held = canvas.clone();
    held["dx"] = json!(dx);
    held["dy"] = json!(dy);
    held["release"] = json!(false);
    client.call("ui.drag", held)?;
    let drawing = client.screenshot("03-crop-zoomed-ruler")?;
    let state = drawing["inspect"]["crop"].clone();
    eprintln!("zoomed ruler: {}", state["view"]);
    check(
        number(&state["view"]["zoom"]) == Some(1.0) && state["view"]["fit"] == false,
        "the crop tool is at 100 %",
    )?;
    check(
        state["ruler"] == true && state["ruler_drawing"] == true,
        "the ruler line is drawn mid-drag",
    )?;
    let mut release = canvas;
    release["dx"] = json!(dx);
    release["dy"] = json!(dy);
    client.call("ui.release", release)?;
    let after = client.call("ui.inspect", json!({}))?["crop"].clone();
    check(
        after["ruler"] == false
            && number(&after["straighten"])
                .is_some_and(|degrees| (degrees - TILT_DEGREES).abs() < 0.2),
        "at 100 % the ruler levels the line as at Fit",
    )?;
    check(
        number(&after["view"]["zoom"]) == Some(1.0),
        "the ruler keeps the zoom",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    // Once it has glided there (#71).
    let fit = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]["crop"]["view"].clone();
    check(
        fit["fit"] == true,
        "F and the Fit preset fit the crop view again",
    )
}

fn straighten_ruler(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const TILT_DEGREES: f64 = 4.0;
    let crop = |inspect: &Value| inspect["inspect"]["crop"].clone();
    let history = client.call("ui.inspect", json!({}))?["history"].clone();
    client.call("ui.click", json!({ "id": "crop.ruler" }))?;
    let on = client.call("ui.inspect", json!({}))?;
    check(on["crop"]["ruler"] == true, "the Ruler button turns it on")?;
    client.check_labelled("the straighten ruler")?;
    let run = 300.0;
    client.call(
        "ui.drag",
        json!({
            "id": "crop.ruler.canvas",
            "x": 0.3,
            "y": 0.45,
            "dx": run,
            "dy": run * TILT_DEGREES.to_radians().tan(),
        }),
    )?;
    let levelled = client.screenshot("03-ruler")?;
    let state = crop(&levelled);
    eprintln!("ruler: {state}");
    check(state["ruler"] == false, "drawing a line ends the ruler")?;
    check(
        number(&state["straighten"]).is_some_and(|degrees| (degrees + TILT_DEGREES).abs() < 0.2),
        "the ruler levels the line",
    )?;
    check(state["changed"] == true, "the turn is a crop tool change")?;
    check(
        levelled["inspect"]["history"] == history,
        "nothing is recorded until Done",
    )?;
    // L and Esc run these two.
    client.execute("crop.ruler", json!({}))?;
    client.execute("crop.ruler_cancel", json!({}))?;
    let after = client.call("ui.inspect", json!({}))?;
    check(
        after["crop"]["ruler"] == false
            && number(&after["crop"]["straighten"]) == number(&state["straighten"]),
        "leaving the ruler keeps the tool and its angle",
    )
}

/// Guided perspective (#129): in the crop tool, the Guided button turns it
/// on and two guides drawn along the GFX fixture's Ferry Building clock
/// tower (whose edges are close to plumb already) solve a small Vertical
/// and straighten; the guides end up plumb, Done commits the values as
/// one "Crop" step with the guides kept (#136). Opening the tool again
/// shows them where they were drawn without solving or re-developing, and
/// a quarter turn carries them with the photo (Cancel drops it); undo takes
/// the step back so the steps after start from an uncorrected photo with no
/// guides. Other photos only check that guides solve.
fn guided_perspective(client: &mut Client) -> Result<(), Box<dyn Error>> {
    // The tower's left and right edges below the belfry, as fractions of
    // the oriented frame (measured on a render of the fixture).
    const TOWER: [((f64, f64), (f64, f64)); 2] = [
        ((0.4658, 0.6098), (0.4658, 0.3824)),
        ((0.5342, 0.6098), (0.5349, 0.3824)),
    ];
    let framing = client.call("ui.inspect", json!({}))?["framing"].clone();
    let file = client.call("ui.inspect", json!({}))?["file"].clone();
    let ferry = file
        .as_str()
        .is_some_and(|file| file.contains("gfx-50r-iso100"));
    let width = number(&framing["output"][0]).ok_or("no framing output")?;
    let height = number(&framing["output"][1]).ok_or("no framing output")?;
    check(
        framing["warped"] == false && framing["crop"] == json!([0.0, 0.0, 1.0, 1.0]),
        "the photo starts uncorrected and uncropped",
    )?;
    let history = client.call("ui.inspect", json!({}))?["history"].clone();
    client.execute("crop.toggle", json!({}))?;
    client.call("ui.click", json!({ "id": "crop.guided" }))?;
    let on = client.call("ui.inspect", json!({}))?;
    check(
        on["crop"]["guided"]["active"] == true,
        "the Guided button turns it on",
    )?;
    client.check_labelled("guided perspective")?;
    let canvas = client.call("ui.widgets", json!({ "contains": "crop.guided.canvas" }))?;
    let rect = &canvas["widgets"][0]["rect"];
    let (view_w, view_h) = (
        number(&rect["width"]).ok_or("no canvas width")?,
        number(&rect["height"]).ok_or("no canvas height")?,
    );
    // The tool fits the uncorrected photo in the canvas (#142); `ui.inspect`
    // says where, in the canvas's physical px.
    let view = &on["crop"]["view"];
    let photo = |index: usize| number(&view["photo_on_screen"][index]).ok_or("no photo rect");
    let (left, top, right, bottom) = (photo(0)?, photo(1)?, photo(2)?, photo(3)?);
    let viewport = (
        number(&view["viewport"][0]).ok_or("no viewport")?,
        number(&view["viewport"][1]).ok_or("no viewport")?,
    );
    let scale = number(&canvas["scale_factor"]).ok_or("no scale factor")?;
    check(
        (view_w * scale - viewport.0).abs() < 2.0 && (view_h * scale - viewport.1).abs() < 2.0,
        "the guides canvas covers the viewport",
    )?;
    let at = |(u, v): (f64, f64)| {
        (
            (left + u * (right - left)) / viewport.0,
            (top + v * (bottom - top)) / viewport.1,
        )
    };
    let guides = if ferry {
        TOWER
    } else {
        [((0.3, 0.8), (0.32, 0.2)), ((0.7, 0.8), (0.68, 0.2))]
    };
    for (from, to) in guides {
        let start = at(from);
        let end = at(to);
        client.call(
            "ui.drag",
            json!({
                "id": "crop.guided.canvas",
                "x": start.0,
                "y": start.1,
                "dx": (end.0 - start.0) * view_w,
                "dy": (end.1 - start.1) * view_h,
            }),
        )?;
    }
    let shot = client.screenshot("03-guided")?;
    let guided = shot["inspect"]["crop"]["guided"].clone();
    eprintln!("guided: {guided}");
    let drawn = guided["guides"].as_array().ok_or("no guides")?;
    check(
        drawn.len() == 2 && drawn.iter().all(|guide| guide["axis"] == "vertical"),
        "two vertical guides",
    )?;
    for (guide, (from, _)) in drawn.iter().zip(guides) {
        let x = number(&guide["start"][0]).ok_or("no guide start")?;
        check(
            (x / width - from.0).abs() < 0.005,
            "each guide is where it was drawn",
        )?;
    }
    check(
        guided["solved"]["vertical"] == true && guided["solved"]["consistent"] == true,
        "two verticals solve Vertical",
    )?;
    let vertical = number(&guided["perspective_vertical"]).ok_or("no Vertical")?;
    let straighten = number(&guided["straighten"]).ok_or("no straighten")?;
    if ferry {
        check(
            vertical.abs() < 10.0 && straighten.abs() < 1.0,
            "the tower is nearly plumb already",
        )?;
    } else {
        check(vertical < -5.0, "converging guides solve a keystone")?;
    }
    check(
        shot["inspect"]["history"] == history,
        "nothing is recorded until Done",
    )?;
    client.execute("crop.done", json!({}))?;
    let done = client.call("ui.inspect", json!({}))?;
    let warp = &done["framing"]["warp"];
    eprintln!("guided: Vertical {vertical:+.2}, straighten {straighten:+.3}°; committed {warp}");
    check(
        number(&warp[0]).is_some_and(|committed| (committed - vertical).abs() < 1e-3)
            && done["history"]["undo"] == "Undo Crop",
        "Done commits the solved values as one Crop step",
    )?;
    let kept = done["guides"]["guides"].clone();
    eprintln!("guided: kept {}", done["guides"]);
    let as_shot = kept.as_array().ok_or("no kept guides")?;
    check(
        as_shot.len() == 2 && as_shot.iter().all(|guide| guide["axis"] == "vertical"),
        "Done keeps the two guides with the edit",
    )?;
    for (guide, (from, to)) in as_shot.iter().zip(guides) {
        let end = |key: &str, index: usize| number(&guide[key][index]).unwrap_or(f64::NAN);
        check(
            (end("start", 0) - from.0).abs() < 0.005
                && (end("start", 1) - from.1).abs() < 0.005
                && (end("end", 0) - to.0).abs() < 0.005
                && (end("end", 1) - to.1).abs() < 0.005,
            "each guide is kept as shot where it was drawn",
        )?;
    }

    // Leaving the tool and opening it again shows the kept guides, as
    // they were and unsolved; nothing re-develops for them.
    client.execute("crop.toggle", json!({}))?;
    client.execute("crop.guided", json!({}))?;
    let restored = client.screenshot("03-guided-kept")?;
    let again = &restored["inspect"]["crop"]["guided"];
    eprintln!("guided again: {again}");
    check(
        again["active"] == true && again["kept"] == true && again["as_shot"] == kept,
        "opening the crop tool again restores the guides",
    )?;
    let near = |a: &Value, b: &Value, tolerance: f64| {
        number(a)
            .zip(number(b))
            .is_some_and(|(a, b)| (a - b).abs() < tolerance)
    };
    let same_guides = |a: &Value, b: &Value| {
        a.as_array().zip(b.as_array()).is_some_and(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a["axis"] == b["axis"]
                        && ["start", "end"].iter().all(|end| {
                            (0..2).all(|index| near(&a[end][index], &b[end][index], 0.05))
                        })
                })
        })
    };
    check(
        same_guides(&again["guides"], &guided["guides"]),
        "they are shown where they were drawn",
    )?;
    check(
        near(
            &again["perspective_vertical"],
            &guided["perspective_vertical"],
            1e-3,
        ) && near(&again["straighten"], &guided["straighten"], 1e-3),
        "restoring them solves nothing",
    )?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    eprintln!(
        "guided: stage runs {:?} -> {:?}",
        runs(&shot),
        runs(&restored)
    );
    check(
        runs(&restored) == runs(&shot) && runs(&shot).iter().all(Option::is_some),
        "committing and restoring guides re-runs no develop stage",
    )?;

    // A quarter turn right carries them with the photo: level now, the
    // as-shot point (u, v) at (1 − v, u) of the turned frame.
    client.execute("crop.rotate", json!({ "clockwise": true }))?;
    let turned = client.screenshot("03-guided-turned")?;
    let turned = &turned["inspect"]["crop"]["guided"];
    eprintln!("guided turned: {turned}");
    let shown = turned["guides"].as_array().ok_or("no turned guides")?;
    check(
        shown.len() == 2
            && shown.iter().all(|guide| guide["axis"] == "horizontal")
            && turned["as_shot"] == kept
            && turned["kept"] == true,
        "a quarter turn keeps the guides, level on the turned photo",
    )?;
    for (guide, (from, _)) in shown.iter().zip(guides) {
        let x = number(&guide["start"][0]).ok_or("no guide start")?;
        let y = number(&guide["start"][1]).ok_or("no guide start")?;
        check(
            (x / height - (1.0 - from.1)).abs() < 0.005 && (y / width - from.0).abs() < 0.005,
            "each guide turns with the photo",
        )?;
    }
    client.execute("crop.cancel", json!({}))?;
    let cancelled = client.call("ui.inspect", json!({}))?;
    check(
        cancelled["guides"]["guides"] == kept && cancelled["history"] == done["history"],
        "Cancel drops the turn and keeps the guides",
    )?;

    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.inspect", json!({}))?;
    check(
        undone["framing"]["warped"] == false
            && undone["history"]["undo"] == history["undo"]
            && undone["history"]["redo"] == "Redo Crop",
        "undo takes the guided correction back",
    )?;
    check(
        undone["guides"]["guides"] == json!([]),
        "and the guides with it",
    )
}

/// Perspective and distortion (#121): a strong keystone and barrel
/// correction (`develop.set`, one step) re-frames without re-developing
/// (beyond the newly visible tiles of a finer level, when Fit zooms in),
/// the crop auto-fits so no corner shows anything but the photo, and the
/// export is the warped picture at the fitted crop's aspect, at a bounded
/// long edge (render-core's tests check the original size, #148). Back at
/// 0 the framing and the exported JPEG are exactly the ones before.
fn perspective(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const VERTICAL: f64 = -60.0;
    const DISTORTION: f64 = 40.0;
    const PREVIEW_EDGE: &str = "1024";
    let ids = ["geometry.perspective_vertical", "geometry.distortion"];
    // Lens starts collapsed (#204); `lens_profile` closes it again.
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": true }),
    )?;
    show_panel_row(client, &format!("slider.{}", ids[1]))?;
    let before = client.screenshot("03-perspective-before")?;
    let framing = |shot: &Value| shot["inspect"]["framing"].clone();
    let original = framing(&before);
    eprintln!("framing before: {original}");
    check(
        original["warped"] == false && original["outline_outside"] == 0,
        "the photo starts uncorrected",
    )?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    // Every export is at a small size, which develops quickly even in a
    // debug build on a busy machine (#148).
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;

    let history = before["inspect"]["history"]["undo"].clone();
    client.execute(
        "develop.set",
        json!({ ids[0]: VERTICAL, ids[1]: DISTORTION }),
    )?;
    let after = client.screenshot("03-perspective")?;
    let warped = framing(&after);
    eprintln!(
        "framing V {VERTICAL:+} D {DISTORTION:+}: {warped}; stage runs {:?} -> {:?}",
        runs(&before),
        runs(&after)
    );
    let controls = &after["inspect"]["controls"];
    check(
        controls[ids[0]].as_f64() == Some(VERTICAL)
            && controls[ids[1]].as_f64() == Some(DISTORTION),
        "develop.set reaches the perspective and distortion sliders",
    )?;
    check(
        after["inspect"]["history"]["undo"] != history,
        "the correction is an undo step",
    )?;
    // Geometry is in no stage key: at the same level a correction only
    // re-frames. The fitted crop is smaller, so Fit zooms in, and may need
    // the next finer level (the GFX at 1314 px high: 0.252 -> 0.285, past
    // binned 1:4); then only that level's newly visible tiles develop.
    let view = |shot: &Value| shot["inspect"]["render"]["view"].clone();
    let (level_before, level_after) = (
        view(&before)["level"].clone(),
        view(&after)["level"].clone(),
    );
    if level_after == level_before {
        check(
            runs(&after) == runs(&before),
            "a correction re-frames without re-running the develop stages",
        )?;
    } else {
        let visible = view(&after)["visible_tiles"]
            .as_u64()
            .ok_or("no visible tiles")?;
        let grew =
            |index: usize| runs(&after)[index].unwrap_or(0) - runs(&before)[index].unwrap_or(0);
        check(
            grew(0) <= visible && grew(1) == 0 && grew(2) <= visible,
            &format!(
                "a correction that zooms Fit from {level_before} to {level_after} develops at most its {visible} visible tiles"
            ),
        )?;
    }
    check(
        warped["warped"] == true && warped["outline_outside"] == 0,
        "the crop auto-fits: every outline pixel has a source",
    )?;
    let size = |framing: &Value| -> Option<(u64, u64)> {
        Some((
            framing["output"][0].as_u64()?,
            framing["output"][1].as_u64()?,
        ))
    };
    let (Some((w0, h0)), Some((w1, h1))) = (size(&original), size(&warped)) else {
        return Err("the framing has no output size".into());
    };
    check(
        w1 < w0 && h1 < h0 && (w1 as f64 / h1 as f64 - w0 as f64 / h0 as f64).abs() < 0.01,
        "the fitted crop shrinks and keeps its aspect",
    )?;
    let corrected = export_once(client, &dir.join("warped"), PREVIEW_EDGE)?;
    check(corrected != plain, "the export shows the correction")?;
    // The export at the bounded size is the fitted crop scaled to it, as
    // render-core rounds (#148): a debug build exports the warped original
    // size too slowly under load, and render-core's tests check that size.
    let decoded = image::load_from_memory(&corrected)?.to_rgb8();
    let edge: u64 = PREVIEW_EDGE.parse()?;
    let long = w1.max(h1);
    let fitted = |side: u64| ((side * edge + long / 2) / long).max(1);
    let expected = if long > edge {
        (fitted(w1), fitted(h1))
    } else {
        (w1, h1)
    };
    check(
        (u64::from(decoded.width()), u64::from(decoded.height())) == expected,
        &format!(
            "the export is the fitted crop at a {edge} px long edge: {}x{} vs {}x{} (from {w1}x{h1})",
            decoded.width(),
            decoded.height(),
            expected.0,
            expected.1
        ),
    )?;
    let (w, h) = (decoded.width(), decoded.height());
    for (x0, y0) in [(0, 0), (w - 4, 0), (0, h - 4), (w - 4, h - 4)] {
        let fill = (x0..x0 + 4)
            .flat_map(|x| (y0..y0 + 4).map(move |y| (x, y)))
            .all(|(x, y)| {
                decoded
                    .get_pixel(x, y)
                    .0
                    .iter()
                    .all(|&channel| channel <= 3)
            });
        check(
            !fill,
            &format!("the export's corner at {x0},{y0} is photo, not fill"),
        )?;
    }

    client.execute("develop.set", json!({ ids[0]: 0.0, ids[1]: 0.0 }))?;
    let restored = client.screenshot("03-perspective-restored")?;
    check(
        framing(&restored) == original,
        &format!(
            "back at 0 the framing is exactly the original: {}",
            framing(&restored)
        ),
    )?;
    check(
        runs(&restored) == runs(&after),
        "back at 0 nothing develops again",
    )?;
    let again = export_once(client, &dir.join("restored"), PREVIEW_EDGE)?;
    check(
        again == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    eprintln!(
        "perspective: {w0}x{h0} -> {w1}x{h1} at V {VERTICAL:+} D {DISTORTION:+}, back to {w0}x{h0}"
    );
    Ok(())
}

/// Lens profile corrections (#92) on the first photo, the GFX 50R, whose
/// RAF embeds a distortion profile that process 7 corrects from import:
/// `03-lens-on.png` and `03-lens-off.png`. Develop ▸ Lens's checkbox turns
/// the correction off as one undo step and `develop.lens.profile` turns it
/// on again; both keep the output size and an outline with no pixel
/// outside the photo, and re-frame without re-running a develop stage
/// unless the file also has a lateral colour profile, which process 12
/// corrects in the mosaic (#167), so the photo re-develops. Exported
/// both ways, the corrected export lines up with the camera's own
/// (corrected) JPEG along the corners and the uncorrected one does not; on
/// again, the export is byte-identical to the first.
fn lens_profile(client: &mut Client, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    lens_profile_gated(client, dir, folder, &RAF_LENS).map(drop)
}

/// How a file's lens profile step is named and judged: its screenshots'
/// prefix, the corrected export's largest median corner misalignment
/// against the camera's JPEG (pixels at the 1024 px long edge) and how
/// many times smaller than the uncorrected one's it must be.
struct LensGate {
    shots: &'static str,
    on_median: f64,
    improvement: f64,
}

/// Fujifilm's profile matches the camera's JPEG to a fraction of a pixel.
const RAF_LENS: LensGate = LensGate {
    shots: "03-lens",
    on_median: 0.5,
    improvement: 4.0,
};

/// Nikon's in-file polynomial (#274) on the Z 50's kit lens at 20 mm
/// leaves the native Z zooms' wide-end residual: against the camera's JPEG
/// the corners measure 2.0 px corrected and 5.2 px uncorrected at the
/// 1024 px long edge (about 11 and 28 px at full size), on both fixtures.
/// So the gate is looser than Fujifilm's.
const NEF_LENS: LensGate = LensGate {
    shots: "03-nef-lens",
    on_median: 2.5,
    improvement: 2.0,
};

/// The exports with the profile on and off and the camera's JPEG, of a
/// photo whose profile [`lens_profile_gated`] checked.
type LensExports = (Vec<u8>, Vec<u8>, image::RgbImage);

/// [`lens_profile`] on the open photo, judged by `gate`; `None` when the
/// photo has no lens profile.
fn lens_profile_gated(
    client: &mut Client,
    dir: &Path,
    folder: &Path,
    gate: &LensGate,
) -> Result<Option<LensExports>, Box<dyn Error>> {
    const CHECKBOX: &str = "develop.lens.profile";
    const PREVIEW_EDGE: &str = "1024";
    let inspect = client.call("ui.inspect", json!({}))?;
    let file = inspect["file"].as_str().unwrap_or_default().to_string();
    let lens = &inspect["lens"];
    eprintln!("lens: {file}: {lens}");
    if lens["has_profile"] != true {
        eprintln!("lens: {file} has no lens profile; skipping the profile step");
        return Ok(None);
    }
    check(
        lens["applied"] == true
            && lens["available"] == true
            && inspect["process_version"]
                .as_u64()
                .is_some_and(|process| process >= 7),
        "process 7 and later correct the file's lens profile from import",
    )?;
    // Lens starts collapsed (#204); its checkbox is its first row.
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": true }),
    )?;
    show_panel_row(client, "slider.geometry.distortion")?;
    let on = client.screenshot(&format!("{}-on", gate.shots))?;
    let framing = |shot: &Value| shot["inspect"]["framing"].clone();
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    check(
        framing(&on)["lens_profile"] == true
            && framing(&on)["warped"] == false
            && framing(&on)["outline_outside"] == 0,
        &format!("the profile alone frames the whole photo: {}", framing(&on)),
    )?;
    let corrected = export_once(client, &dir.join("on"), PREVIEW_EDGE)?;

    let history = on["inspect"]["history"]["undo"].clone();
    client.call("ui.click", json!({ "id": CHECKBOX }))?;
    let off = client.screenshot(&format!("{}-off", gate.shots))?;
    let unchanged = |a: &Value, b: &Value, key: &str| a[key] == b[key];
    check(
        off["inspect"]["lens"]["enabled"] == false && off["inspect"]["lens"]["applied"] == false,
        "a click on the checkbox turns the profile off",
    )?;
    check(
        off["inspect"]["history"]["undo"] != history,
        "turning the profile off is an undo step",
    )?;
    // From process 12 (#167) the profile also corrects lateral colour in
    // the mosaic, so where the file has that profile the photo re-develops;
    // otherwise the profile only re-frames.
    let chromatic = on["inspect"]["lens"]["chromatic"]["applied"] == true;
    check(
        off["inspect"]["lens"]["chromatic"]["applied"] == false,
        "off, no lateral colour correction is applied",
    )?;
    if chromatic {
        check(
            runs(&off) != runs(&on),
            "the profile's lateral colour correction re-develops the photo",
        )?;
    } else {
        check(
            runs(&off) == runs(&on),
            "the profile re-frames without re-running the develop stages",
        )?;
    }
    check(
        framing(&off)["lens_profile"] == false
            && unchanged(&framing(&off), &framing(&on), "output")
            && framing(&off)["outline_outside"] == 0,
        &format!(
            "off, the output size is unchanged: {} vs {}",
            framing(&off)["output"],
            framing(&on)["output"]
        ),
    )?;
    let plain = export_once(client, &dir.join("off"), PREVIEW_EDGE)?;
    check(plain != corrected, "the export shows the correction")?;

    // Along the corners, against the camera's JPEG.
    let camera = crate::alignment::camera_jpeg(&folder.join(&file))?;
    let shifts = |export: &[u8]| -> Result<Vec<f64>, Box<dyn Error>> {
        crate::alignment::corner_shifts(&image::load_from_memory(export)?.to_rgb8(), &camera)
    };
    let (with, without) = (shifts(&corrected)?, shifts(&plain)?);
    let median = crate::alignment::median;
    eprintln!(
        "lens: corner misalignment against the camera's JPEG at a {PREVIEW_EDGE} px long edge: \
         off median {:.2} px {without:.2?}, on median {:.2} px {with:.2?}",
        median(&without),
        median(&with)
    );
    check(
        median(&with) < gate.on_median && median(&with) * gate.improvement < median(&without),
        &format!(
            "the corrected export lines up with the camera's JPEG at the corners: \
             {:.2} px on vs {:.2} px off",
            median(&with),
            median(&without)
        ),
    )?;

    client.execute(CHECKBOX, json!({ "enabled": true }))?;
    let again = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        again["inspect"]["lens"]["applied"] == true && again["inspect"]["framing"] == framing(&on),
        &format!(
            "develop.lens.profile turns it on again: {}",
            again["inspect"]["lens"]
        ),
    )?;
    let restored = export_once(client, &dir.join("again"), PREVIEW_EDGE)?;
    check(
        restored == corrected,
        "on again, the export is byte-identical to the first",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": false }),
    )?;
    Ok(Some((corrected, plain, camera)))
}

/// The committed Z 50 NEFs (#274) whose in-file distortion the demo
/// checks. Other NEFs, from other bodies, other image areas or in High
/// Efficiency, have no profile by design (#274), so a `--folder` run never
/// gates them.
const NEF_FIXTURES: [&str; 2] = [
    "nikon-z-50-iso250-12bit-lossless.nef",
    "nikon-z-50-iso250-14bit-lossless.nef",
];

/// Nikon Z 50 NEFs (#274), 12- and 14-bit lossless: each of
/// [`NEF_FIXTURES`] in the folder opens in Develop from the Library
/// (`03-nef-<file stem>.png`) with the in-file distortion polynomial
/// corrected from import, and goes through [`lens_profile_gated`] under
/// [`NEF_LENS`] (`03-nef-lens-on.png` and `-off.png` are the last file's).
/// Beside the exports, `corners-<stem>.png` puts the top-left corner of the
/// camera's JPEG, the uncorrected export and the corrected one side by
/// side, magnified. Skipped when the folder has none of them.
fn nikon_nef(client: &mut Client, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    let names: Vec<&str> = NEF_FIXTURES
        .into_iter()
        .filter(|name| folder.join(name).is_file())
        .collect();
    if names.is_empty() {
        eprintln!("nef: the folder has none of the Z 50 fixtures; skipping the NEF step");
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    // The steps after this one expect the photo and view it found.
    let before = client.call("ui.inspect", json!({}))?;
    let was_develop = before["mode"] == "develop";
    let was_file = before["library"]["current"]["file"]
        .as_str()
        .or_else(|| {
            before["file"]
                .as_str()
                .and_then(|file| Path::new(file).file_name()?.to_str())
        })
        .map(str::to_owned);
    let grid = |client: &mut Client| -> Result<(), Box<dyn Error>> {
        if client.call("ui.inspect", json!({}))?["mode"] != "library" {
            client.execute("view.grid", json!({}))?;
        }
        Ok(())
    };
    grid(client)?;
    let photos = client.call("ui.inspect", json!({}))?["library"]["photos"]
        .as_u64()
        .unwrap_or(0);
    let select = |client: &mut Client, name: &str| -> Result<bool, Box<dyn Error>> {
        for index in 0..photos {
            client.execute("library.select", json!({ "index": index }))?;
            let inspect = client.call("ui.inspect", json!({}))?;
            if inspect["library"]["current"]["file"] == name {
                return Ok(true);
            }
        }
        Ok(false)
    };
    for &name in &names {
        grid(client)?;
        check(select(client, name)?, &format!("the Library lists {name}"))?;
        client.execute("library.open", json!({}))?;
        show_panel_row(client, "slider.light.exposure")?;
        let stem = name
            .trim_end_matches(|c: char| c != '.')
            .trim_end_matches('.');
        let shot = client.screenshot(&format!("03-nef-{stem}"))?;
        let inspect = &shot["inspect"];
        eprintln!(
            "nef: {name}: lens {}, framing {}",
            inspect["lens"], inspect["framing"]
        );
        check(
            inspect["mode"] == "develop"
                && inspect["file"]
                    .as_str()
                    .is_some_and(|file| file.ends_with(name)),
            &format!("{name} opens in Develop"),
        )?;
        check(
            inspect["lens"]["has_profile"] == true && inspect["lens"]["applied"] == true,
            &format!("{name}'s in-file distortion profile is applied from import"),
        )?;
        let (corrected, plain, camera) =
            lens_profile_gated(client, &dir.join(stem), folder, &NEF_LENS)?
                .ok_or("the NEF's lens profile went missing")?;
        let corner = |image: &image::RgbImage| {
            let side = image.width() / 6;
            let crop = image::imageops::crop_imm(image, 0, 0, side, side).to_image();
            image::imageops::resize(
                &crop,
                side * 3,
                side * 3,
                image::imageops::FilterType::Nearest,
            )
        };
        let on = image::load_from_memory(&corrected)?.to_rgb8();
        let off = image::load_from_memory(&plain)?.to_rgb8();
        let camera = image::imageops::resize(
            &camera,
            on.width(),
            on.height(),
            image::imageops::FilterType::Triangle,
        );
        let tiles = [corner(&camera), corner(&off), corner(&on)];
        let (width, height) = (tiles[0].width(), tiles[0].height());
        let mut strip = image::RgbImage::from_pixel(width * 3 + 8, height, image::Rgb([0, 0, 0]));
        for (at, tile) in tiles.iter().enumerate() {
            image::imageops::replace(&mut strip, tile, i64::from(at as u32 * (width + 4)), 0);
        }
        let path = dir.join(format!("corners-{stem}.png"));
        let mut encoded = Vec::new();
        let mut encoder = png::Encoder::new(&mut encoded, strip.width(), strip.height());
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(strip.as_raw())?;
        writer.finish()?;
        fs::write(&path, encoded)?;
        eprintln!("nef: wrote {} (camera JPEG | off | on)", path.display());
    }
    grid(client)?;
    match was_file {
        Some(file) => check(select(client, &file)?, &format!("the Library lists {file}"))?,
        None => {
            client.execute("library.select", json!({ "index": 0 }))?;
        }
    }
    if was_develop {
        client.execute("library.open", json!({}))?;
    }
    Ok(())
}

/// The name template [`export_profiles`] saves: Thomas's web exports.
const WEB_TEMPLATE: &str = "{YYYY}/{MM}/{date}-{original}";

/// Export profiles and path templates (#298): two photos, a "Web & sharing"
/// profile saved from the dialog with output sharpening for Screen at
/// Standard (#300; `04-export-profile.png`, then Custom's sliders in
/// `04-export-sharpening-custom.png`), then File ▸
/// Export with ▸ Web & sharing, which exports without the dialog into
/// `Web/YYYY/MM/YYYYMMDD-<original>.jpg` at a long edge of 2000; with the
/// folder gone, Export with opens the dialog with the profile chosen and a
/// note (`04-export-with-missing-folder.png`), and its Export creates it.
fn export_profiles(client: &mut Client, dir: &Path, presets: &Path) -> Result<(), Box<dyn Error>> {
    let web = dir.join("Web");
    fs::create_dir_all(&web)?;
    let web_path = web
        .to_str()
        .ok_or("the export path is not UTF-8")?
        .to_owned();
    // The steps after this one expect the photo and view it found.
    let before = client.call("ui.inspect", json!({}))?;
    let was_develop = before["mode"] == "develop";
    if before["mode"] != "library" {
        client.execute("view.grid", json!({}))?;
    }
    let inspect = client.call("ui.inspect", json!({}))?;
    let was_file = inspect["library"]["current"]["file"]
        .as_str()
        .map(str::to_owned);
    let photos = inspect["library"]["photos"].as_u64().unwrap_or(0);
    check(photos >= 2, "the grid has two photos to export")?;
    let mut stems = Vec::new();
    for index in 0..2 {
        client.execute("library.select", json!({ "index": index }))?;
        let file = client.call("ui.inspect", json!({}))?["library"]["current"]["file"]
            .as_str()
            .ok_or("the grid has no current photo")?
            .to_owned();
        let stem = Path::new(&file)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or("the photo has no name")?
            .to_owned();
        stems.push(stem);
    }
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.select", json!({ "index": 1, "extend": true }))?;

    // The dialog: a folder, the size and the template, saved as a profile.
    client.execute("export.open", json!({}))?;
    client.execute("export.choose_folder", json!({ "path": web_path }))?;
    client.execute(
        "export.profile.save",
        json!({
            "name": "Web & sharing",
            "size": "2000",
            "template": WEB_TEMPLATE,
            "sharpen": "screen",
            "sharpen_level": "standard",
        }),
    )?;
    let shot = client.screenshot("04-export-profile")?;
    let state = &shot["inspect"]["export"];
    check(
        state["sharpen"]
            == json!({
                "for": "screen", "level": "standard",
                "amount": 70.0, "radius": 0.7, "threshold": 2.0,
            })
            && state["profile_summary"] == "2000 px, JPEG 90, Sharpen for Screen (Standard)",
        &format!(
            "the profile sharpens for Screen at Standard ({}, {})",
            state["sharpen"], state["profile_summary"]
        ),
    )?;
    eprintln!(
        "export profiles: {} chosen, template {}, e.g. {}",
        state["profile"], state["template"], state["example"]
    );
    check(
        state["profiles"] == json!(["Web & sharing"])
            && state["profile"] == "Web & sharing"
            && state["profile_modified"] == false,
        &format!("the dialog saved and chose “Web & sharing” ({state})"),
    )?;
    check(
        state["template"] == WEB_TEMPLATE && state["problem"] == "",
        &format!("the template is accepted ({})", state["problem"]),
    )?;
    let example = state["example"].as_str().unwrap_or_default().to_owned();
    check(
        dated_path(&example, &stems[0]),
        &format!(
            "the example is YYYY/MM/YYYYMMDD-{}.jpg ({example})",
            stems[0]
        ),
    )?;
    client.check_labelled("the export dialog with a profile")?;
    let saved = fs::read_to_string(presets.join("Export Profiles.json"))?;
    check(
        saved.contains("\"Web & sharing\"") && saved.contains(WEB_TEMPLATE),
        "the profile is in Export Profiles.json in the presets folder",
    )?;
    let saved: Value = serde_json::from_str(&saved)?;
    check(
        saved["profiles"][0]["sharpen"] == json!({ "for": "screen", "level": "standard" }),
        &format!(
            "Export Profiles.json has the sharpening ({})",
            saved["profiles"][0]["sharpen"]
        ),
    )?;

    // Custom shows its sliders, starting from Standard's values; back to
    // Standard, the dialog matches the profile again.
    let level = |client: &mut Client, index: usize| -> Result<Value, Box<dyn Error>> {
        client.call("ui.click", json!({ "id": "export.sharpen_level" }))?;
        client.call(
            "ui.click",
            json!({ "id": format!("export.sharpen_level.{index}") }),
        )?;
        Ok(client.call("ui.inspect", json!({}))?["export"].clone())
    };
    let sliders = |client: &mut Client| -> Result<Vec<String>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": "slider.export.sharpen" }))?;
        Ok(found["widgets"]
            .as_array()
            .ok_or("no widgets")?
            .iter()
            .filter_map(|widget| widget["id"].as_str().map(str::to_owned))
            .collect())
    };
    level(client, 3)?;
    let shot = client.screenshot("04-export-sharpening-custom")?;
    let state = &shot["inspect"]["export"];
    check(
        state["sharpen"]
            == json!({
                "for": "screen", "level": "custom",
                "amount": 70.0, "radius": 0.7, "threshold": 2.0,
            }),
        &format!("Custom starts from Standard ({})", state["sharpen"]),
    )?;
    let shown = sliders(client)?;
    for slider in [
        "slider.export.sharpen_amount",
        "slider.export.sharpen_radius",
        "slider.export.sharpen_threshold",
    ] {
        check(
            shown.iter().any(|id| id == slider),
            &format!("Custom shows {slider}"),
        )?;
    }
    client.check_labelled("the Custom sharpening sliders")?;
    let state = level(client, 1)?;
    check(
        state["sharpen"]["level"] == "standard" && state["profile_modified"] == false,
        &format!("back to Standard, as saved ({})", state["sharpen"]),
    )?;
    check(
        sliders(client)?.is_empty(),
        "the sliders show only for Custom",
    )?;
    client.call("ui.click", json!({ "id": "export.close" }))?;

    // File ▸ Export with ▸ Web & sharing: no dialog.
    let exported = |client: &mut Client, how: &str| -> Result<Vec<PathBuf>, Box<dyn Error>> {
        let deadline = Instant::now() + Duration::from_millis(SETTLE_TIMEOUT_MS);
        let export = loop {
            let inspect = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
            let export = inspect["inspect"]["export"].clone();
            if export["running"] == false && export["dialog_open"] == false {
                break export;
            }
            if Instant::now() > deadline {
                return Err(format!("{how} did not finish: {export}").into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        eprintln!("export profiles: {how}: {}", export["status"]);
        check(
            export["status"]
                .as_str()
                .is_some_and(|status| status.contains("“Web & sharing”")),
            &format!("{how} reports the profile ({})", export["status"]),
        )?;
        let mut written = Vec::new();
        let mut folders = vec![web.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder)? {
                let path = entry?.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    written.push(path.strip_prefix(&web)?.to_path_buf());
                }
            }
        }
        written.sort();
        Ok(written)
    };
    let check_written = |written: &[PathBuf], how: &str| -> Result<(), Box<dyn Error>> {
        check(
            written.len() == 2,
            &format!("{how} wrote two files ({written:?})"),
        )?;
        for stem in &stems {
            let file = written
                .iter()
                .find(|path| {
                    path.to_str()
                        .is_some_and(|path| dated_path(&path.replace('\\', "/"), stem))
                })
                .ok_or(format!(
                    "{how} wrote no YYYY/MM/YYYYMMDD-{stem}.jpg ({written:?})"
                ))?;
            let path = web.join(file);
            check_jpeg(&path)?;
            let (width, height) = image::image_dimensions(&path)?;
            check(
                width.max(height) == 2000,
                &format!(
                    "{} has a long edge of 2000 ({width}x{height})",
                    file.display()
                ),
            )?;
        }
        Ok(())
    };
    let commands = client.call("commands.list", json!({}))?;
    let with = commands
        .as_array()
        .and_then(|list| {
            list.iter()
                .find(|command| command["id"] == "export.with_profile")
        })
        .cloned()
        .unwrap_or(Value::Null);
    check(
        with["menu"] == "File > Export with" && with["enabled"] == true,
        &format!("File ▸ Export with is enabled ({with})"),
    )?;
    let started = Instant::now();
    client.execute("export.with_profile", json!({ "name": "Web & sharing" }))?;
    let written = exported(client, "Export with")?;
    eprintln!(
        "export profiles: Export with wrote {written:?} in {:.0} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    check_written(&written, "Export with")?;
    check(
        written.iter().any(|path| Path::new(&example) == path),
        &format!("the example names the first photo's file ({example})"),
    )?;

    // The folder gone: Export with opens the dialog instead.
    fs::remove_dir_all(&web)?;
    client.execute("export.with_profile", json!({ "index": 0 }))?;
    let shot = client.screenshot("04-export-with-missing-folder")?;
    let state = &shot["inspect"]["export"];
    eprintln!("export profiles: missing folder: {}", state["folder_note"]);
    check(
        state["dialog_open"] == true
            && state["profile"] == "Web & sharing"
            && state["problem"] == ""
            && state["folder_note"]
                .as_str()
                .is_some_and(|note| note.contains("missing")),
        &format!("Export with opens the dialog with a note for the missing folder ({state})"),
    )?;
    client.execute("export.start", json!({}))?;
    let written = exported(client, "the dialog's Export")?;
    check_written(&written, "the dialog's Export")?;

    // The dialog now remembers "Web & sharing", its template and its
    // sharpening (#300); the later steps' exports name their own
    // (`export_with`).

    if let Some(file) = was_file {
        for index in 0..photos {
            client.execute("library.select", json!({ "index": index }))?;
            if client.call("ui.inspect", json!({}))?["library"]["current"]["file"] == file.as_str()
            {
                break;
            }
        }
    }
    if was_develop {
        client.execute("library.open", json!({}))?;
    }
    Ok(())
}

/// `path` is `YYYY/MM/YYYYMMDD-<stem>.jpg`, [`WEB_TEMPLATE`]'s name for
/// `stem`, with a date that agrees with its folders.
fn dated_path(path: &str, stem: &str) -> bool {
    let digits = |text: &str, count: usize| {
        text.len() == count && text.bytes().all(|byte| byte.is_ascii_digit())
    };
    let parts: Vec<&str> = path.split('/').collect();
    let [year, month, name] = parts.as_slice() else {
        return false;
    };
    let Some(date) = name.strip_suffix(&format!("-{stem}.jpg")) else {
        return false;
    };
    digits(year, 4)
        && digits(month, 2)
        && digits(date, 8)
        && date.starts_with(&format!("{year}{month}"))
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

/// The ProRAW's grid tile (#291): the file has no embedded preview, so its
/// tile shows its developed look, rendered in the background, instead of
/// "No preview" (`03-tiers-proraw-grid.png`).
fn developed_tile(client: &mut Client, file: &str) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    loop {
        let current = client.call("ui.inspect", json!({}))?["library"]["current"].clone();
        if current["file"] == file && current["tile"]["shown"] == true {
            eprintln!(
                "tiers: {file}: thumbnail {}, tile {} after {} ms",
                current["thumbnail"],
                current["tile"],
                started.elapsed().as_millis()
            );
            check(
                current["thumbnail"].is_null() && current["tile"]["look"] == "developed",
                &format!("{file} has no embedded preview and its tile shows its developed look"),
            )?;
            break;
        }
        if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
            return Err(format!("{file}'s tile never showed a picture: {current}").into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    client.screenshot("03-tiers-proraw-grid")?;
    Ok(())
}

/// The fixtures [`support_tiers`] opens (#275): a camera at each tier that
/// develops, by the tier it is at, and an Apple ProRAW LinearRaw DNG (#279).
const TIER_FIXTURES: [(&str, &str); 4] = [
    ("apple-iphone-16-pro-max-proraw.dng", "opens"),
    ("canon-eos-10d.crw", "opens"),
    ("canon-eos-5d-mark-ii-iso800.cr2", "validated"),
    ("pentax-k10d-iso100.pef", "validated"),
];

/// The synthetic film scan [`support_tiers`] adds (#282).
const FILM_SCAN: &str = "nikon-scan-roll1.nef";

/// The synthetic floating-point LinearRaw DNG [`support_tiers`] adds
/// (#285), as an HDR merge saves one: values up to 4× white.
const HDR_MERGE: &str = "synthetic-hdr-merge.dng";

/// The film scan, unsupported, in the grid with its picture and the
/// UNSUPPORTED badge (`03-tiers-unsupported-grid.png`), then read-only in
/// Develop with the reason (`03-tiers-unsupported-develop.png`) and in the
/// Loupe with its chip (`03-tiers-unsupported-loupe.png`) (#282).
fn unsupported_scan(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let grid = client.screenshot("03-tiers-unsupported-grid")?;
    let current = &grid["inspect"]["library"]["current"];
    eprintln!(
        "tiers: {FILM_SCAN}: state {}, thumbnail {}",
        current["index_state"], current["thumbnail"]
    );
    check(
        current["index_state"] == "unsupported" && current["thumbnail"].is_string(),
        &format!("{FILM_SCAN} is unsupported, with its picture as its thumbnail"),
    )?;
    client.execute("library.open", json!({}))?;
    let shot = client.screenshot("03-tiers-unsupported-develop")?;
    let develop = &shot["inspect"];
    let view = &develop["library"]["offline_view"];
    eprintln!(
        "tiers: {FILM_SCAN} in Develop: controls {}, chip {}, notice {}",
        develop["controls_enabled"], view["chip"], view["notice"]
    );
    check(
        develop["mode"] == "develop"
            && develop["controls_enabled"] == false
            && view["active"] == true
            && view["kind"] == "preview"
            && view["notice"]
                .as_str()
                .is_some_and(|notice| notice.contains("film scan")),
        &format!("{FILM_SCAN} opens read-only in Develop, saying why"),
    )?;
    client.execute("view.loupe", json!({}))?;
    let shot = client.screenshot("03-tiers-unsupported-loupe")?;
    let chip = &shot["inspect"]["library"]["offline_view"]["chip"];
    check(
        shot["inspect"]["mode"] == "loupe" && chip == "Not supported · embedded preview",
        &format!("{FILM_SCAN} shows its picture in the Loupe, marked: {chip}"),
    )?;
    client.execute("view.grid", json!({}))?;
    Ok(())
}

/// The support tiers (#275), in a folder of their own (`tiers/photos`,
/// links to [`TIER_FIXTURES`]): the Canon EOS 10D's CRW, a camera rawler
/// decodes that has no pinned fixture, is indexed, and Info's Camera & Lens section says "Camera
/// not validated" (`03-tiers-opens-info.png`), with the capture time read
/// from its CIFF heap (rawler reads no EXIF from a CRW); it opens and renders in
/// Develop like any other photo, with no banner
/// (`03-tiers-opens-develop.png`). The validated bodies have no such line:
/// the Canon EOS 5D Mark II's CR2 (`03-tiers-validated-cr2-info.png`), which
/// develops the same way (`03-tiers-validated-cr2-develop.png`), and the
/// K10D's PEF. An iPhone 16 Pro Max ProRAW DNG, demosaiced (LinearRaw), is
/// at the Opens tier too (`03-tiers-proraw-info.png`) and develops with its
/// own `BaselineExposure` applied, −1.26 EV (`03-tiers-proraw-develop.png`,
/// #279). It has no embedded preview, so its grid tile shows its developed
/// look (`03-tiers-proraw-grid.png`, #291). A synthetic floating-point DNG, an HDR merge, opens there too
/// and develops (`03-tiers-hdr-develop.png`), its highlights past white
/// unclipped at −2 EV (`03-tiers-hdr-develop-minus-2ev.png`, #285).
/// The folder the demo had open is opened again, with the photo and view it
/// found, for the steps after this one.
fn support_tiers(client: &mut Client, dir: &Path, folder: &Path) -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let names: Vec<&str> = TIER_FIXTURES.iter().map(|(name, _)| *name).collect();
    let photos = link_fixtures(&root.join(FIXTURES), &names, &dir.join("photos"))?;
    // An unsupported file with a picture (#282): a synthetic film scan.
    fs::write(
        photos.join(FILM_SCAN),
        raw_loader::samples::film_scan_nef("Nikon", "Nikon SUPER COOLSCAN 5000 ED", 1500, 1000),
    )?;
    fs::write(
        photos.join(HDR_MERGE),
        raw_loader::samples::LinearRawDng::gradient(1200, 800, 3, true).to_bytes(),
    )?;
    // The steps after this one expect the photo and view it found.
    let before = client.call("ui.inspect", json!({}))?;
    let was_develop = before["mode"] == "develop";
    let was_file = before["library"]["current"]["file"]
        .as_str()
        .or_else(|| {
            before["file"]
                .as_str()
                .and_then(|file| Path::new(file).file_name()?.to_str())
        })
        .map(str::to_owned);
    let path_text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };
    let open = |client: &mut Client, path: &Path, count: Option<usize>| {
        if client.call("ui.inspect", json!({}))?["mode"] != "library" {
            client.execute("view.grid", json!({}))?;
        }
        client.execute("library.open_folder", json!({ "path": path_text(path)? }))?;
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            let idle = library["scans"].as_array().is_some_and(Vec::is_empty);
            if idle && count.is_none_or(|count| library["photos"] == count as u64) {
                eprintln!(
                    "tiers: {} open, {} photos, first thumbnail after {} ms",
                    path.display(),
                    library["photos"],
                    library["first_thumbnail_ms"]
                );
                return Ok::<(), Box<dyn Error>>(());
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!("timed out opening {}", path.display()).into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let info_row = |inspect: &Value, section: &str, label: &str| -> Option<String> {
        inspect["info"]["sections"]
            .as_array()?
            .iter()
            .find(|found| found["title"] == section)?["rows"]
            .as_array()?
            .iter()
            .find(|row| row["label"] == label)?["value"]
            .as_str()
            .map(str::to_owned)
    };
    open(client, &photos, Some(TIER_FIXTURES.len() + 2))?;
    client.execute("view.info", json!({ "shown": true }))?;
    for index in 0..TIER_FIXTURES.len() + 2 {
        client.execute("library.select", json!({ "index": index }))?;
        let inspect =
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone();
        let file = inspect["library"]["current"]["file"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if file == FILM_SCAN {
            unsupported_scan(client)?;
            continue;
        }
        if file == HDR_MERGE {
            let note = info_row(&inspect, "Camera & Lens", "Support");
            eprintln!("tiers: {file}: Info says {note:?}");
            check(
                note.as_deref() == Some("Camera not validated"),
                &format!("Info puts the float DNG {file} at the Opens tier: {note:?}"),
            )?;
            client.execute("library.open", json!({}))?;
            let shot = client.screenshot("03-tiers-hdr-develop")?;
            let develop = &shot["inspect"];
            eprintln!(
                "tiers: {file} in Develop: render {}, controls {}",
                develop["render"]["status"], develop["controls_enabled"]
            );
            check(
                develop["mode"] == "develop"
                    && develop["file"]
                        .as_str()
                        .is_some_and(|open| open.ends_with(&file))
                    && develop["controls_enabled"] == true
                    && develop["render"]["error"].is_null()
                    && develop["render"]["reason"].is_null(),
                &format!("the floating-point DNG {file} develops fully"),
            )?;
            // Its samples run to 4× white, unclipped: −2 EV brings them
            // back.
            client.execute("develop.set", json!({ "light.exposure": -2.0 }))?;
            let shot = client.screenshot("03-tiers-hdr-develop-minus-2ev")?;
            let develop = &shot["inspect"];
            check(
                develop["controls"]["light.exposure"].as_f64() == Some(-2.0)
                    && develop["render"]["error"].is_null(),
                &format!("{file} renders at −2 EV"),
            )?;
            client.execute("develop.set", json!({ "light.exposure": 0.0 }))?;
            client.execute("view.grid", json!({}))?;
            continue;
        }
        let tier = TIER_FIXTURES
            .iter()
            .find(|(name, _)| *name == file)
            .map(|(_, tier)| *tier)
            .ok_or_else(|| format!("tiers: {file} is not a tier fixture"))?;
        let note = info_row(&inspect, "Camera & Lens", "Support");
        let captured = info_row(&inspect, "Capture", "Captured");
        eprintln!("tiers: {file}: {tier}, Info says {note:?}, captured {captured:?}");
        let expected = (tier == "opens").then(|| "Camera not validated".to_owned());
        check(
            note == expected,
            &format!("Info says {expected:?} of {file}, at the {tier} tier: {note:?}"),
        )?;
        // rawler reads no EXIF from a CRW; the capture time is the CIFF
        // TimeStamp's.
        check(
            captured.is_some()
                // The tier fixtures' own checks (format-list: ok).
                && (!file.ends_with(".crw") || captured.as_deref() == Some("2008-12-06 14:33:42")),
            &format!("Info gives {file}'s capture time: {captured:?}"),
        )?;
        let shots = if file.ends_with(".dng") {
            "03-tiers-proraw"
        } else if tier == "opens" {
            "03-tiers-opens"
        } else if file.ends_with(".cr2") {
            "03-tiers-validated-cr2"
        } else {
            continue;
        };
        if file.ends_with(".dng") {
            developed_tile(client, &file)?;
        }
        client.screenshot(&format!("{shots}-info"))?;
        client.check_labelled(&format!("the Info panel of a camera at the {tier} tier"))?;
        client.execute("library.open", json!({}))?;
        let shot = client.screenshot(&format!("{shots}-develop"))?;
        let develop = &shot["inspect"];
        eprintln!(
            "tiers: {file} in Develop: render {}, controls {}",
            develop["render"]["status"], develop["controls_enabled"]
        );
        check(
            develop["mode"] == "develop"
                && develop["file"]
                    .as_str()
                    .is_some_and(|open| open.ends_with(&file))
                && develop["controls_enabled"] == true
                && develop["render"]["error"].is_null()
                && develop["render"]["reason"].is_null(),
            &format!("{file} develops fully, with no banner"),
        )?;
        if file.ends_with(".dng") {
            let applied = develop["dynamic_range"]["applied_ev"].as_f64();
            eprintln!("tiers: {file}: DNG baseline exposure {applied:?} EV");
            check(
                applied.is_some_and(|ev| (ev + 1.258).abs() < 0.001),
                &format!("{file} develops with its BaselineExposure: {applied:?}"),
            )?;
            // Process 14 (#284): Apple's local tone map and the profile the
            // DNG embeds, with its tone curve, while none is chosen.
            let rendering = &develop["dng_rendering"];
            eprintln!(
                "tiers: {file}: process {}, DNG rendering {rendering}",
                develop["process_version"]
            );
            check(
                develop["process_version"] == develop["latest_process"]
                    && develop["profile"].is_null()
                    && rendering["gain_map"] == true
                    && rendering["embedded_profile"] == "Apple Embedded Color Profile"
                    && rendering["profile_summary"] == "Embedded (Apple Embedded Color Profile)",
                &format!("{file} renders with its gain map and embedded profile: {rendering}"),
            )?;
            profile_choice(client, &file, develop)?;
        }
        client.execute("view.grid", json!({}))?;
    }
    client.execute("view.info", json!({ "shown": false }))?;
    open(client, folder, None)?;
    let photos = client.call("ui.inspect", json!({}))?["library"]["photos"]
        .as_u64()
        .unwrap_or(0);
    let mut found = false;
    for index in 0..photos {
        client.execute("library.select", json!({ "index": index }))?;
        let inspect = client.call("ui.inspect", json!({}))?;
        if was_file
            .as_deref()
            .is_none_or(|file| inspect["library"]["current"]["file"] == file)
        {
            found = true;
            break;
        }
    }
    check(
        found,
        &format!("the Library lists {was_file:?} again after the tiers"),
    )?;
    if was_develop {
        client.execute("library.open", json!({}))?;
    }
    Ok(())
}

/// On a process 14 LinearRaw DNG (#293) *None* and *Embedded* are
/// explicit choices: *None* stores `embedded: false`, reads "None" and
/// re-runs the final pass without the embedded profile; *Embedded* stores
/// `embedded: true` and reads "Embedded (<name>)" again. Undo returns the
/// photo to no choice.
fn profile_choice(client: &mut Client, file: &str, before: &Value) -> Result<(), Box<dyn Error>> {
    let finals = |inspect: &Value| inspect["render"]["stage_runs"]["final"].as_u64();
    let settle = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone(),
        )
    };
    let entries = client.call("ui.inspect", json!({}))?;
    eprintln!("tiers: {file}: profiles {}", entries["camera_profiles"]);
    client.execute("develop.profile.set", json!({ "name": "none" }))?;
    let none = settle(client)?;
    eprintln!(
        "tiers: {file}: None: profile {}, DNG rendering {}, final runs {:?} -> {:?}",
        none["profile"],
        none["dng_rendering"],
        finals(before),
        finals(&none)
    );
    check(
        none["profile"]["embedded"] == false
            && none["profile"]["name"].is_null()
            && none["dng_rendering"]["profile_summary"] == "None"
            && none["dng_rendering"]["gain_map"] == true
            && none["render"]["error"].is_null()
            && finals(&none) > finals(before),
        &format!("{file}: None is an explicit choice that drops the embedded profile"),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": true }),
    )?;
    show_panel_row(client, "develop.profile.choice")?;
    client.screenshot("03-tiers-proraw-profile-none")?;
    client.execute("develop.profile.set", json!({ "name": "embedded" }))?;
    let embedded = settle(client)?;
    check(
        embedded["profile"]["embedded"] == true
            && embedded["dng_rendering"]["profile_summary"]
                == "Embedded (Apple Embedded Color Profile)"
            && embedded["history"]["undo"] == "Undo Profile: Embedded",
        &format!(
            "{file}: Embedded is an explicit choice: {} {}",
            embedded["profile"], embedded["dng_rendering"]
        ),
    )?;
    client.execute("edit.undo", json!({}))?;
    client.execute("edit.undo", json!({}))?;
    let undone = settle(client)?;
    check(
        undone["profile"].is_null()
            && undone["dng_rendering"]["profile_summary"]
                == "Embedded (Apple Embedded Color Profile)",
        &format!("{file}: undo returns to no choice: {}", undone["profile"]),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": false }),
    )?;
    Ok(())
}

/// In the crop tool (#170), Vertical (by `develop.set`) and the Lens
/// heading's checkbox apply live: the tool stays open, the crop stays
/// inside the corrected frame, Cancel takes them back and Done commits them
/// as one Crop step. Reset Geometry (#169), in the tool (where Cancel takes
/// it back) and by `develop.reset_geometry`, returns the framing to as shot
/// as one step and keeps the exposure; undo restores it.
fn crop_lens_and_reset_geometry(client: &mut Client) -> Result<(), Box<dyn Error>> {
    const CHECKBOX: &str = "develop.lens.profile";
    const VERTICAL: &str = "geometry.perspective_vertical";
    let settle = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone(),
        )
    };
    let start = settle(client)?;
    let has_profile = start["lens"]["applied"] == true;
    let exposure = start["controls"]["light.exposure"].clone();
    let corrected = |client: &mut Client| -> Result<(), Box<dyn Error>> {
        client.execute("crop.toggle", json!({}))?;
        client.execute("develop.set", json!({ VERTICAL: -40 }))?;
        if has_profile {
            show_panel_row(client, "slider.geometry.distortion")?;
            client.call("ui.click", json!({ "id": CHECKBOX }))?;
        }
        Ok(())
    };
    let in_tool = |inspect: &Value, how: &str| -> Result<(), Box<dyn Error>> {
        check(
            inspect["crop"].is_object() && inspect["crop"]["changed"] == true,
            &format!("{how}: the crop tool stays open"),
        )?;
        check(
            inspect["framing"]["outline_outside"] == 0,
            &format!("{how}: the crop stays inside: {}", inspect["framing"]),
        )?;
        check(
            inspect["history"]["undo"] == start["history"]["undo"],
            &format!("{how}: nothing is recorded while cropping"),
        )
    };

    corrected(client)?;
    let shot = client.screenshot("03-crop-lens")?;
    let inspect = &shot["inspect"];
    eprintln!("crop lens: {}", inspect["framing"]);
    in_tool(inspect, "Vertical and the profile")?;
    check(
        inspect["framing"]["warp"][0] == -40.0
            && inspect["framing"]["warped"] == true
            && inspect["framing"]["lens_profile"] == false,
        &format!(
            "the crop tool shows Vertical −40 without the profile: {}",
            inspect["framing"]
        ),
    )?;
    if has_profile {
        check(
            inspect["lens"]["enabled"] == false,
            "the checkbox follows the tool",
        )?;
    }
    client.execute("crop.cancel", json!({}))?;
    let cancelled = settle(client)?;
    check(
        cancelled["crop"].is_null()
            && cancelled["framing"] == start["framing"]
            && cancelled["lens"] == start["lens"]
            && cancelled["history"] == start["history"],
        "Cancel takes Vertical and the profile back",
    )?;

    corrected(client)?;
    client.execute("crop.done", json!({}))?;
    let done = settle(client)?;
    check(
        done["history"]["undo"] == "Undo Crop"
            && done["framing"]["warp"][0] == -40.0
            && done["framing"]["lens_profile"] == false
            && done["framing"]["outline_outside"] == 0,
        &format!("Done commits them as one step: {}", done["framing"]),
    )?;

    client.execute("crop.toggle", json!({}))?;
    client.call("ui.click", json!({ "id": "crop.reset_geometry" }))?;
    let shot = client.screenshot("03-reset-geometry")?;
    let inspect = &shot["inspect"];
    check(
        inspect["crop"]["changed"] == true
            && inspect["crop"]["preset"] == "Original"
            && inspect["framing"]["warp"] == json!([0.0, 0.0, 0.0])
            && inspect["framing"]["lens_profile"] == has_profile
            && inspect["history"] == done["history"],
        &format!(
            "the crop tool's Reset Geometry previews as shot: {}",
            inspect["framing"]
        ),
    )?;
    client.execute("crop.cancel", json!({}))?;
    check(
        settle(client)?["framing"] == done["framing"],
        "Cancel takes Reset Geometry back",
    )?;

    client.execute("develop.reset_geometry", json!({}))?;
    let reset = settle(client)?;
    check(
        reset["history"]["undo"] == "Undo Reset Geometry"
            && reset["framing"] == start["framing"]
            && reset["controls"]["light.exposure"] == exposure,
        &format!(
            "Reset Geometry is one step back to as shot, keeping the exposure: {}",
            reset["framing"]
        ),
    )?;
    client.execute("edit.undo", json!({}))?;
    check(
        settle(client)?["framing"] == done["framing"],
        "undo restores the framing",
    )?;
    client.execute("edit.undo", json!({}))?;
    check(
        settle(client)?["framing"] == start["framing"],
        "and undo takes the crop step back",
    )
}

/// The sharpening controls (#127) at 100 %: Amount and Masking re-run only
/// the spatial stage, the mask preview is a view mode (not an edit, not in
/// the export), and back at the defaults the export is byte-identical.
fn sharpening(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const AMOUNT: f64 = 150.0;
    const MASKING: f64 = 80.0;
    const PREVIEW_EDGE: &str = "1024";
    let amount = "detail.sharpen_amount";
    let masking = "detail.sharpen_masking";
    show_panel_row(client, &format!("slider.{masking}"))?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.screenshot("03-sharpen-before")?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let controls = |shot: &Value| shot["inspect"]["controls"].clone();
    check(
        controls(&before)[amount].as_f64() == Some(40.0)
            && controls(&before)[masking].as_f64() == Some(0.0),
        "sharpening starts at process 6's defaults",
    )?;
    check(
        before["inspect"]["detail_preview"] == "off",
        "the photo shows, not a preview",
    )?;
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;

    client.execute("develop.set", json!({ amount: AMOUNT }))?;
    let sharpened = client.screenshot("03-sharpen-amount")?;
    let [source, linear, spatial] = runs(&before);
    let [source_after, linear_after, spatial_after] = runs(&sharpened);
    eprintln!(
        "sharpen: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&sharpened)
    );
    check(
        controls(&sharpened)[amount].as_f64() == Some(AMOUNT),
        "develop.set reaches Amount",
    )?;
    check(
        (source_after, linear_after) == (source, linear) && spatial_after > spatial,
        "Amount re-runs the spatial stage and nothing before it",
    )?;
    let strong = export_once(client, &dir.join("amount"), PREVIEW_EDGE)?;
    check(strong != plain, "the export shows the sharpening")?;

    client.execute("develop.set", json!({ masking: MASKING }))?;
    let masked = client.screenshot("03-sharpen-masking")?;
    // Masking's effect is checked at full size by the tests: a small
    // export samples a level so coarse that its mask is all edges.
    check(
        runs(&masked)[..2] == runs(&before)[..2] && runs(&masked)[2] > runs(&sharpened)[2],
        "Masking re-runs the spatial stage and nothing before it",
    )?;
    let history = masked["inspect"]["history"]["undo"].clone();
    client.execute("view.detail_preview", json!({ "mode": "mask" }))?;
    let mask = client.screenshot("03-sharpen-mask")?;
    check(
        mask["inspect"]["detail_preview"] == "mask",
        "the viewport shows the edge mask",
    )?;
    check(
        mask["inspect"]["history"]["undo"] == history && controls(&mask) == controls(&masked),
        "the mask preview is not an edit",
    )?;
    check(
        mask["inspect"]["render"]["status"] == "settled",
        "the mask preview renders",
    )?;
    let previewed = export_once(client, &dir.join("mask"), PREVIEW_EDGE)?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;
    let exported = export_once(client, &dir.join("masking"), PREVIEW_EDGE)?;
    check(
        previewed == exported,
        "the export is the photo, never the mask preview",
    )?;
    check(
        shown["inspect"]["detail_preview"] == "mask",
        "exporting leaves the preview on",
    )?;

    client.execute("develop.set", json!({ amount: 40.0, masking: 0.0 }))?;
    let again = export_once(client, &dir.join("restored"), PREVIEW_EDGE)?;
    check(
        again == plain,
        "back at the defaults the export is byte-identical to the one before",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("sharpening: Amount {AMOUNT}, Masking {MASKING}, mask preview, restored");
    Ok(())
}

/// Texture and Clarity (#128) under Detail ▸ Presence: each re-runs only
/// the spatial stage and reaches the export, the detail preview shows
/// what they add, and back at 0 the export is byte-identical.
fn presence(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const TEXTURE: f64 = 80.0;
    const CLARITY: f64 = 70.0;
    const THRESHOLD: f64 = 100.0;
    const SIZE: f64 = 90.0;
    const PREVIEW_EDGE: &str = "1024";
    let texture = "detail.texture";
    let clarity = "detail.clarity";
    let threshold = "detail.texture_threshold";
    let size = "detail.clarity_size";
    show_panel_row(client, &format!("slider.{clarity}"))?;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let controls = |shot: &Value| shot["inspect"]["controls"].clone();
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.screenshot("03-presence-before")?;
    check(
        controls(&before)[texture].as_f64() == Some(0.0)
            && controls(&before)[clarity].as_f64() == Some(0.0),
        "Texture and Clarity start at 0",
    )?;
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;

    client.execute("develop.set", json!({ texture: TEXTURE }))?;
    let textured = client.screenshot("03-presence-texture")?;
    eprintln!(
        "texture: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&textured)
    );
    check(
        controls(&textured)[texture].as_f64() == Some(TEXTURE),
        "develop.set reaches Texture",
    )?;
    check(
        runs(&textured)[..2] == runs(&before)[..2] && runs(&textured)[2] > runs(&before)[2],
        "Texture re-runs the spatial stage and nothing before it",
    )?;
    let with_texture = export_once(client, &dir.join("texture"), PREVIEW_EDGE)?;
    check(with_texture != plain, "the export shows Texture")?;

    // Presence's Detail (#172, process 9): Texture ▸ Threshold under
    // Texture, Clarity ▸ Size under Clarity.
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": true }),
    )?;
    show_panel_row(client, &format!("slider.{size}"))?;
    let opened = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("develop.set", json!({ threshold: THRESHOLD }))?;
    let gated = client.screenshot("03-presence-threshold")?;
    eprintln!(
        "threshold: stage runs {:?} -> {:?}",
        runs(&opened),
        runs(&gated)
    );
    check(
        controls(&gated)[threshold].as_f64() == Some(THRESHOLD),
        "develop.set reaches Texture Threshold",
    )?;
    check(
        runs(&gated)[..2] == runs(&opened)[..2] && runs(&gated)[2] > runs(&opened)[2],
        "Threshold re-runs the spatial stage and nothing before it",
    )?;
    let thresholded = export_once(client, &dir.join("threshold"), PREVIEW_EDGE)?;
    check(
        thresholded != with_texture,
        "the export shows Texture's Threshold",
    )?;
    client.execute("develop.set", json!({ threshold: 50.0 }))?;

    client.execute("develop.set", json!({ texture: 0.0 }))?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    let fit = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("develop.set", json!({ clarity: CLARITY }))?;
    let clear = client.screenshot("03-presence-clarity")?;
    eprintln!("clarity: stage runs {:?} -> {:?}", runs(&fit), runs(&clear));
    check(
        controls(&clear)[clarity].as_f64() == Some(CLARITY),
        "develop.set reaches Clarity",
    )?;
    check(
        runs(&clear)[..2] == runs(&fit)[..2] && runs(&clear)[2] > runs(&fit)[2],
        "Clarity re-runs the spatial stage and nothing before it",
    )?;
    let with_clarity = export_once(client, &dir.join("clarity"), PREVIEW_EDGE)?;
    check(with_clarity != plain, "the export shows Clarity")?;
    client.execute("develop.set", json!({ size: SIZE }))?;
    let sized = client.screenshot("03-presence-size")?;
    eprintln!("size: stage runs {:?} -> {:?}", runs(&clear), runs(&sized));
    check(
        controls(&sized)[size].as_f64() == Some(SIZE),
        "develop.set reaches Clarity Size",
    )?;
    check(
        runs(&sized)[..2] == runs(&clear)[..2] && runs(&sized)[2] > runs(&clear)[2],
        "Size re-runs the spatial stage and nothing before it",
    )?;
    let resized = export_once(client, &dir.join("size"), PREVIEW_EDGE)?;
    check(resized != with_clarity, "the export shows Clarity's Size")?;
    client.execute("develop.set", json!({ size: 50.0 }))?;
    let clear = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;

    let history = clear["inspect"]["history"]["undo"].clone();
    client.execute("view.detail_preview", json!({ "mode": "detail" }))?;
    let detail = client.screenshot("03-presence-detail")?;
    check(
        detail["inspect"]["detail_preview"] == "detail",
        "the viewport shows the detail Clarity adds",
    )?;
    check(
        detail["inspect"]["history"]["undo"] == history && controls(&detail) == controls(&clear),
        "the detail preview is not an edit",
    )?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;

    client.execute("develop.set", json!({ clarity: 0.0 }))?;
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": false }),
    )?;
    let again = export_once(client, &dir.join("restored"), PREVIEW_EDGE)?;
    check(
        again == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("presence: Texture {TEXTURE}, Clarity {CLARITY}, detail preview, restored");
    Ok(())
}

/// Vignetting (#189): Lens ▸ Vignetting Correction (process 10) brightens
/// the corners of the open photo, further beyond 100 (#204), and Effects'
/// Post-Crop Vignette darkens them; each re-runs only the final pass, the
/// falloff and vignette previews show their shapes in greys without being
/// an edit, Warm shows both, and back at 0 the export is byte-identical to
/// the one before.
fn vignetting(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const LENS: &str = "lens.vignetting";
    const VIGNETTE: &str = "effects.vignette";
    const AMOUNT: f64 = 60.0;
    const BEYOND: f64 = 150.0;
    const EFFECT: f64 = -60.0;
    const EDGE: &str = "512";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let only_final = |before: &Value, after: &Value| {
        let (before, after) = (runs(before), runs(after));
        before[..3] == after[..3] && after[3] > before[3]
    };
    let controls = |shot: &Value| shot["inspect"]["controls"].clone();
    // The corners' mean luma over the centre's, from the JPEG.
    let corners = |jpeg: &[u8]| -> Result<f64, Box<dyn Error>> {
        let image = image::load_from_memory(jpeg)?.to_luma8();
        let (width, height) = image.dimensions();
        let patch = (width.min(height) / 16).max(1);
        let mean = |x0: u32, y0: u32| {
            let mut sum = 0.0;
            for y in y0..y0 + patch {
                for x in x0..x0 + patch {
                    sum += f64::from(image.get_pixel(x, y).0[0]);
                }
            }
            sum / f64::from(patch * patch)
        };
        let (right, bottom) = (width - patch, height - patch);
        let corner = (mean(0, 0) + mean(right, 0) + mean(0, bottom) + mean(right, bottom)) / 4.0;
        let centre = mean((width - patch) / 2, (height - patch) / 2);
        Ok(corner / centre.max(1.0))
    };
    let inspect = client.call("ui.inspect", json!({}))?;
    check(
        inspect["lens"]["vignetting"]["available"] == true,
        "a new import's process offers Lens ▸ Vignetting Correction",
    )?;
    for section in ["lens", "lens_vignetting"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.lens.vignetting_y")?;
    let before = client.screenshot("03-vignetting-before")?;
    check(
        controls(&before)[LENS].as_f64() == Some(0.0)
            && controls(&before)[VIGNETTE].as_f64() == Some(0.0),
        "Vignetting and the vignette start at 0",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;
    let plain_corners = corners(&plain)?;

    client.execute("develop.set", json!({ LENS: AMOUNT }))?;
    let lens = client.screenshot("03-vignetting-lens")?;
    eprintln!(
        "vignetting: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&lens)
    );
    check(
        controls(&lens)[LENS].as_f64() == Some(AMOUNT),
        "develop.set reaches Vignetting Correction",
    )?;
    check(
        only_final(&before, &lens),
        "Vignetting re-runs the final pass and nothing before it",
    )?;
    let corner_ev = number(&lens["inspect"]["lens"]["vignetting"]["corner_ev"]).unwrap_or(0.0);
    check(
        (corner_ev - AMOUNT / 50.0).abs() < 1e-6,
        &format!("ui.inspect reports the corners' gain ({corner_ev} EV)"),
    )?;
    let lifted = export_once(client, &dir.join("lens"), EDGE)?;
    let lifted_corners = corners(&lifted)?;
    check(
        lifted_corners > plain_corners,
        &format!("the export's corners brighten ({plain_corners:.3} -> {lifted_corners:.3})"),
    )?;
    // Beyond 100 (#204) it goes on at 2 EV per 100: 3 EV at 150.
    client.execute("develop.set", json!({ LENS: BEYOND }))?;
    let beyond = client.screenshot("03-vignetting-lens-150")?;
    let corner_ev = number(&beyond["inspect"]["lens"]["vignetting"]["corner_ev"]).unwrap_or(0.0);
    check(
        controls(&beyond)[LENS].as_f64() == Some(BEYOND) && (corner_ev - 3.0).abs() < 1e-6,
        &format!("Vignetting Correction reaches {BEYOND} ({corner_ev} EV)"),
    )?;
    let further = corners(&export_once(client, &dir.join("lens-150"), EDGE)?)?;
    check(
        further > lifted_corners,
        &format!("beyond 100 the corners brighten further ({lifted_corners:.3} -> {further:.3})"),
    )?;
    client.execute("develop.set", json!({ LENS: AMOUNT }))?;

    let history = lens["inspect"]["history"]["undo"].clone();
    client.execute("view.detail_preview", json!({ "mode": "falloff" }))?;
    let falloff = client.screenshot("03-vignetting-falloff")?;
    check(
        falloff["inspect"]["detail_preview"] == "falloff"
            && falloff["inspect"]["history"]["undo"] == history
            && controls(&falloff) == controls(&lens),
        "the falloff preview shows the lens gain and is not an edit",
    )?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;

    client.execute(
        "develop.section",
        json!({ "section": "lens_vignetting", "expanded": false }),
    )?;
    for section in ["effects", "effects_detail"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.effects.vignette_highlights")?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("develop.set", json!({ VIGNETTE: EFFECT }))?;
    let effect = client.screenshot("03-vignette-effect")?;
    check(
        only_final(&shown, &effect),
        "the vignette re-runs the final pass and nothing before it",
    )?;
    let darkened = export_once(client, &dir.join("effect"), EDGE)?;
    let darkened_corners = corners(&darkened)?;
    check(
        darkened_corners < lifted_corners,
        &format!("the vignette darkens the corners ({lifted_corners:.3} -> {darkened_corners:.3})"),
    )?;
    // Paint (#197), #189's display-referred vignette, is a style of it: one
    // step that re-runs only the final pass and changes the export.
    client.execute("develop.vignette_style", json!({ "style": "paint" }))?;
    let paint = client.screenshot("03-vignette-paint")?;
    check(
        only_final(&effect, &paint),
        "the vignette's style re-runs the final pass and nothing before it",
    )?;
    let painted = export_once(client, &dir.join("paint"), EDGE)?;
    check(
        painted != darkened && corners(&painted)? < lifted_corners,
        "the painted vignette darkens the corners its own way",
    )?;
    client.execute("develop.vignette_style", json!({ "style": "exposure" }))?;
    client.execute("view.detail_preview", json!({ "mode": "vignette" }))?;
    let mask = client.screenshot("03-vignette-preview")?;
    check(
        mask["inspect"]["detail_preview"] == "vignette" && controls(&mask) == controls(&effect),
        "the vignette preview shows its shape and is not an edit",
    )?;
    client.execute("view.detail_preview", json!({ "mode": "off" }))?;

    // Both in Warm, collapsed: the Effects heading names the vignette.
    client.execute(
        "develop.section",
        json!({ "section": "effects_detail", "expanded": false }),
    )?;
    client.call("ui.theme", json!({ "name": "warm" }))?;
    client.execute(
        "develop.section",
        json!({ "section": "lens_vignetting", "expanded": true }),
    )?;
    show_panel_row(client, "slider.effects.vignette")?;
    client.screenshot("08-warm-vignetting")?;
    client.execute(
        "develop.section",
        json!({ "section": "effects", "expanded": false }),
    )?;
    let summary = client.call(
        "ui.widgets",
        json!({ "contains": "develop.effects.summary" }),
    )?;
    check(
        summary["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.len() == 1),
        "a collapsed Effects heading names the changed vignette",
    )?;
    client.screenshot("08-warm-vignetting-collapsed")?;
    client.call("ui.theme", json!({ "name": "graphite" }))?;

    client.execute("develop.set", json!({ LENS: 0.0, VIGNETTE: 0.0 }))?;
    for section in ["lens_vignetting", "lens"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    let again = export_once(client, &dir.join("restored"), EDGE)?;
    check(
        again == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!(
        "vignetting: corners/centre {plain_corners:.3} -> lens {AMOUNT} {lifted_corners:.3} -> vignette {EFFECT} {darkened_corners:.3}, restored"
    );
    Ok(())
}

/// Lens ▸ Defringe (#173) at 100 %: `develop.defringe` is one step that
/// re-runs only the spatial stage, `ui.inspect` reports it, the export
/// changes, the closed group and the collapsed Lens heading name the
/// amounts, and reset the export is byte-identical to the one before.
/// The screenshots pan to the GFX fixture's lamp post, whose white globes
/// and the grilles behind carry the colour edges Defringe visibly cleans
/// (the fixture has no wide-open axial fringe; the clock in the middle
/// barely changes).
fn defringe(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const AMOUNT: f64 = 20.0;
    const EDGE: &str = "1024";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let report = |shot: &Value| shot["inspect"]["lens"]["defringe"].clone();
    for section in ["lens", "lens_defringe"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.lens.defringe_green_hue_max")?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    pan_to(client, "develop.viewport", LAMP_POST)?;
    let before = client.screenshot("03-defringe-before")?;
    check(
        report(&before)["available"] == true && report(&before)["applied"] == false,
        "Defringe is available and starts off",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;
    let undo = before["inspect"]["history"]["undo"].clone();

    client.execute(
        "develop.defringe",
        json!({ "purple": AMOUNT, "green": AMOUNT }),
    )?;
    let on = client.screenshot("03-defringe-on")?;
    eprintln!(
        "defringe: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&on)
    );
    check(
        on["inspect"]["history"]["undo"] != undo,
        "develop.defringe is an undo step",
    )?;
    check(
        report(&on)["applied"] == true
            && number(&report(&on)["purple"]["amount"]) == Some(AMOUNT)
            && number(&report(&on)["green"]["amount"]) == Some(AMOUNT),
        &format!("ui.inspect reports Defringe: {}", report(&on)),
    )?;
    let [source, linear, spatial] = runs(&before);
    let [source_after, linear_after, spatial_after] = runs(&on);
    check(
        (source_after, linear_after) == (source, linear) && spatial_after > spatial,
        "Defringe re-runs the spatial stage and nothing before it",
    )?;
    let defringed = export_once(client, &dir.join("on"), EDGE)?;
    check(defringed != plain, "the export shows Defringe")?;

    client.execute(
        "develop.section",
        json!({ "section": "lens_defringe", "expanded": false }),
    )?;
    show_panel_row(client, "develop.section.lens_defringe")?;
    client.screenshot("03-defringe-collapsed")?;
    client.execute(
        "develop.section",
        json!({ "section": "lens", "expanded": false }),
    )?;
    let summary = client.call("ui.widgets", json!({ "contains": "develop.lens.summary" }))?;
    check(
        summary["widgets"].as_array().is_some_and(|widgets| {
            widgets.len() == 1
                && widgets[0]["label"]
                    .as_str()
                    .is_some_and(|label| label.contains("Defringe Purple 20, Green 20"))
        }),
        &format!("a collapsed Lens heading names Defringe: {summary}"),
    )?;

    client.execute("develop.defringe", json!({ "reset": true }))?;
    let again = export_once(client, &dir.join("restored"), EDGE)?;
    check(
        again == plain,
        "reset, the export is byte-identical to the one before",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("defringe: Purple {AMOUNT}, Green {AMOUNT}, restored");
    Ok(())
}

/// Film grain (#265): Effects ▸ Grain's Amount, Size and Roughness re-run
/// only the final pass, roughen the export the same way every time, show
/// in the collapsed Effects heading, and back at 0 the export is
/// byte-identical to the one before.
fn grain(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const AMOUNT: &str = "effects.grain_amount";
    const SIZE: &str = "effects.grain_size";
    const ROUGHNESS: &str = "effects.grain_roughness";
    const EDGE: &str = "1024";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    // The mean absolute difference between horizontal neighbours' luma:
    // grain raises it.
    let roughness = |jpeg: &[u8]| -> Result<f64, Box<dyn Error>> {
        let image = image::load_from_memory(jpeg)?.to_luma8();
        let (width, height) = image.dimensions();
        let mut sum = 0.0;
        for y in 0..height {
            for x in 1..width {
                let pair = (image.get_pixel(x - 1, y).0[0], image.get_pixel(x, y).0[0]);
                sum += f64::from(pair.0.abs_diff(pair.1));
            }
        }
        Ok(sum / f64::from((width - 1) * height))
    };
    for section in ["effects", "effects_grain"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    show_panel_row(client, "slider.effects.grain_roughness")?;
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let controls = &before["inspect"]["controls"];
    check(
        controls[AMOUNT].as_f64() == Some(0.0)
            && controls[SIZE].as_f64() == Some(25.0)
            && controls[ROUGHNESS].as_f64() == Some(50.0),
        "Grain starts off, Size 25 and Roughness 50",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.execute(
        "develop.set",
        json!({ AMOUNT: 50.0, SIZE: 40.0, ROUGHNESS: 70.0 }),
    )?;
    let on = client.screenshot("03-grain-on")?;
    eprintln!("grain: stage runs {:?} -> {:?}", runs(&before), runs(&on));
    let (plain_runs, on_runs) = (runs(&before), runs(&on));
    check(
        plain_runs[..3] == on_runs[..3] && on_runs[3] > plain_runs[3],
        "Grain re-runs the final pass and nothing before it",
    )?;
    let grained = export_once(client, &dir.join("on"), EDGE)?;
    let again = export_once(client, &dir.join("again"), EDGE)?;
    let (smooth, rough) = (roughness(&plain)?, roughness(&grained)?);
    check(
        rough > smooth + 0.5,
        &format!("the export shows the grain (neighbour difference {smooth:.2} -> {rough:.2})"),
    )?;
    check(
        again == grained,
        "a second export has the same grain, byte for byte",
    )?;

    client.execute(
        "develop.section",
        json!({ "section": "effects", "expanded": false }),
    )?;
    show_panel_row(client, "develop.section.effects")?;
    client.screenshot("03-grain-collapsed")?;
    let summary = client.call(
        "ui.widgets",
        json!({ "contains": "develop.effects.summary" }),
    )?;
    check(
        summary["widgets"].as_array().is_some_and(|widgets| {
            widgets.len() == 1
                && widgets[0]["label"]
                    .as_str()
                    .is_some_and(|label| label.contains("Grain 50"))
        }),
        &format!("a collapsed Effects heading names the grain: {summary}"),
    )?;

    client.execute(
        "develop.set",
        json!({ AMOUNT: 0.0, SIZE: 25.0, ROUGHNESS: 50.0 }),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "effects_grain", "expanded": false }),
    )?;
    let restored = export_once(client, &dir.join("restored"), EDGE)?;
    check(
        restored == plain,
        "back at 0 the export is byte-identical to the one before",
    )?;
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("grain: neighbour difference {smooth:.2} -> {rough:.2}, deterministic, restored");
    Ok(())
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

/// Black & White (#130): the button converts the photo, a filter and a mix
/// change re-run only the final pass, the export is grey, and off again the
/// export is byte-identical to the colour one.
fn black_white(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const TOGGLE: &str = "develop.black_white.enabled";
    const EDGE: &str = "512";
    const BLUE: f64 = -60.0;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let state = |shot: &Value| shot["inspect"]["black_white"].clone();
    let grey = |jpeg: &[u8]| -> Result<bool, Box<dyn Error>> {
        let image = image::load_from_memory(jpeg)?.to_rgb8();
        Ok(image.pixels().all(|pixel| {
            let [r, g, b] = pixel.0.map(i16::from);
            (r - g).abs() <= 2 && (g - b).abs() <= 2
        }))
    };
    // The heading's row sits just below Colour's last slider.
    show_panel_row(client, "slider.color.saturation")?;
    let colour = client.screenshot("03-bw-before")?;
    check(
        state(&colour) == json!({ "enabled": false, "filter": "neutral" }),
        "the photo starts in colour",
    )?;
    let plain = export_once(client, &dir.join("colour"), EDGE)?;
    check(!grey(&plain)?, "the colour export is not grey")?;

    client.call("ui.click", json!({ "id": TOGGLE }))?;
    show_panel_row(client, "slider.black_white.magenta")?;
    let neutral = client.screenshot("03-bw-neutral")?;
    check(
        state(&neutral) == json!({ "enabled": true, "filter": "neutral" }),
        "the switch turns black & white on",
    )?;
    let toggle = client.call("ui.widgets", json!({ "contains": TOGGLE }))?;
    check(
        toggle["widgets"].as_array().is_some_and(|widgets| {
            widgets.iter().any(|widget| {
                widget["id"] == TOGGLE && widget["role"] == "switch" && widget["checked"] == true
            })
        }),
        &format!("Black & White is a switch, on (#264): {toggle}"),
    )?;
    check(
        neutral["inspect"]["history"]["undo"] == "Undo Black & White",
        "turning it on is one step",
    )?;
    let only_final = |before: &Value, after: &Value| {
        let (before, after) = (runs(before), runs(after));
        before[..3] == after[..3] && after[3] > before[3]
    };
    eprintln!(
        "black & white: stage runs {:?} -> {:?}",
        runs(&colour),
        runs(&neutral)
    );
    check(
        only_final(&colour, &neutral),
        "black & white re-runs the final pass and nothing before it",
    )?;

    client.execute("develop.black_white_filter", json!({ "filter": "red" }))?;
    let red = client.screenshot("03-bw-red")?;
    check(
        state(&red) == json!({ "enabled": true, "filter": "red" }),
        "the Red filter is chosen",
    )?;
    check(
        red["inspect"]["controls"]["black_white.red"].as_f64() > Some(0.0)
            && red["inspect"]["controls"]["black_white.blue"].as_f64() < Some(0.0),
        "the Red filter lightens red and darkens blue",
    )?;
    check(
        only_final(&neutral, &red),
        "a filter re-runs only the final pass",
    )?;
    let filtered = export_once(client, &dir.join("red"), EDGE)?;
    check(grey(&filtered)?, "the export is black and white")?;

    client.execute("develop.set", json!({ "black_white.blue": BLUE }))?;
    let custom = client.screenshot("03-bw-custom")?;
    check(
        state(&custom) == json!({ "enabled": true, "filter": "custom" }),
        "a mix slider makes a custom mix",
    )?;
    check(
        only_final(&red, &custom),
        "a mix change re-runs only the final pass",
    )?;
    let mixed = export_once(client, &dir.join("custom"), EDGE)?;
    check(
        grey(&mixed)? && mixed != filtered,
        "the export follows the mix",
    )?;

    // Off keeps the mix and shows the colour photo again.
    show_panel_row(client, "slider.color.saturation")?;
    client.call("ui.click", json!({ "id": TOGGLE }))?;
    let off = client.screenshot("03-bw-off")?;
    check(
        state(&off) == json!({ "enabled": false, "filter": "custom" })
            && off["inspect"]["controls"]["black_white.blue"].as_f64() == Some(BLUE),
        "off keeps the mix",
    )?;
    let again = export_once(client, &dir.join("off"), EDGE)?;
    check(
        again == plain,
        "off again the export is byte-identical to the colour one",
    )?;
    for _ in 0..4 {
        client.execute("develop.undo", json!({}))?;
    }
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        state(&undone) == json!({ "enabled": false, "filter": "neutral" })
            && undone["inspect"]["controls"] == colour["inspect"]["controls"],
        "undo returns to the colour photo's settings",
    )?;
    eprintln!("black & white: neutral, red, blue {BLUE:+}, off, undone");
    Ok(())
}

/// The Colour Mixer and Calibration (#249): the Mixer disclosure opens
/// under Colour on the Red band; S shows every band's Saturation and the
/// target tool, armed, changes the bands under a drag on the photo as one
/// step (and by command at a point); Calibration's primaries and Shadows
/// Tint change the export; each re-runs only the final pass; undone, the
/// export is byte-identical to the one before.
fn colour_mixer(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    // Points on the photo, near the middle of the view, where a colour
    // is looked for.
    const POINTS: [(f64, f64); 9] = [
        (0.5, 0.5),
        (0.4, 0.4),
        (0.6, 0.4),
        (0.4, 0.6),
        (0.6, 0.6),
        (0.5, 0.35),
        (0.5, 0.65),
        (0.35, 0.5),
        (0.65, 0.5),
    ];
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let only_final = |before: &Value, after: &Value| {
        let (before, after) = (runs(before), runs(after));
        before[..3] == after[..3] && after[3] > before[3]
    };
    let mixer = |shot: &Value| shot["inspect"]["color_mixer"].clone();
    let undo = |shot: &Value| {
        shot["inspect"]["history"]["undo"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let settle =
        |client: &mut Client| client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }));

    show_panel_row(client, "slider.color.saturation")?;
    let before = settle(client)?;
    check(
        mixer(&before)["available"] == true && mixer(&before)["changed"] == "",
        "the photo starts with a neutral mixer",
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    // On the Colour heading, above the fold once Saturation is shown on
    // 13" (sections B, #264).
    show_panel_row(client, "develop.section.color_mixer")?;
    client.call("ui.click", json!({ "id": "develop.section.color_mixer" }))?;
    show_panel_row(client, "slider.color_mixer.red_luminance")?;
    let opened = client.screenshot("03-mixer-red")?;
    check(
        mixer(&opened)["view"] == "red",
        "the Mixer opens on the Red band",
    )?;
    client.call(
        "ui.click",
        json!({ "id": "develop.color_mixer.channel.saturation" }),
    )?;
    client.call("ui.click", json!({ "id": "develop.color_mixer.target" }))?;
    show_panel_row(client, "slider.color_mixer.magenta_saturation")?;
    let armed = client.screenshot("03-mixer-target")?;
    check(
        mixer(&armed)["view"] == "saturation"
            && mixer(&armed)["target"]
                == json!({ "armed": true, "channel": "saturation", "dragging": false }),
        "S shows every band's Saturation and the target tool arms on it",
    )?;
    client.check_labelled("the Colour Mixer")?;

    // A drag up on a colour saturates its bands; a neutral spot is no step.
    let mut dragged = None;
    for (x, y) in POINTS {
        client.call(
            "ui.drag",
            json!({ "id": "develop.viewport", "x": x, "y": y, "dx": 0, "dy": -60 }),
        )?;
        let shot = settle(client)?;
        if undo(&shot) == "Undo Saturation (Target)" {
            dragged = Some(shot);
            break;
        }
    }
    let dragged = dragged.ok_or("no colour under the target tool near the middle")?;
    let target = client.screenshot("03-mixer-dragged")?;
    eprintln!(
        "colour mixer: target drag changed {}",
        mixer(&target)["changed"]
    );
    check(
        mixer(&target)["changed"] != "",
        "the drag changes the bands under the pointer",
    )?;
    check(
        only_final(&before, &dragged),
        "the Colour Mixer re-runs the final pass and nothing before it",
    )?;
    let saturated = export_once(client, &dir.join("target"), EDGE)?;
    check(saturated != plain, "the export follows the mixer")?;

    // By command at a point, Luminance down: one step.
    let mut lowered = None;
    for (x, y) in POINTS {
        let done = client.execute(
            "develop.color_mixer.target",
            json!({ "channel": "luminance", "x": x, "y": y, "amount": -30 }),
        );
        if done.is_ok() {
            lowered = Some(settle(client)?);
            break;
        }
    }
    let lowered = lowered.ok_or("no colour for the target command")?;
    check(
        undo(&lowered) == "Undo Luminance (Target)",
        &format!("the target command is one step ({})", undo(&lowered)),
    )?;
    client.execute("develop.color_mixer.target_cancel", json!({}))?;

    // Calibration, last in the panel.
    show_panel_row(client, "develop.section.calibration")?;
    client.call("ui.click", json!({ "id": "develop.section.calibration" }))?;
    client.execute(
        "develop.set",
        json!({
            "calibration.red_hue": 30,
            "calibration.blue_saturation": 40,
            "calibration.shadows_tint": -20,
        }),
    )?;
    show_panel_row(client, "slider.calibration.blue_saturation")?;
    let calibrated = client.screenshot("03-calibration")?;
    check(
        mixer(&calibrated)["calibration_changed"] == "Shadows, Red, Blue",
        &format!(
            "Calibration names what is changed ({})",
            mixer(&calibrated)["calibration_changed"]
        ),
    )?;
    check(
        only_final(&lowered, &calibrated),
        "Calibration re-runs only the final pass",
    )?;
    let shifted = export_once(client, &dir.join("calibration"), EDGE)?;
    check(shifted != saturated, "the export follows the calibration")?;

    for _ in 0..3 {
        client.execute("develop.undo", json!({}))?;
    }
    let undone = settle(client)?;
    check(
        undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to the photo's settings",
    )?;
    let again = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        again == plain,
        "undone, the export is byte-identical to the one before",
    )?;
    // By command, not by scrolling back up: with the Tone Curve between
    // them, the expanded mixer is far above the Calibration heading.
    for section in ["calibration", "color_mixer"] {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    eprintln!("colour mixer: target drag, target command, calibration, undone");
    Ok(())
}

/// Colour Grading (#267): its heading opens on Shadows; a shadows and a
/// highlights tint (the second through the range buttons) re-run only the
/// final pass, are named on the collapsed heading and reach the export;
/// undone, the export is byte-identical. Its exports go to its own folder
/// and it changes no file or catalog row another step reads.
fn colour_grading(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let grading = |shot: &Value| shot["inspect"]["color_grading"].clone();
    let settle =
        |client: &mut Client| client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }));

    show_panel_row(client, "develop.section.color_grading")?;
    let before = settle(client)?;
    check(
        grading(&before) == json!({ "view": "shadows", "changed": "" }),
        &format!("the photo starts ungraded ({})", grading(&before)),
    )?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.call("ui.click", json!({ "id": "develop.section.color_grading" }))?;
    client.execute(
        "develop.set",
        json!({ "color_grading.shadow_hue": 215, "color_grading.shadow_saturation": 35 }),
    )?;
    show_panel_row(client, "slider.color_grading.balance")?;
    let shadows = client.screenshot("03-grading-shadows")?;
    check(
        grading(&shadows)["changed"] == "Shadows",
        &format!("a shadows tint is named ({})", grading(&shadows)),
    )?;
    let (before_runs, after_runs) = (runs(&before), runs(&shadows));
    check(
        before_runs[..3] == after_runs[..3] && after_runs[3] > before_runs[3],
        "Colour Grading re-runs the final pass and nothing before it",
    )?;
    show_panel_row(client, "develop.color_grading.range.highlights")?;
    client.call(
        "ui.click",
        json!({ "id": "develop.color_grading.range.highlights" }),
    )?;
    client.execute(
        "develop.set",
        json!({ "color_grading.highlight_hue": 45, "color_grading.highlight_saturation": 25 }),
    )?;
    show_panel_row(client, "slider.color_grading.highlight_saturation")?;
    let split = client.screenshot("03-grading-highlights")?;
    check(
        grading(&split) == json!({ "view": "highlights", "changed": "Shadows, Highlights" }),
        &format!("the range buttons show Highlights ({})", grading(&split)),
    )?;
    client.check_labelled("Colour Grading")?;
    let toned = export_once(client, &dir.join("split"), EDGE)?;
    check(toned != plain, "the export follows the grading")?;

    for _ in 0..2 {
        client.execute("develop.undo", json!({}))?;
    }
    let undone = settle(client)?;
    check(
        undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to the photo's settings",
    )?;
    let again = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        again == plain,
        "undone, the export is byte-identical to the one before",
    )?;
    client.execute("develop.color_grading.view", json!({ "view": "shadows" }))?;
    client.execute(
        "develop.section",
        json!({ "section": "color_grading", "expanded": false }),
    )?;
    eprintln!("colour grading: shadows and highlights tinted, exported, undone");
    Ok(())
}

/// Spot removal (#131): three spots (two healed, one cloned) added by
/// command re-run the spot stage but never the RAW decode; the tool draws
/// them and the visualise mode shows edges without being exported; the
/// export changes inside the spots and not outside them; undo removes them
/// one at a time and, back at none, the export is byte-identical.
fn spots(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    const RADIUS: f64 = 0.02;
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["spots"], &runs["linear"]].map(|value| value.as_u64())
    };
    let listed = |shot: &Value| {
        shot["inspect"]["spots"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    // A zoom glides (#71) and `ui.inspect` reports the view mid-glide.
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let before = client.screenshot("03-spots-before")?;
    check(listed(&before).is_empty(), "the photo starts without spots")?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.execute("develop.spot.toggle", json!({}))?;
    let added = [
        json!({ "x": 0.3, "y": 0.4, "radius": RADIUS, "mode": "heal" }),
        json!({
            "x": 0.62, "y": 0.55, "source_x": 0.74, "source_y": 0.35,
            "radius": RADIUS, "mode": "clone",
        }),
        json!({
            "x": 0.45, "y": 0.72, "source_x": 0.52, "source_y": 0.72,
            "radius": RADIUS * 0.75, "mode": "heal", "feather": 0.8,
        }),
    ];
    for spot in &added {
        client.execute("develop.spot.add", spot.clone())?;
    }
    let after = client.screenshot("03-spots-after")?;
    let spots = listed(&after);
    eprintln!(
        "spots: stage runs {:?} -> {:?}; {}",
        runs(&before),
        runs(&after),
        after["inspect"]["spots"]
    );
    check(spots.len() == 3, "three spots were added")?;
    check(
        spots
            .iter()
            .map(|spot| spot["mode"].as_str())
            .collect::<Vec<_>>()
            == [Some("heal"), Some("clone"), Some("heal")],
        "two are healed and one cloned",
    )?;
    let auto = &spots[0];
    check(
        (auto["source_x"].as_f64(), auto["source_y"].as_f64())
            != (auto["x"].as_f64(), auto["y"].as_f64()),
        "the first spot's source was found around it",
    )?;
    check(
        after["inspect"]["history"]["undo"] == "Undo Add Spot",
        "each spot is one step",
    )?;
    let [source, blended, _] = runs(&before);
    let [source_after, blended_after, _] = runs(&after);
    check(
        source_after == source && blended_after > blended,
        "spots re-run the spot stage and never the RAW decode",
    )?;
    let tool = &after["inspect"]["spot_tool"];
    check(
        tool["on_screen"]
            .as_array()
            .is_some_and(|marks| marks.len() == 3)
            && tool["selected"] == 2,
        "the tool draws the three spots with the last selected",
    )?;
    client.check_labelled("the spot tool")?;

    client.execute("develop.spot.visualise", json!({ "enabled": true }))?;
    let visualised = client.screenshot("03-spots-visualise")?;
    check(
        visualised["inspect"]["spot_tool"]["visualise"]["enabled"] == true,
        "the visualise mode is on",
    )?;
    check(
        visualised["inspect"]["history"] == after["inspect"]["history"],
        "the visualise mode is not an edit",
    )?;
    let shown = export_once(client, &dir.join("visualised"), EDGE)?;
    client.execute("develop.spot.visualise", json!({ "enabled": false }))?;
    client.execute("develop.spot.done", json!({}))?;
    let done = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        done["inspect"]["spot_tool"].is_null() && listed(&done).len() == 3,
        "Done closes the tool and keeps the spots",
    )?;
    let healed = export_once(client, &dir.join("after"), EDGE)?;
    check(shown == healed, "the export never shows the visualise mode")?;

    // Inside the spots the export changed; well away from them (past
    // JPEG blocks and the sharpening's reach) it did not.
    let (inside, outside) = spot_difference(&plain, &healed, &spots)?;
    eprintln!("spots: export mean difference inside {inside:.2}, outside {outside:.3}");
    check(inside > 1.0, "the export changes inside the spots")?;
    check(outside < 0.05, "the export does not change outside them")?;

    for remaining in [2, 1, 0] {
        client.execute("develop.undo", json!({}))?;
        let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        check(
            listed(&undone).len() == remaining,
            &format!("undo leaves {remaining} spots"),
        )?;
    }
    let undone = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        undone == plain,
        "with every spot undone the export is byte-identical to the one before",
    )?;
    eprintln!("spots: 3 added (heal, clone, heal), visualised, exported, undone");
    Ok(())
}

/// The mean absolute difference (0..255) of two exports inside the spots
/// and well outside them and their sources; `spots` as `ui.inspect` lists
/// them, with their place in the developed frame.
fn spot_difference(
    before: &[u8],
    after: &[u8],
    spots: &[Value],
) -> Result<(f64, f64), Box<dyn Error>> {
    let before = image::load_from_memory(before)?.to_rgb8();
    let after = image::load_from_memory(after)?.to_rgb8();
    check(
        before.dimensions() == after.dimensions(),
        "the exports have the same size",
    )?;
    let (width, height) = before.dimensions();
    let long = f64::from(width.max(height));
    let mut circles = Vec::new();
    for spot in spots {
        let output = &spot["output"];
        let at = |x: &str, y: &str| -> Result<(f64, f64), Box<dyn Error>> {
            Ok((
                output[x].as_f64().ok_or("a spot has no output place")? * f64::from(width),
                output[y].as_f64().ok_or("a spot has no output place")? * f64::from(height),
            ))
        };
        let radius = output["radius"].as_f64().ok_or("a spot has no radius")? * long;
        circles.push((at("x", "y")?, at("source_x", "source_y")?, radius));
    }
    // JPEG blocks (16 px with chroma subsampled) and sharpening reach past
    // a spot's edge.
    const MARGIN: f64 = 24.0;
    let (mut inside, mut inside_count) = (0.0, 0u64);
    let (mut outside, mut outside_count) = (0.0, 0u64);
    for (x, y, pixel) in before.enumerate_pixels() {
        let point = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let away = |centre: (f64, f64)| (point.0 - centre.0).hypot(point.1 - centre.1);
        let difference: f64 = pixel
            .0
            .iter()
            .zip(after.get_pixel(x, y).0)
            .map(|(a, b)| f64::from(a.abs_diff(b)))
            .sum::<f64>()
            / 3.0;
        if circles
            .iter()
            .any(|(centre, _, radius)| away(*centre) <= radius * 0.5)
        {
            inside += difference;
            inside_count += 1;
        } else if circles.iter().all(|(centre, source, radius)| {
            away(*centre) > radius + MARGIN && away(*source) > radius + MARGIN
        }) {
            outside += difference;
            outside_count += 1;
        }
    }
    check(
        inside_count > 0 && outside_count > 0,
        "the spots are in the export",
    )?;
    Ok((inside / inside_count as f64, outside / outside_count as f64))
}

/// Masked local adjustments (#198): a linear mask made by command darkens
/// the top of the picture in the view and the export, without re-running
/// the RAW decode or the linear stage (masks are in the final pass), and
/// leaves the bottom alone; undoing it gives the export byte for byte.
fn masks(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"]].map(|value| value.as_u64())
    };
    let listed = |shot: &Value| {
        shot["inspect"]["masks"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let before = client.screenshot("03-masks-before")?;
    check(listed(&before).is_empty(), "the photo starts without masks")?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;

    client.execute(
        "develop.mask.add",
        json!({ "kind": "linear", "start_x": 0.5, "start_y": 0.0, "end_x": 0.5, "end_y": 0.5 }),
    )?;
    client.execute("develop.mask.set", json!({ "exposure": -1.5 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let after = client.screenshot("03-masks-after")?;
    let masks = listed(&after);
    eprintln!(
        "masks: stage runs {:?} -> {:?}; {}",
        runs(&before),
        runs(&after),
        after["inspect"]["masks"]
    );
    check(masks.len() == 1, "one mask was added")?;
    check(
        masks[0]["kind"] == "linear" && masks[0]["name"] == "Linear 1",
        "the mask is linear, named for its kind",
    )?;
    check(
        masks[0]["renders"] == true && masks[0]["edits"]["exposure"] == -1.5,
        "the mask renders its exposure",
    )?;
    check(
        after["inspect"]["history"]["undo"] == "Undo Mask Exposure",
        &format!(
            "the last step is the mask's exposure ({})",
            after["inspect"]["history"]["undo"]
        ),
    )?;
    check(
        runs(&before) == runs(&after),
        "a mask re-runs neither the RAW decode nor the linear stage",
    )?;
    let masked = export_once(client, &dir.join("after"), EDGE)?;
    let (top, bottom) = band_difference(&plain, &masked)?;
    eprintln!("masks: export mean darkening top {top:.2}, bottom {bottom:.3}");
    check(top > 5.0, "the export is darker at the top")?;
    check(
        bottom.abs() < 0.05,
        "the export does not change at the bottom",
    )?;

    client.execute("develop.mask.set", json!({ "temperature": 80 }))?;
    let warm = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        listed(&warm)[0]["edits"]["temperature"] == 80.0
            && warm["inspect"]["history"]["undo"] == "Undo Mask Temp",
        &format!(
            "the mask's Temp is one step ({})",
            warm["inspect"]["history"]["undo"]
        ),
    )?;
    let warmed = export_once(client, &dir.join("warmed"), EDGE)?;
    let (top, bottom) = band_change(&masked, &warmed, |[red, _, blue]| {
        f64::from(red) - f64::from(blue)
    })?;
    eprintln!(
        "masks: Temp 80 raises red against blue by {top:.2} at the top, {bottom:.3} at the bottom"
    );
    check(top > 3.0, "the mask's Temp warms the top of the export")?;
    check(
        bottom.abs() < 0.05,
        "the mask's Temp does not change the bottom",
    )?;

    // Local Texture and Clarity (#198 step 4) in the spatial stage: only
    // under the mask, re-running neither the decode nor the linear stage.
    client.execute("develop.mask.set", json!({ "texture": 80 }))?;
    client.execute("develop.mask.set", json!({ "clarity": 60 }))?;
    let detail = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        listed(&detail)[0]["edits"]["texture"] == 80.0
            && listed(&detail)[0]["edits"]["clarity"] == 60.0
            && detail["inspect"]["history"]["undo"] == "Undo Mask Clarity",
        &format!(
            "the mask's Texture and Clarity are a step each ({})",
            detail["inspect"]["history"]["undo"]
        ),
    )?;
    check(
        runs(&before) == runs(&detail),
        "local Texture and Clarity re-run neither the RAW decode nor the linear stage",
    )?;
    let detailed = export_once(client, &dir.join("detailed"), EDGE)?;
    let (top, bottom) = band_changed(&warmed, &detailed)?;
    eprintln!(
        "masks: Texture 80 and Clarity 60 change {:.1}% of the top's pixels, {:.2}% of the bottom's",
        top * 100.0,
        bottom * 100.0
    );
    check(top > 0.1, "the mask's Texture and Clarity reach the export")?;
    check(
        bottom < 0.001,
        "the mask's Texture and Clarity do not change the bottom",
    )?;

    for remaining in [1, 1, 1, 1, 0] {
        client.execute("develop.undo", json!({}))?;
        let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        check(
            listed(&undone).len() == remaining,
            &format!("undo leaves {remaining} masks"),
        )?;
    }
    let undone = export_once(client, &dir.join("undone"), EDGE)?;
    check(
        undone == plain,
        "with the mask undone the export is byte-identical to the one before",
    )?;
    eprintln!("masks: a linear mask added and set by command, exported, undone");
    Ok(())
}

/// The Masks tool (#198): M opens it in place of the Develop panel; a
/// drag on the photo draws a linear mask from the top (after L) and a
/// radial one (after E), each one undo step, and the export darkens at
/// the top; the overlay (O) shows the selected mask without being an edit
/// or reaching the export; the brush (K) paints a mask that renders and
/// erases (X) back to the bytes before; a luminance range narrows the
/// linear mask, Pick sets a colour range from a click and a luminance
/// mask lifts the shadows (step 6); Cancel undoes everything since
/// the tool opened and the export is byte-identical to the one before.
fn mask_tool(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    let listed = |shot: &Value| {
        shot["inspect"]["masks"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let undo = |shot: &Value| shot["inspect"]["history"]["undo"].clone();
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let plain = export_once(client, &dir.join("before"), EDGE)?;
    let history = client.call("ui.inspect", json!({}))?["history"].clone();

    client.execute("develop.mask.toggle", json!({}))?;
    let opened = client.call("ui.inspect", json!({}))?;
    check(
        opened["mask_tool"].is_object() && opened["mask_tool"]["selected"].is_null(),
        "M opens the Masks tool with nothing selected",
    )?;
    let done = client.call("ui.widgets", json!({ "contains": "mask.done" }))?;
    check(
        done["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.len() == 1),
        "the Masks panel replaces the Develop panel",
    )?;

    // L, then a drag down from the top of the photo.
    client.execute("develop.mask.draw", json!({ "kind": "linear" }))?;
    let found = client.call("ui.widgets", json!({ "contains": "mask.canvas" }))?;
    let height = found["widgets"]
        .as_array()
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "mask.canvas"))
        .and_then(|widget| number(&widget["rect"]["height"]))
        .ok_or("the Masks tool's canvas is on screen")?;
    client.call(
        "ui.drag",
        json!({ "id": "mask.canvas", "x": 0.5, "y": 0.12, "dx": 0, "dy": height * 0.3 }),
    )?;
    let linear = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        listed(&linear).len() == 1 && listed(&linear)[0]["kind"] == "linear",
        "a drag after L draws a linear mask",
    )?;
    check(
        undo(&linear) == "Undo Add Linear Mask",
        &format!("drawing it is one step ({})", undo(&linear)),
    )?;
    client.execute("develop.mask.set", json!({ "exposure": -1.5 }))?;

    // E, then a drag out from the lower right.
    client.execute("develop.mask.draw", json!({ "kind": "radial" }))?;
    client.call(
        "ui.drag",
        json!({ "id": "mask.canvas", "x": 0.7, "y": 0.65, "dx": height * 0.15, "dy": height * 0.1 }),
    )?;
    client.execute(
        "develop.mask.set",
        json!({ "exposure": 0.7, "saturation": -40 }),
    )?;
    let drawn = client.screenshot("03-mask-tool-drawn")?;
    let masks = listed(&drawn);
    let tool = &drawn["inspect"]["mask_tool"];
    eprintln!("mask tool: {} {}", drawn["inspect"]["masks"], tool);
    check(
        masks.len() == 2 && masks[1]["kind"] == "radial" && masks[1]["name"] == "Radial 1",
        "a drag after E draws a radial mask",
    )?;
    check(
        tool["selected"] == 1
            && tool["on_screen"]
                .as_array()
                .is_some_and(|marks| marks.len() == 2),
        "the tool draws both masks with the new one selected",
    )?;
    client.check_labelled("the Masks tool")?;
    let masked = export_once(client, &dir.join("drawn"), EDGE)?;
    let (top, _) = band_difference(&plain, &masked)?;
    eprintln!("mask tool: export mean darkening at the top {top:.2}");
    check(top > 5.0, "the mask drawn by pointer renders in the export")?;

    client.execute("develop.mask.select", json!({ "index": 0 }))?;
    client.execute("develop.mask.overlay", json!({ "enabled": true }))?;
    let tinted = client.screenshot("03-mask-tool-overlay")?;
    check(
        tinted["inspect"]["mask_tool"]["overlay"]["shown"] == true,
        "O shows the overlay",
    )?;
    check(
        tinted["inspect"]["history"] == drawn["inspect"]["history"],
        "the overlay is not an edit",
    )?;
    let shown = export_once(client, &dir.join("tinted"), EDGE)?;
    check(shown == masked, "the export never shows the overlay")?;
    client.call("ui.theme", json!({ "name": "warm" }))?;
    client.screenshot("08-warm-mask-tool")?;
    client.call("ui.theme", json!({ "name": "graphite" }))?;
    client.execute("develop.mask.overlay", json!({ "enabled": false }))?;

    // K, then a drag across the lower part of the photo paints a brush
    // mask (#198 step 5); the brush stays armed, and X then a wider drag
    // along the same path erases it all.
    client.execute("develop.mask.draw", json!({ "kind": "brush" }))?;
    client.execute("develop.mask.brush", json!({ "radius": 0.03 }))?;
    let width = found["widgets"]
        .as_array()
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "mask.canvas"))
        .and_then(|widget| number(&widget["rect"]["width"]))
        .ok_or("the Masks tool's canvas has a width")?;
    let stroke = json!({ "id": "mask.canvas", "x": 0.25, "y": 0.85, "dx": width * 0.5, "dy": 0 });
    client.call("ui.drag", stroke.clone())?;
    client.execute("develop.mask.set", json!({ "exposure": 1.5 }))?;
    let brushed = client.screenshot("03-mask-tool-brush")?;
    let masks = listed(&brushed);
    let tool = &brushed["inspect"]["mask_tool"];
    eprintln!(
        "mask tool: brush {} {}",
        masks.last().unwrap_or(&Value::Null),
        tool["brush"]
    );
    check(
        masks.len() == 3
            && masks[2]["kind"] == "brush"
            && masks[2]["strokes"]
                .as_array()
                .is_some_and(|strokes| strokes.len() == 1),
        "a drag after K paints a brush mask with one stroke",
    )?;
    check(
        tool["mode"] == "brush" && tool["selected"] == 2,
        "the brush stays armed on its mask",
    )?;
    let painted = export_once(client, &dir.join("brushed"), EDGE)?;
    let (brushed_top, brushed_bottom) = band_changed(&masked, &painted)?;
    eprintln!(
        "mask tool: the brush changes {:.1}% of the bottom's pixels, {:.2}% of the top's",
        brushed_bottom * 100.0,
        brushed_top * 100.0
    );
    check(
        brushed_bottom > 0.02,
        "the brush stroke renders in the export",
    )?;
    check(brushed_top < 0.001, "the brush leaves the top alone")?;
    client.execute("develop.mask.erase", json!({}))?;
    client.execute("develop.mask.brush", json!({ "radius": 0.08, "flow": 100 }))?;
    client.call("ui.drag", stroke)?;
    let erased = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undo(&erased) == "Undo Erase Stroke",
        &format!("erasing is one step ({})", undo(&erased)),
    )?;
    let erased = export_once(client, &dir.join("erased"), EDGE)?;
    check(
        erased == masked,
        "erased all along its stroke the export is byte-identical to the one before",
    )?;
    client.execute("develop.mask.erase", json!({}))?;
    client.execute("develop.mask.draw", json!({ "kind": "none" }))?;

    // Ranges and components (#198 step 6): the linear mask narrowed to the
    // bright darkens the top less; Pick sets a subtracted colour range from
    // a click on the photo; a luminance mask on its own lifts the shadows.
    client.execute(
        "develop.mask.component.add",
        json!({ "index": 0, "kind": "luminance", "low": 55, "feather": 20 }),
    )?;
    let narrowed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undo(&narrowed) == "Undo Add Luminance Component",
        &format!("a component is one step ({})", undo(&narrowed)),
    )?;
    let sky = &listed(&narrowed)[0];
    check(
        sky["kind"] == "combined" && sky["components"][1]["mode"] == "intersect",
        &format!("a range intersects by default: {sky}"),
    )?;
    client.execute("develop.mask.select", json!({ "index": 0, "component": 1 }))?;
    client.execute("develop.mask.overlay", json!({ "enabled": true }))?;
    let shot = client.screenshot("03-mask-tool-luminance-component")?;
    check(
        shot["inspect"]["mask_tool"]["component"] == 1,
        "the luminance component is selected",
    )?;
    let ranged = export_once(client, &dir.join("narrowed"), EDGE)?;
    let (ranged_top, _) = band_difference(&plain, &ranged)?;
    eprintln!(
        "mask tool: a luminance range keeps {ranged_top:.2} of {top:.2} darkening at the top"
    );
    check(
        ranged_top > 0.5 && ranged_top < top,
        "narrowed to the bright, the gradient darkens the top less",
    )?;
    client.execute(
        "develop.mask.component.add",
        json!({ "index": 0, "kind": "colour", "mode": "subtract" }),
    )?;
    client.execute("develop.mask.pick", json!({ "index": 0, "component": 2 }))?;
    let armed = client.call("ui.inspect", json!({}))?;
    check(
        armed["mask_tool"]["picking"] == true && armed["mask_tool"]["component"] == 2,
        "Pick arms on the colour range",
    )?;
    client.call(
        "ui.click",
        json!({ "id": "mask.canvas", "x": 0.5, "y": 0.3 }),
    )?;
    let picked = client.screenshot("03-mask-tool-colour-pick")?;
    eprintln!("mask tool: picked {}", listed(&picked)[0]["components"][2]);
    check(
        undo(&picked) == "Undo Pick Mask Colour"
            && picked["inspect"]["mask_tool"]["picking"] == false,
        &format!("a click picks the colour as one step ({})", undo(&picked)),
    )?;
    client.execute(
        "develop.mask.add",
        json!({ "kind": "luminance", "low": 0, "high": 25, "feather": 40 }),
    )?;
    client.execute(
        "develop.mask.set",
        json!({ "shadows": 60, "exposure": 0.5 }),
    )?;
    let shadows = client.screenshot("03-mask-tool-luminance-mask")?;
    let added = listed(&shadows);
    check(
        added.last().is_some_and(|mask| mask["kind"] == "luminance")
            && shadows["inspect"]["mask_tool"]["overlay"]["shown"] == true,
        "a luminance mask on its own, under the overlay",
    )?;
    client.check_labelled("the Masks tool's components")?;
    let lifted = export_once(client, &dir.join("shadows"), EDGE)?;
    check(lifted != ranged, "the luminance mask renders in the export")?;
    client.execute("develop.mask.overlay", json!({ "enabled": false }))?;

    client.execute("develop.mask.cancel", json!({}))?;
    let cancelled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        cancelled["inspect"]["mask_tool"].is_null() && listed(&cancelled).is_empty(),
        "Cancel closes the tool and undoes its masks",
    )?;
    check(
        cancelled["inspect"]["history"] == history,
        "Cancel leaves the history as it was",
    )?;
    let undone = export_once(client, &dir.join("cancelled"), EDGE)?;
    check(
        undone == plain,
        "after Cancel the export is byte-identical to the one before",
    )?;
    eprintln!(
        "mask tool: linear and radial drawn, brush painted and erased, ranges and \
         components, overlay, cancelled"
    );
    Ok(())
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

/// The histogram and the clipping overlay (#144) at Fit: an exposure
/// change recounts the shown frame without re-running source, linear or
/// spatial; the overlay is a view mode (not an edit, not in the export, not
/// in the histogram); the triangles toggle and hover-preview their side.
fn clipping(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const BRIGHT: f64 = 3.0;
    const EDGE: &str = "1024";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [&runs["source"], &runs["linear"], &runs["spatial"]].map(|value| value.as_u64())
    };
    let shown = |shot: &Value, side: &str| shot["inspect"]["clipping"]["shown"][side] == true;
    let histogram = client.screenshot("03-histogram")?;
    let counts = &histogram["inspect"]["histogram"];
    eprintln!(
        "histogram: {} px, means {}, highlights {}, shadows {}",
        counts["pixels"], counts["means"], counts["highlights"], counts["shadows"]
    );
    check(
        number(&counts["pixels"]).is_some_and(|pixels| pixels > 0.0),
        "the histogram counts the shown photo",
    )?;
    check(
        !shown(&histogram, "highlights") && !shown(&histogram, "shadows"),
        "the clipping overlay starts off",
    )?;

    client.execute("develop.set", json!({ "light.exposure": BRIGHT }))?;
    let clipped = client.screenshot("03-histogram-clipped")?;
    let counts = clipped["inspect"]["histogram"].clone();
    eprintln!(
        "exposure {BRIGHT:+}: highlights {}, stage runs {:?} -> {:?}",
        counts["highlights"],
        runs(&histogram),
        runs(&clipped)
    );
    check(
        counts["serial"] != histogram["inspect"]["histogram"]["serial"],
        "the histogram follows the edit",
    )?;
    let clipping = |counts: &Value| {
        counts["highlights"]["counts"]
            .as_array()
            .map_or(0, |counts| {
                counts.iter().filter_map(Value::as_u64).sum::<u64>()
            })
    };
    check(
        clipping(&counts) > 10 * clipping(&histogram["inspect"]["histogram"]).max(1)
            && counts["highlights"]["channels"]
                .as_array()
                .is_some_and(|channels| !channels.is_empty()),
        "exposure +3 clips the highlights",
    )?;
    check(
        runs(&clipped) == runs(&histogram),
        "an exposure change re-runs no source, linear or spatial stage",
    )?;

    let history = clipped["inspect"]["history"]["undo"].clone();
    client.execute("view.clipping", json!({}))?;
    let overlay = client.screenshot("03-clipping")?;
    check(
        shown(&overlay, "highlights") && shown(&overlay, "shadows"),
        "view.clipping (J) shows both sides",
    )?;
    check(
        overlay["inspect"]["history"]["undo"] == history
            && overlay["inspect"]["controls"] == clipped["inspect"]["controls"],
        "the overlay is not an edit",
    )?;
    check(
        overlay["inspect"]["histogram"]["bins"] == counts["bins"],
        "the overlay leaves the histogram alone",
    )?;
    check(
        runs(&overlay) == runs(&histogram),
        "the overlay re-runs no source, linear or spatial stage",
    )?;
    // Exporting may change the viewport's size, and so what the histogram
    // counts: the histogram is compared above, before any export.
    let marked = export_once(client, &dir.join("overlay"), EDGE)?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        shown(&settled, "highlights"),
        "exporting leaves the overlay on",
    )?;
    client.execute("view.clipping", json!({ "shown": false }))?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;
    check(
        marked == plain,
        "the export is the photo, never the overlay",
    )?;

    client.call("ui.hover", json!({ "id": "develop.histogram.shadows" }))?;
    let hovered = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        shown(&hovered, "shadows") && !shown(&hovered, "highlights"),
        "hovering the shadows triangle shows the shadows only",
    )?;
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let left = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        !shown(&left, "shadows"),
        "leaving the triangle hides the shadows again",
    )?;
    client.call("ui.click", json!({ "id": "develop.histogram.highlights" }))?;
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let toggled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        toggled["inspect"]["clipping"]["shown"] == json!({ "highlights": true, "shadows": false }),
        "a click on the highlights triangle shows the highlights",
    )?;
    client.execute("view.clipping", json!({ "shown": false }))?;
    client.execute("develop.set", json!({ "light.exposure": EXPOSURE }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    eprintln!("clipping: histogram, exposure {BRIGHT:+}, overlay, hover and click");
    Ok(())
}

/// Settings window’s Appearance section (#94): Graphite by default; `ui.theme` switches
/// to Warm live, and the Develop renderer's surround follows. Screenshots
/// of Develop (histogram and black & white), the crop tool and the Library
/// in Warm, then back to Graphite. The theme never reaches the photo: the
/// export is byte-identical in either.
fn appearance(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "1024";
    const GRAPHITE: &str = "#1c1c1c";
    const WARM: &str = "#171717";
    let theme = |name: &str, surround: &str| json!({ "theme": name, "surround": surround, "renderer_surround": surround, "larger_text": false });
    let shot = client.screenshot("08-graphite-develop")?;
    check(
        shot["inspect"]["appearance"] == theme("graphite", GRAPHITE),
        "Graphite is the default and the renderer draws its surround",
    )?;
    check_surround(client, &shot, GRAPHITE)?;
    let graphite = export_once(client, &dir.join("graphite"), EDGE)?;

    let warm = client.call("ui.theme", json!({ "name": "warm" }))?;
    check(
        warm == theme("warm", WARM),
        &format!("ui.theme switches to Warm live ({warm})"),
    )?;
    // The histogram above Black & White's mix: fold the sections between.
    const FOLDED: [&str; 3] = ["white_balance", "light", "color"];
    for section in FOLDED {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": false }),
        )?;
    }
    client.execute("develop.black_white", json!({ "enabled": true }))?;
    let develop = client.screenshot("08-warm-develop")?;
    check(
        develop["inspect"]["appearance"] == theme("warm", WARM)
            && develop["inspect"]["black_white"]["enabled"] == true,
        "Develop shows black & white in Warm",
    )?;
    check_surround(client, &develop, WARM)?;
    client.execute("develop.undo", json!({}))?;
    for section in FOLDED {
        client.execute(
            "develop.section",
            json!({ "section": section, "expanded": true }),
        )?;
    }
    let warm_export = export_once(client, &dir.join("warm"), EDGE)?;
    check(
        warm_export == graphite,
        "the export is byte-identical in either theme",
    )?;

    client.execute("crop.toggle", json!({}))?;
    client.screenshot("08-warm-crop")?;
    client.execute("crop.cancel", json!({}))?;
    client.execute("view.grid", json!({}))?;
    let library = client.screenshot("08-warm-library")?;
    check(
        library["inspect"]["mode"] == "library",
        "the Library in Warm",
    )?;
    client.execute("library.open", json!({}))?;

    let back = client.call("ui.theme", json!({ "name": "graphite" }))?;
    check(
        back == theme("graphite", GRAPHITE),
        "ui.theme switches back to Graphite",
    )?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        settled["inspect"]["mode"] == "develop",
        "the photo is open in Develop again",
    )?;

    // Settings window’s Appearance section, Larger Text (#264): the type one step larger,
    // live; the buttons widen with their labels.
    let width = |client: &mut Client, id: &str| -> Result<f64, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id))
            .and_then(|widget| widget["rect"]["width"].as_f64())
            .ok_or_else(|| format!("no `{id}` in ui.widgets").into())
    };
    const LABEL: &str = "mode.library";
    let before = width(client, LABEL)?;
    client.execute("appearance.larger_text", json!({ "enabled": true }))?;
    let larger = client.screenshot("08-larger-text-develop")?;
    check(
        larger["inspect"]["appearance"]["larger_text"] == true,
        "Larger Text is on",
    )?;
    let after = width(client, LABEL)?;
    check(
        after > before,
        &format!("the Library button widens with its text ({before} -> {after})"),
    )?;
    client.check_labelled("Develop with Larger Text")?;
    client.execute("appearance.larger_text", json!({ "enabled": false }))?;
    let normal = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        normal["inspect"]["appearance"]["larger_text"] == false,
        "Larger Text is off again",
    )?;
    eprintln!("appearance: graphite, warm (develop, crop, library), graphite, larger text");
    Ok(())
}

/// The screenshot `shot` shows `surround` (`#rrggbb`) at the Develop
/// viewport's left edge, halfway down: the renderer's letterbox beside the
/// photo at Fit.
fn check_surround(client: &mut Client, shot: &Value, surround: &str) -> Result<(), Box<dyn Error>> {
    let found = client.call("ui.widgets", json!({ "contains": "develop.viewport" }))?;
    let viewport = found["widgets"]
        .as_array()
        .and_then(|widgets| {
            widgets
                .iter()
                .find(|widget| widget["id"] == "develop.viewport")
        })
        .ok_or("no develop.viewport widget")?;
    let rect = &viewport["rect"];
    let (x, y, height) = (
        number(&rect["x"]).ok_or("no viewport x")?,
        number(&rect["y"]).ok_or("no viewport y")?,
        number(&rect["height"]).ok_or("no viewport height")?,
    );
    let window = number(&found["window"]["width"]).ok_or("no window width")?;
    let path = shot["path"].as_str().ok_or("the screenshot has no path")?;
    let mut reader = png::Decoder::new(BufReader::new(File::open(path)?)).read_info()?;
    let mut pixels = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or("the screenshot is too large")?
    ];
    let info = reader.next_frame(&mut pixels)?;
    let scale = f64::from(info.width) / window;
    let (column, row) = (
        ((x + 3.0) * scale) as usize,
        ((y + height / 2.0) * scale) as usize,
    );
    let at = row * info.line_size + column * info.color_type.samples();
    let pixel = &pixels[at..at + 3];
    let shown = format!("#{:02x}{:02x}{:02x}", pixel[0], pixel[1], pixel[2]);
    check(
        shown == surround,
        &format!("{path} shows the surround {surround} beside the photo (found {shown})"),
    )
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

/// LUTs (#81): a generated channel swap is imported into the catalog's
/// library and applied as one step that re-runs only the final pass; the
/// export is the swap of the plain export (within JPEG tolerance),
/// strength 0 is the plain export's bytes, 50 % and the F-Log2 input change
/// it, and undo returns to no LUT.
/// Presets (#188): save the photo's look as a preset, see it in the
/// Develop panel's Presets section, preview it (by the keys' command and
/// by resting the pointer on it) without recording anything, apply it,
/// take its Amount to 50 % (which fades its red point curve half way,
/// #256), open the Save dialog, and undo. `root` is the
/// app's `--presets-root`, never the user's folder.
fn presets(client: &mut Client, root: &Path) -> Result<(), Box<dyn Error>> {
    const NAME: &str = "Demo Look";
    client.execute(
        "develop.section",
        json!({ "section": "presets", "expanded": true }),
    )?;
    client.execute(
        "develop.set",
        json!({ "light.contrast": 30, "color.vibrance": 25 }),
    )?;
    // A red point curve, which the Amount fades (#256).
    client.execute(
        "develop.tone_curve.points",
        json!({ "channel": "red", "points": "0:0,64:32,192:224,255:255" }),
    )?;
    client.execute("develop.preset.save", json!({ "name": NAME }))?;
    check(
        root.join("Presets/My Looks/Demo Look.json").is_file(),
        "the preset is written to the presets folder",
    )?;
    client.execute(
        "develop.set",
        json!({ "light.contrast": 0, "color.vibrance": 0 }),
    )?;
    client.execute(
        "develop.tone_curve.points",
        json!({ "channel": "red", "points": "off" }),
    )?;
    let saved = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let panel = &saved["inspect"]["presets"]["panel"];
    eprintln!("presets: {}", panel["rows"]);
    check(
        panel["expanded"] == true
            && panel["rows"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["name"] == NAME
                        && row["kind"] == "preset"
                        && row["summary"]
                            .as_str()
                            .is_some_and(|summary| summary.contains("Tone"))
                })
            }),
        "the section lists the preset",
    )?;
    let undo = saved["inspect"]["history"]["undo"].clone();
    client.screenshot("03-presets-section")?;
    client.check_labelled("the Presets section")?;

    // The keys' preview: L, then a highlight, records nothing.
    client.execute("develop.preset.focus", json!({}))?;
    client.execute("develop.preset.highlight", json!({ "name": NAME }))?;
    let previewed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        previewed["inspect"]["presets"]["panel"]["previewing"]["name"] == NAME
            && previewed["inspect"]["history"]["undo"] == undo,
        "a highlighted preset previews without a step",
    )?;
    client.execute("develop.preset.preview", json!({}))?;

    // Resting the pointer on its row previews it too.
    let rows = previewed["inspect"]["presets"]["panel"]["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let index = rows
        .iter()
        .position(|row| row["name"] == NAME)
        .ok_or("no Demo Look row")?;
    client.call("ui.hover", json!({ "id": format!("preset.row.{index}") }))?;
    // The row's own delay is short; wait for the preview, not for a time.
    let deadline = Instant::now() + Duration::from_secs(10);
    while client.call("ui.inspect", json!({}))?["presets"]["panel"]["previewing"]["name"] != NAME {
        check(
            Instant::now() < deadline,
            "resting on a preset previews it within 10 s",
        )?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let hovered = client.screenshot("03-presets-hover")?;
    check(
        hovered["inspect"]["presets"]["panel"]["previewing"]["name"] == NAME
            && hovered["inspect"]["history"]["undo"] == undo,
        "resting on a preset previews it without a step",
    )?;
    // Leaving the list ends the pointer's preview as the pointer moves,
    // with no timer to wait for, even though the keys' highlight is still
    // on the same preset.
    client.call("ui.hover", json!({ "id": "develop.viewport" }))?;
    let left = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        left["inspect"]["presets"]["panel"]["previewing"].is_null(),
        "leaving the list ends the preview",
    )?;

    // Apply, then the Amount amends the same step.
    client.execute("develop.preset.apply", json!({ "name": NAME }))?;
    client.execute("develop.preset.amount", json!({ "amount": 50 }))?;
    let amount = client.screenshot("03-presets-amount")?;
    let inspect = &amount["inspect"];
    check(
        inspect["presets"]["panel"]["amount"].as_f64() == Some(50.0)
            && inspect["history"]["undo"]
                .as_str()
                .is_some_and(|undo| undo.contains(NAME) && undo.contains("50 %")),
        &format!(
            "the Amount amends the applied step ({})",
            inspect["history"]["undo"]
        ),
    )?;
    // Half way, the red curve is half way between the straight line and
    // the preset's, at both ends' points; nothing switches fully.
    eprintln!(
        "presets: red curve at 50 % {}",
        inspect["tone_curve"]["points"]["red"]
    );
    check(
        inspect["tone_curve"]["points"]["red"]
            == json!([[0.0, 0.0], [64.0, 48.0], [192.0, 208.0], [255.0, 255.0]])
            && inspect["presets"]["panel"]["amount_note"] == "",
        &format!(
            "the Amount fades the point curve ({}, note {})",
            inspect["tone_curve"]["points"]["red"], inspect["presets"]["panel"]["amount_note"]
        ),
    )?;

    // The Save dialog, labelled; Cancel closes it.
    client.execute("develop.preset.new", json!({}))?;
    let dialog = client.screenshot("03-presets-save-dialog")?;
    check(
        dialog["inspect"]["presets"]["panel"]["dialog"]["kind"] == "save",
        "Save Current Settings as Preset… opens the dialog",
    )?;
    client.check_labelled("the Save Preset dialog")?;
    client.call("ui.click", json!({ "id": "preset.dialog.cancel" }))?;
    let closed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        closed["inspect"]["presets"]["panel"]["dialog"].is_null(),
        "Cancel closes the dialog",
    )?;
    client.execute("edit.undo", json!({}))?;
    Ok(())
}

/// Import Presets… (#175): synthetic Lightroom and Camera Raw
/// presets (written by hand for the tests, never a real pack) in this
/// step's own folder, reviewed as a dry run, imported into this step's own
/// group of the app's `--presets-root`, then undone and redone as one
/// Library step and undone again, so no other step sees them.
fn preset_import(client: &mut Client, dir: &Path, root: &Path) -> Result<(), Box<dyn Error>> {
    const GROUP: &str = "Demo Lightroom Import";
    const FIXTURES: [(&str, &str); 4] = [
        (
            "Synthetic Pack/Synthetic Film.lrtemplate",
            include_str!(
                "../../crates/preset-import/tests/fixtures/Synthetic Pack/Synthetic Film.lrtemplate"
            ),
        ),
        (
            "Synthetic Pack/Synthetic Fade.lrtemplate",
            include_str!(
                "../../crates/preset-import/tests/fixtures/Synthetic Pack/Synthetic Fade.lrtemplate"
            ),
        ),
        (
            "Synthetic Pack/Synthetic Haze.lrtemplate",
            include_str!(
                "../../crates/preset-import/tests/fixtures/Synthetic Pack/Synthetic Haze.lrtemplate"
            ),
        ),
        (
            "xmp/Synthetic Film.xmp",
            include_str!("../../crates/preset-import/tests/fixtures/xmp/Synthetic Film.xmp"),
        ),
    ];
    let _ = fs::remove_dir_all(dir);
    for (name, text) in FIXTURES {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().ok_or("no parent")?)?;
        fs::write(path, text)?;
    }
    let source = dir.to_str().ok_or("the preset folder is not UTF-8")?;
    client.execute("preset_import.open", json!({ "path": source }))?;
    // A pack open with its presets, and a preset with its fields.
    client.execute("preset_import.toggle", json!({ "row": 0 }))?;
    client.execute("preset_import.toggle", json!({ "row": 2 }))?;
    let review = client.screenshot("03-preset-import-review")?;
    let state = &review["inspect"]["presets"]["import"];
    eprintln!(
        "preset import: {} to import, missing tools {}",
        state["to_import"], state["missing_tools"]
    );
    check(
        state["to_import"] == 3
            && state["rows"].as_array().is_some_and(|rows| {
                rows.iter()
                    .any(|row| row["kind"] == "field" && row["label"] == "ToneCurvePV2012Red")
            }),
        "the review lists the presets and the open preset's fields",
    )?;
    client.check_labelled("the preset import review")?;
    client.execute("preset_import.group", json!({ "group": GROUP }))?;
    let grouped = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        grouped["inspect"]["presets"]["import"]["groups"] == json!([GROUP]),
        "the review imports into the typed group",
    )?;
    client.call("ui.click", json!({ "id": "preset_import.import" }))?;
    let group = root.join("Presets").join(GROUP);
    let imported = [
        group.join("Synthetic Film.json"),
        group.join("Synthetic Fade.json"),
    ];
    let done = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        done["inspect"]["presets"]["import"].is_null()
            && imported.iter().all(|path| path.is_file())
            && !group.join("Synthetic Haze.json").exists(),
        "Import writes the presets that set something PWL has",
    )?;
    client.execute("library.undo", json!({}))?;
    check(
        imported.iter().all(|path| !path.exists()),
        "undo removes the imported presets",
    )?;
    client.execute("library.redo", json!({}))?;
    check(
        imported.iter().all(|path| path.is_file()),
        "redo writes them again",
    )?;
    client.execute("library.undo", json!({}))?;
    Ok(())
}

/// The demo's camera profiles (#254): one synthetic profile, "PWL
/// Synthetic", per fixture camera, written by the demo (never an Adobe or
/// VSCO file) into its own folder, which every launch reads instead of
/// the machine's profile folders.
const SYNTHETIC_PROFILE: &str = "PWL Synthetic";
const PROFILE_CAMERAS: [&str; 4] = [
    "Fujifilm GFX 50R",
    "Fujifilm X-Pro2",
    "Nikon Z 50",
    "Pentax K10D",
];

fn write_synthetic_profiles(dir: &Path) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(dir)?;
    for camera in PROFILE_CAMERAS {
        let parts = camera_profiles::synthetic_parts(SYNTHETIC_PROFILE, camera, 1.0);
        fs::write(
            dir.join(format!("{camera} {SYNTHETIC_PROFILE}.dcp")),
            camera_profiles::write(&parts),
        )?;
    }
    Ok(())
}

/// The camera profile (#254): the Profile section lists the synthetic
/// profile for the open photo's camera (and nothing from the machine's
/// folders); choosing it is one step that re-runs only the final pass and
/// changes the export; an unknown name is refused; undo, the export is
/// the plain photo's bytes again.
fn camera_profile(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    fs::create_dir_all(dir)?;
    // The profile folders are read in the background from launch; the
    // camera's list is null until they are.
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.call("ui.inspect", json!({}))?["camera_profiles"].is_null() {
        check(
            Instant::now() < deadline,
            "the camera profile folders are read",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }
    // The section starts collapsed, last in the panel.
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": true }),
    )?;
    show_panel_row(client, "develop.profile.choice")?;
    let before = client.screenshot("03-profile-none")?;
    let inspect = &before["inspect"];
    eprintln!(
        "profile: {} of {}",
        inspect["profile"], inspect["camera_profiles"]
    );
    check(
        inspect["profile"].is_null(),
        "the photo starts without a camera profile",
    )?;
    check(
        inspect["camera_profiles"]
            .as_array()
            .is_some_and(|installed| {
                installed.len() == 1 && installed[0]["name"] == SYNTHETIC_PROFILE
            }),
        "the camera's profiles are the demo's synthetic one alone",
    )?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;

    client.execute("develop.profile.set", json!({ "name": SYNTHETIC_PROFILE }))?;
    let chosen = client.screenshot("03-profile-synthetic")?;
    let inspect = &chosen["inspect"];
    check(
        inspect["profile"]["name"] == SYNTHETIC_PROFILE
            && inspect["profile"]["missing"] == false
            && inspect["profile"]["hash"]
                .as_str()
                .is_some_and(|hash| hash.len() == 64),
        "the profile is chosen by name and pinned to its file",
    )?;
    check(
        inspect["history"]["undo"] == format!("Undo Profile: {SYNTHETIC_PROFILE}").as_str(),
        "choosing a profile is one step",
    )?;
    let (was, now) = (runs(&before), runs(&chosen));
    eprintln!("profile: stage runs {was:?} -> {now:?}");
    check(
        was[..3] == now[..3] && now[3] > was[3],
        "a profile re-runs the final pass and nothing before it",
    )?;
    let profiled = export_once(client, &dir.join("synthetic"), EDGE)?;
    check(profiled != plain, "the profile changes the export")?;
    check(
        client
            .execute("develop.profile.set", json!({ "name": "Not Installed" }))
            .is_err(),
        "a profile the camera does not have is refused",
    )?;

    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["profile"].is_null(),
        "undo returns to no profile",
    )?;
    check(
        export_once(client, &dir.join("undone"), EDGE)? == plain,
        "without a profile the export is the plain photo's bytes",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "profile", "expanded": false }),
    )?;
    eprintln!("profile: listed, chosen, refused, undone");
    Ok(())
}

/// Import Presets… reads each file's format from its content (#255):
/// synthetic presets (never a real pack) in this step's own folder, one a
/// Lightroom template named .json, one a PWL preset, one JSON that is not
/// a preset. Reviewed, imported into this step's own group, undone. Then a
/// failure, which the problem banner shows until the next action works.
fn preset_formats(client: &mut Client, dir: &Path, root: &Path) -> Result<(), Box<dyn Error>> {
    const GROUP: &str = "Demo Preset Formats";
    const FIXTURES: [(&str, &str); 6] = [
        (
            "Synthetic Json Template.json",
            include_str!(
                "../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Json Template.json"
            ),
        ),
        (
            "Synthetic Returned.json",
            include_str!(
                "../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Returned.json"
            ),
        ),
        (
            "Synthetic Classic.lrtemplate",
            include_str!(
                "../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Classic.lrtemplate"
            ),
        ),
        (
            "Synthetic Camera Raw.xmp",
            include_str!(
                "../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Camera Raw.xmp"
            ),
        ),
        (
            "Synthetic Look.json",
            include_str!(
                "../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/Synthetic Look.json"
            ),
        ),
        (
            "notes.json",
            include_str!("../../crates/preset-import/tests/mixed/Synthetic Mixed Pack/notes.json"),
        ),
    ];
    let _ = fs::remove_dir_all(dir);
    let pack = dir.join("Synthetic Mixed Pack");
    fs::create_dir_all(&pack)?;
    for (name, text) in FIXTURES {
        fs::write(pack.join(name), text)?;
    }
    let source = pack.to_str().ok_or("the preset folder is not UTF-8")?;
    client.execute("preset_import.open", json!({ "path": source }))?;
    let review = client.screenshot("03-preset-import-formats")?;
    let state = &review["inspect"]["presets"]["import"];
    let format_of = |file: &str| {
        state["items"].as_array().and_then(|items| {
            items
                .iter()
                .find(|item| item["file"] == file)
                .map(|item| item["format"].clone())
        })
    };
    eprintln!("preset formats: {} to import", state["to_import"]);
    check(
        format_of("Synthetic Json Template.json") == Some(json!("lrtemplate"))
            && format_of("Synthetic Returned.json") == Some(json!("lrtemplate"))
            && format_of("Synthetic Camera Raw.xmp") == Some(json!("XMP"))
            && format_of("Synthetic Look.json") == Some(json!("PWL"))
            && format_of("notes.json") == Some(json!("unknown"))
            && state["to_import"] == 5,
        "each file's format is read from its content, whatever its extension",
    )?;
    check(
        state["rows"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|row| row["kind"] == "preset" && row["value"] == "lrtemplate")
        }),
        "the review shows each preset's format",
    )?;
    client.check_labelled("the preset import review of mixed formats")?;
    client.execute("preset_import.group", json!({ "group": GROUP }))?;
    client.call("ui.click", json!({ "id": "preset_import.import" }))?;
    let group = root.join("Presets").join(GROUP);
    let imported = [
        group.join("Synthetic Json Template.json"),
        group.join("Synthetic Look.json"),
    ];
    let done = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        done["inspect"]["presets"]["import"].is_null()
            && imported.iter().all(|path| path.is_file()),
        "Import writes the template named .json and the PWL preset",
    )?;
    client.execute("library.undo", json!({}))?;
    check(
        imported.iter().all(|path| !path.exists()),
        "undo removes them",
    )?;

    // A failure is seen: the problem banner, until the next action works.
    let notes = pack.join("notes.json");
    check(
        client
            .execute(
                "develop.preset.import",
                json!({ "path": notes.to_str().ok_or("not UTF-8")? }),
            )
            .is_err(),
        "JSON that is not a preset cannot be imported",
    )?;
    let banner = client.screenshot("03-problem-banner")?;
    check(
        banner["inspect"]["problem"]
            .as_str()
            .is_some_and(|problem| problem.contains("notes.json")),
        &format!(
            "the problem banner says why ({})",
            banner["inspect"]["problem"]
        ),
    )?;
    client.check_labelled("the problem banner")?;
    client.execute("develop.preset.list", json!({}))?;
    let cleared = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        cleared["inspect"]["problem"].is_null(),
        "the next preset action that works puts the banner away",
    )?;
    Ok(())
}

/// The Help menu (#255): the User Guide and Keyboard Shortcuts (recorded,
/// not opened: `PHOTO_WORKFLOW_NO_OPEN`), and Command Line Tool…, whose
/// Install links pwl into this step's own folder, never ~/.local/bin.
fn help_menu(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    let _ = fs::remove_dir_all(dir);
    let bin = dir.join("bin");
    client.execute("help.user_guide", json!({}))?;
    let guide = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let opened = guide["inspect"]["help"]["last_opened"].clone();
    check(
        opened.as_str().is_some_and(|path| {
            path.ends_with("user-guide.md") || path.ends_with("user-guide.html")
        }),
        &format!("Help opens the User Guide ({opened})"),
    )?;
    client.execute("help.shortcuts", json!({}))?;
    client.execute(
        "help.cli",
        json!({ "dir": bin.to_str().ok_or("the help folder is not UTF-8")? }),
    )?;
    let dialog = client.screenshot("03-help-command-line-tool")?;
    let help = &dialog["inspect"]["help"];
    eprintln!("help: pwl {} link {}", help["pwl"], help["cli"]["link"]);
    check(
        help["cli"]["open"] == true,
        "the Command Line Tool dialog is open",
    )?;
    client.check_labelled("the Command Line Tool dialog")?;
    if let Some(pwl) = help["pwl"].as_str() {
        client.call("ui.click", json!({ "id": "help.cli.install" }))?;
        let installed = client.screenshot("03-help-installed")?;
        check(
            fs::read_link(bin.join("pwl")).is_ok_and(|target| target == Path::new(pwl))
                && installed["inspect"]["help"]["cli"]["failed"] == false,
            "Install links pwl into the chosen folder",
        )?;
    } else {
        eprintln!("help: this build has no pwl beside the app (--no-build?); Install not tried");
    }
    client.call("ui.click", json!({ "id": "help.cli.close" }))?;
    let closed = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        closed["inspect"]["help"]["cli"]["open"] == false,
        "Close puts the dialog away",
    )?;
    Ok(())
}

fn lut(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let only_final = |before: &Value, after: &Value| {
        let (before, after) = (runs(before), runs(after));
        before[..3] == after[..3] && after[3] > before[3]
    };
    fs::create_dir_all(dir)?;
    let cube = dir.join("Channel Swap.cube");
    fs::write(&cube, channel_swap_cube(17))?;

    // The section starts collapsed; it sits below Black & White.
    client.execute(
        "develop.section",
        json!({ "section": "lut", "expanded": true }),
    )?;
    show_panel_row(client, "slider.color.saturation")?;
    let before = client.screenshot("03-lut-before")?;
    check(
        before["inspect"]["lut"].is_null(),
        "the photo starts without a LUT",
    )?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;

    client.execute(
        "develop.lut.import",
        json!({ "path": cube.to_str().ok_or("the LUT path is not UTF-8")? }),
    )?;
    show_panel_row(client, "slider.lut.strength")?;
    let swap = client.screenshot("03-lut-swap")?;
    let inspect = &swap["inspect"];
    eprintln!("lut: {} in {}", inspect["lut"], inspect["luts"]);
    check(
        inspect["lut"]["name"] == "Channel Swap"
            && inspect["lut"]["strength"].as_f64() == Some(100.0)
            && inspect["lut"]["input"] == "display"
            && inspect["lut"]["missing"] == false,
        "the import applies the LUT at full strength on display values",
    )?;
    check(
        inspect["luts"]
            .as_array()
            .is_some_and(|luts| luts.iter().any(|lut| lut["id"] == inspect["lut"]["id"])),
        "the LUT is listed in the catalog's library",
    )?;
    check(
        inspect["history"]["undo"] == "Undo LUT: Channel Swap",
        "the import is one step",
    )?;
    eprintln!("lut: stage runs {:?} -> {:?}", runs(&before), runs(&swap));
    check(
        only_final(&before, &swap),
        "a LUT re-runs the final pass and nothing before it",
    )?;
    let swapped = export_once(client, &dir.join("swap"), EDGE)?;
    let (plain_image, swapped_image) = (
        image::load_from_memory(&plain)?.to_rgb8(),
        image::load_from_memory(&swapped)?.to_rgb8(),
    );
    check(
        plain_image.dimensions() == swapped_image.dimensions(),
        "the LUT keeps the export's size",
    )?;
    let mut errors: Vec<u8> = plain_image
        .pixels()
        .zip(swapped_image.pixels())
        .flat_map(|(plain, swapped)| {
            let [r, g, b] = plain.0;
            [b, r, g]
                .into_iter()
                .zip(swapped.0)
                .map(|(want, have)| want.abs_diff(have))
        })
        .collect();
    errors.sort_unstable();
    let mean = errors.iter().map(|&error| f64::from(error)).sum::<f64>() / errors.len() as f64;
    let p99 = errors[errors.len() * 99 / 100];
    eprintln!("lut: swap vs the analytic swap of the plain export: mean {mean:.2}, p99 {p99}");
    check(
        mean <= 2.0 && p99 <= 12,
        &format!("the export is the analytic channel swap (mean {mean:.2}, p99 {p99})"),
    )?;

    client.execute("develop.lut.set", json!({ "strength": 0 }))?;
    let zero = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        zero["inspect"]["history"]["undo"] == "Undo Strength",
        "strength is one step",
    )?;
    check(
        export_once(client, &dir.join("zero"), EDGE)? == plain,
        "strength 0 exports the plain photo's bytes",
    )?;
    client.execute("develop.lut.set", json!({ "strength": 50 }))?;
    client.screenshot("03-lut-half")?;
    let half = export_once(client, &dir.join("half"), EDGE)?;
    check(
        half != plain && half != swapped,
        "50 % is between the photo and the LUT",
    )?;
    client.execute("develop.lut.set", json!({ "input": "f_log2" }))?;
    let flog2 = client.screenshot("03-lut-flog2")?;
    check(
        flog2["inspect"]["lut"]["input"] == "f_log2" && only_final(&swap, &flog2),
        "the F-Log2 input re-runs only the final pass",
    )?;

    for _ in 0..4 {
        client.execute("edit.undo", json!({}))?;
    }
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["lut"].is_null()
            && undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to no LUT",
    )?;
    check(
        export_once(client, &dir.join("undone"), EDGE)? == plain,
        "after undo the export is the plain photo's bytes",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "lut", "expanded": false }),
    )?;
    eprintln!("lut: imported, swap, 0 %, 50 %, F-Log2, undone");
    Ok(())
}

/// The Tone Curve (#248): a point curve set by command, a region of the
/// parametric curve dragged on the plot and the target adjustment tool
/// dragged on the photo are one step each and re-run only the final pass;
/// the S curve adds contrast to the export; reset all, the export is the
/// plain photo's bytes, and undo returns to the photo's settings. Its own
/// export folders under `dir`; the section is collapsed again after.
fn tone_curve(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    const EDGE: &str = "512";
    const PLOT: &str = "develop.tone_curve.plot";
    let runs = |shot: &Value| {
        let runs = &shot["inspect"]["render"]["stage_runs"];
        [
            &runs["source"],
            &runs["linear"],
            &runs["spatial"],
            &runs["final"],
        ]
        .map(|value| value.as_u64())
    };
    let only_final = |before: &Value, after: &Value| {
        let (before, after) = (runs(before), runs(after));
        before[..3] == after[..3] && after[3] > before[3]
    };
    let spread = |jpeg: &[u8]| -> Result<f64, Box<dyn Error>> {
        let luma = image::load_from_memory(jpeg)?.to_luma8().into_raw();
        let count = luma.len() as f64;
        let mean = luma.iter().map(|&v| f64::from(v)).sum::<f64>() / count;
        let variance = luma
            .iter()
            .map(|&v| (f64::from(v) - mean).powi(2))
            .sum::<f64>()
            / count;
        Ok(variance.sqrt())
    };
    let curve = |shot: &Value| shot["inspect"]["tone_curve"].clone();

    // The section starts collapsed, last in the panel.
    client.execute(
        "develop.section",
        json!({ "section": "tone_curve", "expanded": true }),
    )?;
    client.execute("develop.tone_curve.channel", json!({ "channel": "rgb" }))?;
    show_panel_row(client, PLOT)?;
    let before = client.screenshot("03-tone-curve-before")?;
    check(
        curve(&before)["edited"] == json!([]) && curve(&before)["channel"] == "rgb",
        "the photo starts with a straight curve",
    )?;
    let plain = export_once(client, &dir.join("plain"), EDGE)?;

    // An S curve on RGB by command.
    client.execute(
        "develop.tone_curve.points",
        json!({ "channel": "rgb", "points": "0:0,64:48,192:208,255:255" }),
    )?;
    let s_curve = client.screenshot("03-tone-curve-s")?;
    check(
        s_curve["inspect"]["history"]["undo"] == "Undo Tone Curve RGB"
            && curve(&s_curve)["points"]["rgb"]
                == json!([[0.0, 0.0], [64.0, 48.0], [192.0, 208.0], [255.0, 255.0]]),
        "the points are one step",
    )?;
    eprintln!(
        "tone curve: stage runs {:?} -> {:?}",
        runs(&before),
        runs(&s_curve)
    );
    check(
        only_final(&before, &s_curve),
        "a curve re-runs the final pass and nothing before it",
    )?;
    let contrasty = export_once(client, &dir.join("s-curve"), EDGE)?;
    let (flat, steep) = (spread(&plain)?, spread(&contrasty)?);
    eprintln!("tone curve: luma spread {flat:.1} -> {steep:.1} with the S curve");
    check(
        steep > flat + 1.0,
        "the S curve adds contrast to the export",
    )?;

    // The parametric curve: a drag up on the plot over the darks.
    client.execute(
        "develop.tone_curve.channel",
        json!({ "channel": "parametric" }),
    )?;
    show_panel_row(client, PLOT)?;
    client.call(
        "ui.drag",
        json!({ "id": PLOT, "x": 0.35, "y": 0.6, "dx": 0, "dy": -30 }),
    )?;
    let region = client.screenshot("03-tone-curve-parametric")?;
    check(
        region["inspect"]["controls"]["tone_curve.darks"].as_f64() > Some(0.0)
            && region["inspect"]["history"]["undo"] == "Undo Curve Darks",
        "a drag on the plot raises Darks as one step",
    )?;
    check(
        only_final(&s_curve, &region),
        "a region re-runs only the final pass",
    )?;

    // The target adjustment tool, on the RGB curve: a drag up on the photo.
    client.execute("develop.tone_curve.channel", json!({ "channel": "rgb" }))?;
    client.execute("develop.tone_curve.target", json!({ "armed": true }))?;
    client.call(
        "ui.drag",
        json!({ "id": "develop.viewport", "dx": 0, "dy": -40 }),
    )?;
    let target = client.screenshot("03-tone-curve-target")?;
    check(
        curve(&target)["targeting"] == true
            && target["inspect"]["history"]["undo"] == "Undo Tone Curve RGB"
            && curve(&target)["points"]["rgb"] != curve(&s_curve)["points"]["rgb"],
        "a drag on the photo moves the RGB curve as one step",
    )?;
    client.execute("develop.tone_curve.target_cancel", json!({}))?;

    // Reset: the identity curve exports the plain photo's bytes.
    client.execute("develop.tone_curve.reset", json!({}))?;
    let reset = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        curve(&reset)["edited"] == json!([])
            && reset["inspect"]["history"]["undo"] == "Undo Reset Tone Curve",
        "reset is one step",
    )?;
    check(
        export_once(client, &dir.join("reset"), EDGE)? == plain,
        "reset, the export is the plain photo's bytes",
    )?;
    for _ in 0..4 {
        client.execute("edit.undo", json!({}))?;
    }
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        curve(&undone)["edited"] == json!([])
            && undone["inspect"]["controls"] == before["inspect"]["controls"],
        "undo returns to the photo's settings",
    )?;
    client.execute(
        "develop.tone_curve.channel",
        json!({ "channel": "parametric" }),
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "tone_curve", "expanded": false }),
    )?;
    eprintln!("tone curve: S curve, darks, target, reset, undone");
    Ok(())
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

/// Photo ▸ Reset All Settings (#118): every control back to its default
/// as one undo step, and undo restores the edit.
fn reset_all(client: &mut Client) -> Result<(), Box<dyn Error>> {
    client.execute("develop.reset_all", json!({}))?;
    let reset = client.screenshot("03-reset-all")?;
    let inspect = &reset["inspect"];
    eprintln!("reset all: {}", inspect["history"]);
    check(
        all_default(&inspect["controls"]),
        "Reset All returns every control to its default",
    )?;
    check(
        inspect["history"]["undo"] == "Undo Reset All",
        "Reset All is one undo step",
    )?;
    check(
        inspect["render"]["status"] == "settled",
        "the reset photo renders",
    )?;
    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let controls = &undone["inspect"]["controls"];
    check(
        controls["light.exposure"].as_f64() == Some(EXPOSURE)
            && controls["light.contrast"].as_f64() == Some(CONTRAST),
        "undo restores the edits",
    )
}

/// Saves an edit (+0.5 EV, contrast +30) under process 2 for the last
/// photo in `folder` into the demo's new `catalog`, as an older version of
/// the app would have (#140); returns its file name. With three photos or
/// more, the middle one gets Texture 60 and Clarity 50 under process 7
/// (#172).
fn seed_outdated(folder: &Path, catalog: &Path) -> Result<String, Box<dyn Error>> {
    use catalog_sqlite::EditCatalog;
    use develop_settings::{ControlId, DevelopSettings, EditDocument, EditHistory, control};

    let mut photos: Vec<PathBuf> = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<_, _>>()?;
    photos.retain(|path| raw_loader::formats::is_raw_path(path));
    photos.sort();
    let path = photos.last().ok_or("the fixtures have no photo")?;
    let mut document = EditDocument::new(
        DevelopSettings {
            process_version: ProcessVersion::V2,
            ..DevelopSettings::default()
        },
        EditHistory::default(),
    );
    for (id, value) in [(ControlId::EXPOSURE, 0.5), (ControlId::CONTRAST, 30.0)] {
        let spec = control(id.as_str()).ok_or("no such control")?;
        document.preview(spec, value)?;
        document.commit_control(spec);
    }
    let mut edits = EditCatalog::open(catalog)?;
    let photo = edits.photo_for_source(path)?;
    edits.save(&photo, &document)?;
    // The middle photo has Texture and Clarity under process 7 (#172).
    if let [_, middle, _, ..] = photos.as_slice() {
        let mut document = EditDocument::new(
            DevelopSettings {
                process_version: ProcessVersion::V7,
                ..DevelopSettings::default()
            },
            EditHistory::default(),
        );
        for (id, value) in [(ControlId::TEXTURE, 60.0), (ControlId::CLARITY, 50.0)] {
            let spec = control(id.as_str()).ok_or("no such control")?;
            document.preview(spec, value)?;
            document.commit_control(spec);
        }
        let photo = edits.photo_for_source(middle)?;
        edits.save(&photo, &document)?;
        eprintln!("seeded {} at process 7", middle.display());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the fixture's name is not UTF-8")?;
    eprintln!("seeded {name} at process 2");
    Ok(name.to_string())
}

/// Presence's Detail before process 9 (#172): the photo with Texture and
/// Clarity under process 7 opens with Texture ▸ Threshold and Clarity ▸
/// Size greyed out beneath its live Texture and Clarity, the Update button
/// in Threshold's value column (`03-presence-process-7.png`); a Threshold
/// and Size stored under process 7 leave its export byte-identical, and
/// Update enables them and changes the export (the noise gate and Lee
/// signal). Undo returns to process 7.
fn presence_on_older_process(
    client: &mut Client,
    photos: u64,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    const THRESHOLD: &str = "detail.texture_threshold";
    const SIZE: &str = "detail.clarity_size";
    const BUTTON: &str = "develop.update_process";
    const PREVIEW_EDGE: &str = "1024";
    let latest = ProcessVersion::LATEST.number();
    let widgets = |client: &mut Client, id: &str| -> Result<Vec<Value>, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        Ok(found["widgets"]
            .as_array()
            .map(|widgets| {
                widgets
                    .iter()
                    .filter(|widget| widget["id"] == id)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default())
    };
    let enabled = |client: &mut Client, id: &str| -> Result<bool, Box<dyn Error>> {
        let found = widgets(client, &format!("slider.{id}"))?;
        let widget = found.first().ok_or_else(|| format!("no slider.{id}"))?;
        Ok(widget["enabled"] != false)
    };
    client.execute("view.grid", json!({}))?;
    let mut found = false;
    for index in 0..photos {
        client.execute("library.select", json!({ "index": index }))?;
        if client.call("ui.inspect", json!({}))?["process_version"] == 7 {
            found = true;
            break;
        }
    }
    check(found, "the Library reports the seeded photo's process 7")?;
    client.execute("library.open", json!({}))?;
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": true }),
    )?;
    show_panel_row(client, &format!("slider.{SIZE}"))?;
    let old = client.screenshot("03-presence-process-7")?;
    let controls = old["inspect"]["controls"].clone();
    check(
        old["inspect"]["process_version"] == 7
            && controls["detail.texture"].as_f64() == Some(60.0)
            && controls["detail.clarity"].as_f64() == Some(50.0),
        "the seeded Texture and Clarity show under process 7",
    )?;
    check(
        enabled(client, "detail.texture")?
            && enabled(client, "detail.clarity")?
            && !enabled(client, THRESHOLD)?
            && !enabled(client, SIZE)?,
        "process 7 greys out Threshold and Size, not Texture and Clarity",
    )?;
    let buttons = widgets(client, BUTTON)?;
    check(
        buttons.len() == 1 && buttons[0]["label"] == "Update to Current Process",
        &format!("one Update button: {buttons:?}"),
    )?;
    client.check_labelled("Presence's Detail on process 7")?;
    let plain = export_once(client, &dir.join("before"), PREVIEW_EDGE)?;
    client.execute("develop.set", json!({ THRESHOLD: 100.0, SIZE: 90.0 }))?;
    let stored = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        stored["inspect"]["controls"][THRESHOLD].as_f64() == Some(100.0),
        "Threshold is stored under process 7",
    )?;
    let ignored = export_once(client, &dir.join("stored"), PREVIEW_EDGE)?;
    check(
        ignored == plain,
        "process 7 ignores a stored Threshold and Size: the export is byte-identical",
    )?;
    client.execute("edit.undo", json!({}))?;

    client.call("ui.click", json!({ "id": BUTTON }))?;
    let updated = client.screenshot("03-presence-process-updated")?;
    check(
        updated["inspect"]["process_version"] == latest
            && updated["inspect"]["controls"] == controls,
        &format!("Update moves it to process {latest}, keeping Texture and Clarity"),
    )?;
    check(
        enabled(client, THRESHOLD)? && enabled(client, SIZE)?,
        &format!("process {latest} enables Threshold and Size"),
    )?;
    let current = export_once(client, &dir.join("updated"), PREVIEW_EDGE)?;
    check(
        current != plain,
        &format!("process {latest}'s Texture and Clarity change the export"),
    )?;
    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["process_version"] == 7,
        "undo returns to process 7",
    )?;
    client.execute(
        "develop.section",
        json!({ "section": "presence_detail", "expanded": false }),
    )?;
    eprintln!("presence on process 7: Threshold and Size disabled, ignored, then updated");
    Ok(())
}

/// Update to Current Process (#140): the photo edited under process 2 opens
/// with Sharpening greyed out and an Update button on its heading
/// (`03-process-old.png`); the button moves it to the latest process,
/// keeping the edits, as one undo step (`03-process-updated.png`). Undo
/// and redo move it back and forth.
fn update_process(client: &mut Client, photos: u64, name: &str) -> Result<(), Box<dyn Error>> {
    const AMOUNT: &str = "slider.detail.sharpen_amount";
    const BUTTON: &str = "develop.update_process";
    let latest = ProcessVersion::LATEST.number();
    client.execute("view.grid", json!({}))?;
    let mut found = false;
    for index in 0..photos {
        client.execute("library.select", json!({ "index": index }))?;
        let inspect = client.call("ui.inspect", json!({}))?;
        if inspect["process_version"] == 2 {
            found = true;
            break;
        }
    }
    check(found, "the Library reports the seeded photo's process 2")?;
    client.execute("library.open", json!({}))?;
    show_panel_row(client, AMOUNT)?;
    let old = client.screenshot("03-process-old")?;
    let inspect = &old["inspect"];
    check(
        inspect["file"]
            .as_str()
            .is_some_and(|file| file.ends_with(name)),
        &format!("{name} opens in Develop"),
    )?;
    check(
        inspect["process_version"] == 2 && inspect["latest_process"] == latest,
        &format!("Develop reports process 2 of {latest}"),
    )?;
    let widget = |client: &mut Client, id: &str| -> Result<Value, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": id }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == id).cloned())
            .ok_or_else(|| format!("no `{id}` in ui.widgets").into())
    };
    check(
        widget(client, AMOUNT)?["enabled"] == false,
        "process 2 greys out Sharpening",
    )?;
    let button = widget(client, BUTTON)?;
    check(
        button["role"] == "button" && button["label"] == "Update to Current Process",
        &format!("the Sharpening heading has an Update button: {button}"),
    )?;
    client.check_labelled("Develop on process 2")?;
    let controls = inspect["controls"].clone();
    check(
        controls["light.exposure"].as_f64() == Some(0.5)
            && controls["light.contrast"].as_f64() == Some(30.0),
        "the seeded edit shows",
    )?;

    client.call("ui.click", json!({ "id": BUTTON }))?;
    let updated = client.screenshot("03-process-updated")?;
    let inspect = &updated["inspect"];
    eprintln!("update process: {}", inspect["history"]);
    check(
        inspect["process_version"] == latest,
        &format!("Update moves the photo to process {latest}"),
    )?;
    check(
        inspect["controls"] == controls,
        "Update keeps every adjustment",
    )?;
    check(
        inspect["history"]["undo"] == "Undo Update Process",
        "Update is one undo step",
    )?;
    check(
        widget(client, AMOUNT)?["enabled"] != false,
        &format!("process {latest} enables Sharpening"),
    )?;
    check(
        client.call("ui.widgets", json!({ "contains": BUTTON }))?["widgets"]
            .as_array()
            .is_some_and(|widgets| widgets.iter().all(|widget| widget["id"] != BUTTON)),
        "the Update button goes away",
    )?;
    check(
        inspect["render"]["status"] == "settled",
        "the updated photo renders",
    )?;

    client.execute("edit.undo", json!({}))?;
    let undone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        undone["inspect"]["process_version"] == 2 && undone["inspect"]["controls"] == controls,
        "undo restores process 2",
    )?;
    client.execute("edit.redo", json!({}))?;
    let redone = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        redone["inspect"]["process_version"] == latest,
        &format!("redo moves it to process {latest} again"),
    )?;
    // The K10D's PEF has no lens profile (#92): process 7 changes nothing
    // in its framing, and the checkbox and its command are unavailable.
    let lens = &redone["inspect"]["lens"];
    eprintln!("lens: {name}: {lens}");
    if name.ends_with(".pef") {
        check(
            lens["has_profile"] == false
                && lens["applied"] == false
                && lens["available"] == false
                && redone["inspect"]["framing"]["lens_profile"] == false,
            &format!("process 7 corrects no lens profile on {name}: {lens}"),
        )?;
        check(
            client
                .execute("develop.lens.profile", json!({ "enabled": false }))
                .is_err(),
            "develop.lens.profile is unavailable without a profile",
        )?;
        let reason = lens["reason"].as_str().unwrap_or_default();
        // Lens starts collapsed (#204); the checkbox sits above Distortion.
        client.execute(
            "develop.section",
            json!({ "section": "lens", "expanded": true }),
        )?;
        show_panel_row(client, "slider.geometry.distortion")?;
        check(
            client.call("ui.widgets", json!({ "contains": "develop.lens.profile" }))?["widgets"]
                .as_array()
                .and_then(|widgets| {
                    widgets
                        .iter()
                        .find(|widget| widget["id"] == "develop.lens.profile")
                })
                .is_some_and(|widget| widget["enabled"] == false),
            &format!("the checkbox is disabled: {reason}"),
        )?;
        client.execute(
            "develop.section",
            json!({ "section": "lens", "expanded": false }),
        )?;
    }
    eprintln!("update process: {name} 2 -> {latest}, undone and redone");
    Ok(())
}

/// Whether every control reads its default: zero, or the neutral white
/// balance while As Shot shows the photo's own.
/// The controls whose default is not 0: process 6's sharpening (#127).
fn nonzero_default(id: &str) -> Option<f64> {
    match id {
        "detail.sharpen_amount" => Some(40.0),
        "detail.sharpen_radius" => Some(1.0),
        "detail.sharpen_detail" | "effects.grain_size" => Some(25.0),
        "detail.texture_threshold" | "detail.clarity_size" | "effects.grain_roughness" => {
            Some(50.0)
        }
        "lut.strength" | "lens.vignetting_roundness" => Some(100.0),
        "lens.vignetting_midpoint"
        | "effects.vignette_midpoint"
        | "effects.vignette_feather"
        | "color_grading.blending" => Some(50.0),
        "lens.defringe_purple_hue_min" => Some(250.0),
        "lens.defringe_purple_hue_max" => Some(320.0),
        "lens.defringe_green_hue_min" => Some(90.0),
        "lens.defringe_green_hue_max" => Some(150.0),
        _ => None,
    }
}

fn all_default(controls: &Value) -> bool {
    controls.as_object().is_some_and(|controls| {
        controls.iter().all(|(id, value)| {
            id.starts_with("white_balance.")
                || value.as_f64() == Some(nonzero_default(id).unwrap_or(0.0))
        })
    })
}

/// A two-finger drag over `viewport` at 100 % pans without zooming, the
/// image moving with the fingers (#119); while comparing, the linked pane
/// follows. Returns to Fit afterwards.
fn scroll_pans(
    client: &mut Client,
    viewport: &str,
    screenshot: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let views = |inspect: &Value| inspect["views"].as_array().cloned().unwrap_or_default();
    let center = |view: &Value| Some((view["center"][0].as_f64()?, view["center"][1].as_f64()?));
    client.execute("view.zoom", json!({ "preset": "full" }))?;
    let before = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let start = center(&views(&before["inspect"])[0]).ok_or("no view")?;
    // Fingers up and to the left: the image follows them, so the view
    // moves right and down over it.
    client.call(
        "ui.scroll",
        json!({ "id": viewport, "dx": -120, "dy": -80 }),
    )?;
    let after = match screenshot {
        Some(name) => client.screenshot(name)?,
        None => client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?,
    };
    let panes = views(&after["inspect"]);
    let end = center(&panes[0]).ok_or("no view")?;
    eprintln!("scrolled {viewport}: centre {start:.3?} -> {end:.3?}");
    check(panes[0]["zoom"] == 1.0, "scrolling never zooms")?;
    check(
        end.0 > start.0 && end.1 > start.1,
        "a two-finger drag pans with the fingers",
    )?;
    if after["inspect"]["mode"] == "compare" && after["inspect"]["compare"]["linked"] == true {
        let other = center(&panes[1]).ok_or("no candidate view")?;
        check(
            (other.0 - end.0).abs() < 1e-6 && (other.1 - end.1).abs() < 1e-6,
            "the linked pane pans with it",
        )?;
    }
    client.execute("view.zoom", json!({ "preset": "fit" }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(())
}

/// Settles after the "1:2" click and checks the view is at half size.
/// The filter bar through `library.filter` and its chips (#109): picks
/// only, then rejects too by clicking the chip, then clear; an index past
/// the grid is an error.
/// The title, keyword and city `info_edit` gives the first photo, which the
/// export then embeds.
const DEMO_TITLE: &str = "Control demo harbour";
const DEMO_KEYWORD: &str = "pwl-control-demo";
const DEMO_CITY: &str = "København";

/// `01-info.png` (#191): the grid's Info panel, shown and hidden again.
/// File ▸ Import Lightroom Catalog… (#185) on a synthetic catalog: the
/// dry run, a moved root, and Cancel, which writes nothing.
fn lightroom(client: &mut Client, dir: &Path) -> Result<(), Box<dyn Error>> {
    let fixture = lightroom_import::synthetic::create(dir)?;
    let catalog = fs::read(&fixture.catalog)?;
    let before = client.call("ui.inspect", json!({}))?;
    let photos = before["library"]["photos"].clone();
    let path = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path
            .to_str()
            .ok_or("the fixture path is not UTF-8")?
            .to_owned())
    };
    client.execute("lightroom.open", json!({ "path": path(&fixture.catalog)? }))?;
    let shot = client.screenshot("01-lightroom")?;
    let state = &shot["inspect"]["lightroom"];
    let count = |state: &Value, label: &str| {
        state["counts"][label]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    eprintln!(
        "lightroom: {} in the catalog, {} found, {} missing, {} virtual copies",
        count(state, "In the catalog"),
        count(state, "Found on disk"),
        count(state, "Missing"),
        count(state, "Virtual copies"),
    );
    check(
        state["dialog_open"] == true && state["has_report"] == true && state["busy"] == false,
        "the Lightroom dialog shows its dry-run report",
    )?;
    check(
        count(state, "Found on disk") == "3" && count(state, "Missing") == "2",
        "the dry run finds 3 photos by path and misses 2",
    )?;
    check(
        count(state, "Virtual copies") == "1" && count(state, "Other formats") == "1",
        "the dry run reports the virtual copy and the JPEG",
    )?;
    check(
        state["fields"]["Keywords"]["changes"] == "2",
        "the dry run counts the keywords it would import",
    )?;
    check(
        state["import_label"] == "Import 3 Photos",
        "the import button counts the photos",
    )?;
    client.check_labelled("the Lightroom import dialog")?;
    let inside = client.call("ui.widgets", json!({ "contains": "lightroom" }))?;
    let window = &shot["inspect"]["window"];
    let scale = number(&window["scale_factor"]).unwrap_or(1.0);
    let (width, height) = (
        number(&window["width"]).unwrap_or(0.0) / scale,
        number(&window["height"]).unwrap_or(0.0) / scale,
    );
    for widget in inside["widgets"].as_array().into_iter().flatten() {
        let rect = &widget["rect"];
        let (x, y) = (
            number(&rect["x"]).unwrap_or(-1.0),
            number(&rect["y"]).unwrap_or(-1.0),
        );
        let right = x + number(&rect["width"]).unwrap_or(0.0);
        let bottom = y + number(&rect["height"]).unwrap_or(0.0);
        check(
            x >= 0.0 && y >= 0.0 && right <= width + 0.5 && bottom <= height + 0.5,
            &format!("{} fits the {width:.0}x{height:.0} window", widget["id"]),
        )?;
    }

    let moved = state["roots"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|root| root["recorded"] == fixture.moved_root.as_str())
        .and_then(|root| root["index"].as_i64())
        .ok_or("the dry run lists the moved root")?;
    client.execute(
        "lightroom.remap",
        json!({ "index": moved, "path": path(&fixture.moved)? }),
    )?;
    let shot = client.screenshot("01-lightroom-remapped")?;
    let state = &shot["inspect"]["lightroom"];
    check(
        count(state, "Found on disk") == "4" && state["import_label"] == "Import 4 Photos",
        "choosing the moved root's folder matches one more photo",
    )?;
    let tree =
        |state: &Value, label: &str| state["tree"][label].as_str().unwrap_or_default().to_owned();
    eprintln!(
        "lightroom: {} keywords ({} unused), {} collections, {} smart",
        tree(state, "Keywords"),
        tree(state, "Unused keywords"),
        tree(state, "Collections"),
        tree(state, "Smart collections"),
    );
    check(
        tree(state, "Keywords") == "6"
            && tree(state, "Collections") == "4"
            && tree(state, "Smart collections") == "2",
        "the dry run counts Lightroom's keyword tree and collections",
    )?;
    client.execute("lightroom.unused", json!({ "include": true }))?;
    let with_unused = client.call("ui.inspect", json!({}))?;
    check(
        tree(&with_unused["lightroom"], "Keywords") == "8"
            && with_unused["lightroom"]["include_unused"] == true,
        "\"Also import unused keywords\" adds the 2 unused keywords",
    )?;
    client.execute("lightroom.unused", json!({ "include": false }))?;

    client.execute("lightroom.cancel", json!({}))?;
    let after = client.call("ui.inspect", json!({}))?;
    check(
        after["lightroom"]["dialog_open"] == false,
        "Cancel closes the dialog",
    )?;
    check(
        after["library"]["photos"] == photos,
        "Cancel adds no photos",
    )?;
    check(
        fs::read(&fixture.catalog)? == catalog,
        "the Lightroom catalog is unchanged",
    )?;

    // The backfill: no earlier import here, so nothing to apply.
    client.execute("lightroom.backfill", json!({}))?;
    let mut backfill = client.call("ui.inspect", json!({}))?;
    for _ in 0..100 {
        if backfill["lightroom"]["busy"] == false {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        backfill = client.call("ui.inspect", json!({}))?;
    }
    check(
        backfill["lightroom"]["backfill"] == true
            && backfill["lightroom"]["problem"]
                .as_str()
                .is_some_and(|problem| problem.starts_with("Nothing to apply")),
        "Apply Lightroom Collections and Keywords finds nothing to apply",
    )?;
    client.execute("lightroom.cancel", json!({}))?;
    Ok(())
}

fn info(client: &mut Client) -> Result<(), Box<dyn Error>> {
    client.execute("library.select", json!({ "index": 0 }))?;
    let hidden = client.call("ui.inspect", json!({}))?;
    let titles = |info: &Value| -> Vec<String> {
        info["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|section| section["title"].as_str().map(str::to_owned))
            .collect()
    };
    check(
        hidden["layout"]["info"] == false && hidden["info"]["shown"] == false,
        "the Info panel starts hidden",
    )?;
    check(
        !titles(&hidden["info"]).is_empty(),
        "ui.inspect reports the current photo's metadata while the panel is hidden",
    )?;
    let grid_width = |client: &mut Client| -> Result<f64, Box<dyn Error>> {
        let found = client.call("ui.widgets", json!({ "contains": "grid" }))?;
        found["widgets"]
            .as_array()
            .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "grid"))
            .and_then(|widget| number(&widget["rect"]["width"]))
            .ok_or_else(|| "no grid widget".into())
    };
    let full = grid_width(client)?;

    client.execute("view.info", json!({ "shown": true }))?;
    let shot = client.screenshot("01-info")?;
    let info = &shot["inspect"]["info"];
    let sections = titles(info);
    let photo = info["photo"].as_str().unwrap_or_default().to_lowercase();
    eprintln!("info for {photo}: {sections:?}");
    check(
        shot["inspect"]["layout"]["info"] == true && info["shown"] == true,
        "View ▸ Show Info shows the panel",
    )?;
    for title in ["Camera & Lens", "Exposure", "Capture", "File"] {
        check(
            sections.iter().any(|section| section == title),
            &format!("the Info panel has a {title} section"),
        )?;
    }
    if photo.ends_with(".raf") {
        let recipe = info["sections"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|section| section["title"] == "Fujifilm recipe");
        let film = recipe
            .and_then(|recipe| recipe["rows"].as_array())
            .and_then(|rows| rows.iter().find(|row| row["label"] == "Film simulation"))
            .and_then(|row| row["value"].as_str());
        eprintln!("film simulation: {film:?}");
        check(film.is_some(), "a RAF shows its Fujifilm recipe")?;
        check(
            info["details"]["fujifilm"].is_object(),
            "ui.inspect has the recipe as recorded",
        )?;
    }
    let found = client.call("ui.widgets", json!({ "contains": "info" }))?;
    let panel = found["widgets"]
        .as_array()
        .and_then(|widgets| widgets.iter().find(|widget| widget["id"] == "info"))
        .map(|widget| widget["rect"].clone())
        .ok_or("no info widget")?;
    let edge = |key: &str, size: &str| {
        number(&panel[key]).unwrap_or(f64::NAN) + number(&panel[size]).unwrap_or(f64::NAN)
    };
    let (window_width, window_height) = (
        number(&found["window"]["width"]).ok_or("no window width")?,
        number(&found["window"]["height"]).ok_or("no window height")?,
    );
    check(
        edge("x", "width") <= window_width + 1.0 && edge("y", "height") <= window_height + 1.0,
        &format!("the Info panel fits the window: {panel}"),
    )?;
    check(
        grid_width(client)? < full - 100.0,
        "the grid gives the Info panel its width",
    )?;
    client.check_labelled("the Info panel")?;
    info_edit(client, &photo)?;

    client.execute("view.info", json!({ "shown": false }))?;
    let back = client.call("ui.inspect", json!({}))?;
    check(
        back["layout"]["info"] == false,
        "View ▸ Show Info hides it again",
    )?;
    check(
        (grid_width(client)? - full).abs() < 1.0,
        "the grid takes its width back",
    )?;
    Ok(())
}

/// `01-info-edit.png` (#191, phase 2): Edit Metadata gives the first photo
/// a title, keywords and a city in the catalog; the search and keyword
/// filters find it, and clearing them shows every photo again.
fn info_edit(client: &mut Client, photo: &str) -> Result<(), Box<dyn Error>> {
    client.execute("info.edit", json!({ "on": true }))?;
    for (field, value) in [
        ("title", DEMO_TITLE),
        ("keywords", &format!("{DEMO_KEYWORD}, harbour")),
        ("city", DEMO_CITY),
    ] {
        client.execute("info.set", json!({ "field": field, "value": value }))?;
    }
    let shot = client.screenshot("01-info-edit")?;
    let edit = &shot["inspect"]["info"]["edit"];
    let value = |id: &str| -> String {
        edit["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|field| field["id"] == id)
            .and_then(|field| field["value"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    eprintln!("edited: {}", edit["fields"]);
    check(
        edit["open"] == true && edit["photos"] == 1,
        "Edit Metadata is open for the selected photo",
    )?;
    check(value("title") == DEMO_TITLE, "the title is stored")?;
    // Keywords are listed in name order (#228 step 2).
    let mut keywords: Vec<String> = value("keywords").split(", ").map(str::to_owned).collect();
    keywords.sort();
    check(
        keywords == ["harbour", DEMO_KEYWORD] && value("city") == DEMO_CITY,
        "the keywords and city are stored",
    )?;
    client.check_labelled("the Edit Metadata fields")?;
    let found = client.call("ui.widgets", json!({ "contains": "info.field" }))?;
    let window_height = number(&found["window"]["height"]).ok_or("no window height")?;
    let fields: Vec<&Value> = found["widgets"].as_array().into_iter().flatten().collect();
    check(
        fields.len() >= 10,
        "Edit Metadata has the descriptive fields",
    )?;
    let title = fields
        .iter()
        .find(|widget| widget["id"] == "info.field.title")
        .ok_or("no title field")?;
    check(
        number(&title["rect"]["y"]).unwrap_or(f64::NAN)
            + number(&title["rect"]["height"]).unwrap_or(f64::NAN)
            <= window_height,
        "the title field is inside the 13\" window",
    )?;

    let shown = |client: &mut Client, filter: Value| -> Result<u64, Box<dyn Error>> {
        client.execute("library.filter", filter)?;
        let inspect = client.call("ui.inspect", json!({}))?;
        Ok(inspect["library"]["shown"].as_u64().unwrap_or(0))
    };
    let title_words = DEMO_TITLE.to_lowercase();
    check(
        shown(client, json!({ "text": title_words }))? == 1,
        "searching the title finds the photo",
    )?;
    let stem = photo.rsplit_once('.').map_or(photo, |(stem, _)| stem);
    check(
        shown(client, json!({ "text": stem.to_uppercase() }))? >= 1,
        "searching the file name finds the photo",
    )?;
    check(
        shown(
            client,
            json!({ "text": "", "keyword": DEMO_KEYWORD.to_uppercase(), "on": true }),
        )? == 1,
        "the keyword filter finds the photo",
    )?;
    client.execute("library.filter", json!({ "clear": true }))?;
    client.execute("info.edit", json!({ "on": false }))?;
    Ok(())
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

fn filter(client: &mut Client, photos: u64) -> Result<(), Box<dyn Error>> {
    client.execute("library.filter", json!({ "flag": "pick", "on": true }))?;
    let picks = client.call("ui.inspect", json!({}))?;
    let library = &picks["library"];
    eprintln!(
        "filtered: {} shown, {}",
        library["shown"], library["filter"]
    );
    check(
        library["shown"] == 1 && library["filter"]["flags"] == json!(["pick"]),
        "the pick filter shows the picked photo only",
    )?;
    check(
        client
            .execute("library.select", json!({ "index": 1 }))
            .is_err_and(|error| error.to_string().contains("no photo at index 1")),
        "selecting past the filtered grid is an error",
    )?;
    if photos >= 2 {
        client.call("ui.click", json!({ "id": "filter.reject" }))?;
        let both = client.call("ui.inspect", json!({}))?;
        check(
            both["library"]["shown"] == 2
                && both["library"]["filter"]["flags"] == json!(["pick", "reject"]),
            "the Rejected chip runs library.filter too",
        )?;
    }
    client.execute("library.filter", json!({ "clear": true }))?;
    let cleared = client.call("ui.inspect", json!({}))?;
    check(
        cleared["library"]["shown"] == photos && cleared["library"]["filter"]["active"] == false,
        "clearing the filter shows every photo",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}

/// Collections (#228), in the grid: the Library sidebar shows CATALOG and
/// COLLECTIONS beside it, B puts the selected photo in the Quick
/// Collection (●) and takes it out again; New Collection… with the
/// selection makes "Book" the target collection; shown as the source, the
/// grid holds its photos only, and removing one (Delete) takes it out of
/// the collection, never off the disk, as one undo step.
/// `02-collections-sidebar.png`, `02-collection-source.png`.
fn collections(client: &mut Client, photos: u64, folder: &Path) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    let library = inspect(client)?;
    check(
        library["sidebar"]["shown"] == true
            && library["sidebar"]["sections"]["catalog"] == true
            && library["sidebar"]["sections"]["collections"] == true,
        "the Library sidebar shows CATALOG and COLLECTIONS",
    )?;
    check(
        library["source"]["kind"] == "folder",
        "the opened folder is the source",
    )?;
    check(
        library["target_collection"]["name"] == "Quick Collection",
        "the Quick Collection is the target",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.collection.toggle", json!({}))?;
    check(
        inspect(client)?["in_target"] == true,
        "B puts the photo in the Quick Collection",
    )?;
    client.execute("library.collection.toggle", json!({}))?;
    check(
        inspect(client)?["in_target"] == false,
        "B again takes it out",
    )?;

    let book = photos.min(2);
    if book == 2 {
        client.execute("library.select", json!({ "index": 1, "extend": true }))?;
    }
    client.execute(
        "library.collection.new",
        json!({ "name": "Book", "add": "selection", "target": true }),
    )?;
    let shot = client.screenshot("02-collections-sidebar")?;
    let library = &shot["inspect"]["library"];
    eprintln!(
        "sidebar {} px: {}",
        library["sidebar"]["width"],
        library["sidebar"]["rows"]
            .as_array()
            .map(|rows| rows
                .iter()
                .map(|row| format!("{} {}", row["name"], row["count"]))
                .collect::<Vec<_>>()
                .join(", "))
            .unwrap_or_default()
    );
    check(
        library["target_collection"]["name"] == "Book" && library["in_target"] == true,
        "New Collection… makes Book the target, with the selection in it",
    )?;
    let id = library["target_collection"]["id"].clone();
    client.execute("library.source", json!({ "kind": "collection", "id": id }))?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &shown["inspect"]["library"];
    check(
        library["source"]["kind"] == "collection"
            && library["source"]["name"] == "Book"
            && library["photos"] == book,
        &format!(
            "the grid shows Book's {book} photos ({})",
            library["source"]
        ),
    )?;
    client.screenshot("02-collection-source")?;
    client.check_labelled("the Library sidebar")?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.collection.remove", json!({}))?;
    check(
        inspect(client)?["photos"] == book - 1,
        "Delete takes the photo out of the collection",
    )?;
    client.execute("library.undo", json!({}))?;
    check(inspect(client)?["photos"] == book, "undo puts it back")?;
    client.execute("library.source", json!({ "kind": "all" }))?;
    let all = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        all["inspect"]["library"]["photos"] == photos,
        "All Photos shows every photo, none removed",
    )?;
    // Back to the folder for the steps that follow.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}

/// FOLDERS (#227 step 2): the opened folder under its volume; Add Folder
/// to Catalog… catalogues a folder with a subfolder in the background
/// without changing the source; its counts include the subfolder's;
/// Include Subfolders, Synchronize Folder, the volume as a source and the
/// header's label finding the row. The demo's own copies, never the
/// fixtures, are added.
fn folders(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    let catalogued = |library: &Value, name: &str| -> Option<Value> {
        library["folders"]["volumes"]
            .as_array()?
            .iter()
            .flat_map(|volume| volume["folders"].as_array().cloned().unwrap_or_default())
            .find(|folder| folder["name"] == name)
    };
    let row = |library: &Value, kind: &str, name: &str| -> Option<Value> {
        library["sidebar"]["rows"]
            .as_array()?
            .iter()
            .find(|row| row["kind"] == kind && row["name"] == name)
            .cloned()
    };
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!("timed out waiting for {what}: {}", library["folders"]).into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let idle = |library: &Value| library["scans"].as_array().is_some_and(Vec::is_empty);

    let library = inspect(client)?;
    let name = folder
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the folder has no name")?;
    let opened = row(&library, "folder", name);
    eprintln!(
        "FOLDERS: {} volume(s), tree read in {:.2} ms; {name}: {}",
        library["folders"]["volumes"].as_array().map_or(0, Vec::len),
        number(&library["folders"]["tree_ms"]).unwrap_or(f64::NAN),
        opened
            .as_ref()
            .map_or(Value::Null, |row| row["count"].clone()),
    );
    check(
        library["sidebar"]["sections"]["folders"] == true
            && opened.as_ref().is_some_and(|row| {
                row["current"] == true && row["count"].as_str() == Some(photos.to_string().as_str())
            }),
        "FOLDERS lists the opened folder with its photos, under its volume",
    )?;
    check(
        library["sidebar"]["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().all(|row| row["key"] != "folder")),
        "CATALOG no longer lists the folder opened last",
    )?;

    // A trip with a day in a subfolder: the demo's own links to the
    // fixtures.
    let mut originals: Vec<PathBuf> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .collect();
    originals.sort();
    let trip = dir.join("folders").join("Trip");
    let day = trip.join("Day 2");
    fs::create_dir_all(&day)?;
    for (original, into) in originals.iter().zip([&trip, &day]) {
        let to = into.join(original.file_name().ok_or("no file name")?);
        if fs::hard_link(original, &to).is_err() {
            fs::copy(original, &to)?;
        }
    }
    let expected = originals.len().min(2) as u64;
    let trip_path = trip.canonicalize()?;
    let trip_text = trip_path.to_str().ok_or("the trip is not UTF-8")?;
    client.execute("library.folder.add", json!({ "path": trip_text }))?;
    let (library, took) = wait(client, "Trip in FOLDERS", &|library| {
        catalogued(library, "Trip").is_some_and(|trip| trip["photos"] == expected) && idle(library)
    })?;
    eprintln!("Add Folder to Catalog…: Trip's {expected} photos catalogued in {took} ms");
    check(
        library["source"]["kind"] == "folder" && library["photos"] == photos,
        "Add Folder to Catalog… leaves the source",
    )?;

    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": trip_text }),
    )?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &shown["inspect"]["library"];
    check(
        library["source"]["kind"] == "folder"
            && library["source"]["subfolders"] == true
            && library["photos"] == expected,
        &format!("Trip shows Day 2's photo too ({})", library["source"]),
    )?;
    if expected == 2 {
        let day_row = row(library, "folder", "Day 2");
        check(
            day_row.is_some_and(|row| row["count"] == "1"),
            "Day 2 is listed inside Trip with its photo",
        )?;
        client.execute("library.source", json!({ "subfolders": false }))?;
        let own = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        check(
            own["inspect"]["library"]["photos"] == 1
                && own["inspect"]["library"]["source"]["subfolders"] == false,
            "without Include Subfolders, Trip shows its own photo",
        )?;
        client.execute("library.source", json!({ "subfolders": true }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    }
    client.execute("library.sidebar", json!({ "reveal": true }))?;
    let shot = client.screenshot("02-folders-sidebar")?;
    client.check_labelled("FOLDERS")?;
    check(
        row(&shot["inspect"]["library"], "folder", "Trip")
            .is_some_and(|row| row["current"] == true),
        "the header's label finds Trip's row",
    )?;

    // Synchronize Folder walks Trip again in the background.
    client.execute("library.folder.sync", json!({}))?;
    let (_, took) = wait(client, "the synchronisation", &|library| idle(library))?;
    eprintln!("Synchronize Folder: Trip walked in {took} ms");

    // The volume shows every photo on it, from the catalog.
    let volume = shot["inspect"]["library"]["folders"]["volumes"]
        .as_array()
        .and_then(|volumes| {
            volumes.iter().find(|volume| {
                volume["folders"]
                    .as_array()
                    .is_some_and(|folders| folders.iter().any(|folder| folder["name"] == "Trip"))
            })
        })
        .map(|volume| volume["id"].clone())
        .ok_or("Trip's volume is not listed")?;
    client.execute("library.source", json!({ "kind": "volume", "id": volume }))?;
    let on_volume = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        on_volume["inspect"]["library"]["source"]["kind"] == "volume"
            && on_volume["inspect"]["library"]["photos"].as_u64() >= Some(photos + expected),
        "the volume shows the photos of its catalogued folders",
    )?;

    // Back to the folder for the steps that follow.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}

/// The keyword tree (#228 step 2), in the grid: Add Keywords… (Cmd-K)
/// opens and cancels; a typed `>` path and a pasted `|` path build
/// Places › Denmark › Copenhagen (and Aarhus) in the sidebar's KEYWORDS,
/// whose counts include the levels below and whose checkboxes show the
/// selection's; Denmark as the source shows the photos of both; a rename
/// is one undo step; the photo exports with each Keywords choice (step 3)
/// into this step's own folders under `dir`; then every step is undone,
/// leaving step 1's keywords. `02-keywords-add.png`,
/// `02-keywords-denmark.png`.
fn keywords(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    fn find(level: &Value, name: &str) -> Option<Value> {
        level.as_array()?.iter().find_map(|keyword| {
            (keyword["name"] == name)
                .then(|| keyword.clone())
                .or_else(|| find(&keyword["children"], name))
        })
    }
    let keyword = |client: &mut Client, name: &str| -> Result<Value, Box<dyn Error>> {
        let library = inspect(client)?;
        find(&library["keywords"]["tree"], name).ok_or_else(|| format!("no keyword {name}").into())
    };
    let library = inspect(client)?;
    check(
        library["sidebar"]["sections"]["keywords"] == true,
        "the Library sidebar shows KEYWORDS",
    )?;
    let before = library["keywords"]["count"].as_u64().unwrap_or(0);

    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("library.keyword.assign", json!({}))?;
    let shot = client.screenshot("02-keywords-add")?;
    check(
        shot["inspect"]["library"]["keywords"]["dialog"]["kind"] == "add",
        "Cmd-K opens Add Keywords…",
    )?;
    client.check_labelled("Add Keywords…")?;
    client.call("ui.click", json!({ "id": "keyword.dialog.cancel" }))?;
    check(
        inspect(client)?["keywords"]["dialog"].is_null(),
        "Cancel closes it",
    )?;

    let mut steps = 0;
    client.execute(
        "library.keyword.assign",
        json!({ "keywords": "Places > Denmark > Copenhagen" }),
    )?;
    steps += 1;
    let with_two = photos >= 2;
    if with_two {
        client.execute("library.select", json!({ "index": 1 }))?;
        client.execute(
            "library.keyword.assign",
            json!({ "keywords": "Places|Denmark|Aarhus" }),
        )?;
        steps += 1;
        client.execute("library.select", json!({ "index": 0 }))?;
    }
    let tagged = photos.min(2);
    let places = keyword(client, "Places")?;
    let denmark = keyword(client, "Denmark")?;
    let copenhagen = keyword(client, "Copenhagen")?;
    eprintln!("keywords: {places}");
    check(
        copenhagen["path"] == "Places › Denmark › Copenhagen",
        "a typed `>` path makes every level",
    )?;
    check(
        places["photos"] == tagged && denmark["photos"] == tagged && copenhagen["photos"] == 1,
        "counts include the levels below, each photo once",
    )?;
    check(
        copenhagen["selected"] == 1 && denmark["selected"] == 1,
        "the checkboxes show the selected photo's keywords",
    )?;
    if with_two {
        check(
            keyword(client, "Aarhus")?["path"] == "Places › Denmark › Aarhus",
            "a pasted `|` path is a path too",
        )?;
    }
    let rows = inspect(client)?["sidebar"]["rows"].clone();
    check(
        rows.as_array()
            .into_iter()
            .flatten()
            .any(|row| row["kind"] == "keyword" && row["name"] == "Copenhagen"),
        "the new levels open, so Copenhagen shows in the sidebar",
    )?;

    client.execute(
        "library.source",
        json!({ "kind": "keyword", "id": denmark["id"] }),
    )?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let library = &shown["inspect"]["library"];
    check(
        library["source"]["kind"] == "keyword"
            && library["source"]["name"] == "Denmark"
            && library["photos"] == tagged,
        &format!(
            "Denmark shows the photos of the keywords below it ({})",
            library["source"]
        ),
    )?;
    client.screenshot("02-keywords-denmark")?;
    client.check_labelled("the KEYWORDS section")?;

    client.execute(
        "library.keyword.edit",
        json!({ "keyword": copenhagen["id"], "name": "København" }),
    )?;
    check(
        keyword(client, "København")?["path"] == "Places › Denmark › København",
        "Rename renames it",
    )?;
    client.execute("library.undo", json!({}))?;
    check(
        keyword(client, "Copenhagen").is_ok(),
        "one undo step renames it back",
    )?;
    steps += keyword_export(client, &denmark, &copenhagen, dir)?;

    for _ in 0..steps {
        client.execute("library.undo", json!({}))?;
    }
    let library = inspect(client)?;
    check(
        library["keywords"]["count"].as_u64().unwrap_or(0) == before,
        "undone, the tree is as it was",
    )?;
    check(
        library["source"]["kind"] == "all",
        "with Denmark gone, All Photos shows",
    )?;
    // Back to the folder for the steps that follow.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}

/// Export with the keyword hierarchy (#228 step 3): Denmark left out of
/// exports and København a synonym of Copenhagen, the selected photo is
/// exported with leaves only and then with hierarchy (the default, so the
/// remembered choice is as before), each into a fresh folder of this
/// step's under `dir`, and read back. Other steps' keywords on the photo
/// may be there too, so only these keywords are checked. Returns the
/// undo steps it added.
fn keyword_export(
    client: &mut Client,
    denmark: &Value,
    copenhagen: &Value,
    dir: &Path,
) -> Result<usize, Box<dyn Error>> {
    // Copenhagen's photo alone, whatever else Denmark holds.
    client.execute(
        "library.source",
        json!({ "kind": "keyword", "id": copenhagen["id"] }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute(
        "library.keyword.edit",
        json!({ "keyword": denmark["id"], "export": false }),
    )?;
    client.execute(
        "library.keyword.edit",
        json!({ "keyword": copenhagen["id"], "synonyms": "København" }),
    )?;
    // The flat keywords and the paths of the exported JPEG.
    type Written = (Vec<String>, Vec<String>);
    let mut exported = |choice: &str| -> Result<Written, Box<dyn Error>> {
        let folder = dir.join(format!("keywords-export-{choice}"));
        let _ = fs::remove_dir_all(&folder);
        let bytes = export_with(
            client,
            &folder,
            json!({ "size": "256", "metadata": true, "keywords": choice }),
        )?;
        let inspect = client.call("ui.inspect", json!({}))?;
        check(
            inspect["export"]["keywords"] == choice,
            &format!("the dialog keeps the {choice} choice"),
        )?;
        let embedded = raw_loader::read_jpeg_metadata(&bytes).embedded;
        Ok((embedded.keywords, embedded.hierarchical_keywords))
    };
    let has = |list: &[String], name: &str| list.iter().any(|item| item == name);
    let (leaves, leaf_paths) = exported("leaves")?;
    eprintln!("keywords, leaves only: {leaves:?} {leaf_paths:?}");
    check(
        has(&leaves, "Copenhagen")
            && !["Places", "Denmark", "København"]
                .iter()
                .any(|name| has(&leaves, name))
            && leaf_paths.is_empty(),
        "leaves only writes Copenhagen alone and no paths",
    )?;
    let (subjects, paths) = exported("hierarchy")?;
    eprintln!("keywords, with hierarchy: {subjects:?} {paths:?}");
    check(
        ["Copenhagen", "Places", "København"]
            .iter()
            .all(|name| has(&subjects, name))
            && !has(&subjects, "Denmark"),
        "with hierarchy writes Copenhagen, Places and its synonym, not Denmark",
    )?;
    check(
        has(&paths, "Places") && !paths.iter().any(|path| path.contains("Denmark")),
        "the path is cut at the excluded Denmark",
    )?;
    client.execute(
        "library.source",
        json!({ "kind": "keyword", "id": denmark["id"] }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    Ok(2)
}

/// Smart collections (#228 step 5): one made by command, of this step's
/// own rules (five stars in the opened folder), shows in COLLECTIONS with
/// its gear and a count that follows a rating; Edit Rules… opens the
/// editor with its live count; a rules change is one undo step. The
/// rating and the collection are undone and deleted again, so later
/// steps see the catalog as before.
fn smart_collections(client: &mut Client, folder: &Path) -> Result<(), Box<dyn Error>> {
    let inspect = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(client.call("ui.inspect", json!({}))?["library"].clone())
    };
    let row = |library: &Value, key: &str| -> Value {
        library["sidebar"]["rows"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["key"] == key).cloned())
            .unwrap_or(Value::Null)
    };
    // The sidebar's count once the counter has caught up.
    let counted = |client: &mut Client, key: &str, what: &str| -> Result<u64, Box<dyn Error>> {
        let started = Instant::now();
        loop {
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
            let library = inspect(client)?;
            if let Some(count) = row(&library, key)["count"]
                .as_str()
                .and_then(|count| count.replace([',', '.', ' '], "").parse().ok())
            {
                return Ok(count);
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!("timed out waiting for {what}").into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let path = folder.to_str().ok_or("the folder is not UTF-8")?;
    let rules = |stars: u64| {
        json!({ "match": "all", "rules": [
            { "field": "folder", "op": "in", "value": path },
            { "field": "rating", "op": "gte", "value": stars },
        ] })
    };

    client.execute(
        "library.collection.new",
        json!({ "name": "Demo Five Stars", "kind": "smart", "rules": rules(5) }),
    )?;
    let library = inspect(client)?;
    let id = library["collections"]
        .as_array()
        .and_then(|list| list.iter().find(|item| item["name"] == "Demo Five Stars"))
        .map(|item| item["id"].clone())
        .ok_or("no smart collection Demo Five Stars")?;
    let key = format!("collection.{id}");
    check(
        row(&library, &key)["kind"] == "smart",
        "the smart collection shows in COLLECTIONS",
    )?;
    let before = counted(client, &key, "the smart collection's count")?;

    // Five stars on the first photo: the count follows.
    client.execute("library.select", json!({ "index": 0 }))?;
    let stars = inspect(client)?["culling"]["rating"].as_u64().unwrap_or(0);
    client.execute("cull.rate", json!({ "stars": 5 }))?;
    let expected = before + u64::from(stars < 5);
    let started = Instant::now();
    while counted(client, &key, "the recount")? != expected {
        check(
            started.elapsed() < Duration::from_millis(SETTLE_TIMEOUT_MS),
            &format!("the count follows the rating to {expected}"),
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }
    client.screenshot("02-smart-sidebar")?;
    client.execute("library.undo", json!({}))?;
    check(
        inspect(client)?["culling"]["rating"] == stars,
        "undo puts the rating back",
    )?;

    // Edit Rules…: the editor, with its live count.
    client.execute("library.collection.rules", json!({ "collection": id }))?;
    let started = Instant::now();
    let shot = loop {
        let shot = client.screenshot("02-smart-editor")?;
        let editor = &shot["inspect"]["library"]["smart_editor"];
        check(
            editor["editing"] == id,
            "Edit Rules… opens the editor on its rules",
        )?;
        if editor["count"]
            .as_str()
            .is_some_and(|count| count.ends_with("match"))
        {
            break shot;
        }
        check(
            started.elapsed() < Duration::from_millis(SETTLE_TIMEOUT_MS),
            "the editor counts its rules",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    };
    eprintln!(
        "smart editor: {} ({} ms)",
        shot["inspect"]["library"]["smart_editor"]["count"],
        shot["inspect"]["library"]["smart_editor"]["count_ms"]
    );
    client.check_labelled("the smart collection editor")?;
    client.call("ui.click", json!({ "id": "smart.dialog.cancel" }))?;
    check(
        inspect(client)?["smart_editor"].is_null(),
        "Cancel closes the editor",
    )?;

    // A rules change is one undo step.
    client.execute(
        "library.collection.rules",
        json!({ "collection": id, "rules": rules(0) }),
    )?;
    let all = counted(client, &key, "the new rules' count")?;
    check(all > 0, "every photo in the folder has at least no stars")?;
    client.execute("library.undo", json!({}))?;
    let started = Instant::now();
    while counted(client, &key, "the undone rules' count")? != before {
        check(
            started.elapsed() < Duration::from_millis(SETTLE_TIMEOUT_MS),
            "undo restores the rules",
        )?;
        std::thread::sleep(Duration::from_millis(100));
    }

    client.execute("library.collection.delete", json!({ "collection": id }))?;
    check(
        row(&inspect(client)?, &key).is_null(),
        "the smart collection is deleted again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
}

/// A disk image mounted under /Volumes standing in for Thomas's NAS share,
/// detached when dropped; a plain folder where `hdiutil` is not there.
struct Share {
    root: PathBuf,
    image: Option<PathBuf>,
}

impl Share {
    fn new(dir: &Path, bytes: u64) -> Result<Self, Box<dyn Error>> {
        let image = dir.join("relink-share.dmg");
        let _ = fs::remove_file(&image);
        let name = format!("pwl-share-{}", std::process::id());
        let megabytes = (bytes / 1_000_000 + 32).to_string();
        let created = Command::new("hdiutil")
            .args(["create", "-quiet", "-size"])
            .arg(format!("{megabytes}m"))
            .args(["-fs", "HFS+", "-volname", &name])
            .arg(&image)
            .stdin(Stdio::null())
            .status();
        if created.is_ok_and(|status| status.success()) {
            let attached = Command::new("hdiutil")
                .args(["attach", "-plist"])
                .arg(&image)
                .stdin(Stdio::null())
                .output()?;
            let plist = String::from_utf8_lossy(&attached.stdout);
            if let Some(mount) = plist
                .split("<string>")
                .filter_map(|part| part.split("</string>").next())
                .find(|text| text.starts_with("/Volumes/"))
            {
                return Ok(Self {
                    root: PathBuf::from(mount),
                    image: Some(image),
                });
            }
            let _ = fs::remove_file(&image);
        }
        let root = dir.join("relink-share");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        Ok(Self { root, image: None })
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        if let Some(image) = &self.image {
            let _ = Command::new("hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&self.root)
                .stdin(Stdio::null())
                .status();
            let _ = fs::remove_file(image);
        }
    }
}

/// Missing photos and relinking (#227 step 4), as Thomas works: a folder
/// is copied to the share (a disk image under /Volumes), the local copy
/// goes to the Trash, the next scans propose the move, and Review… and
/// Relink point the catalog at the share's copy with each photo's id and
/// culling. Undo and redo; then Remove from Catalog… takes the folders
/// out again, so later steps see the catalog as before.
///
/// Rome's photos are content-unique copies (a marker appended), so no
/// file an earlier step catalogued is their twin. One deliberate stray
/// copy sits in a catalogued Selects folder: the move still goes to the
/// share's Rome, and Selects is offered in Review…'s To list.
fn relink(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!(
                    "timed out waiting for {what}: {} {}",
                    library["relink"], library["move_candidates"]
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let idle = |library: &Value| library["scans"].as_array().is_some_and(Vec::is_empty);
    let text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };

    // The two smallest photos of the folder, made unique, in Pictures/Rome.
    let mut originals: Vec<(u64, PathBuf)> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.len(), path)))
        .collect();
    originals.sort();
    originals.truncate(2);
    let count = originals.len() as u64;
    let bytes = originals.iter().map(|(size, _)| size).sum();
    let pictures = dir.join("relink").join("Pictures");
    let _ = fs::remove_dir_all(dir.join("relink"));
    let rome = pictures.join("Rome");
    fs::create_dir_all(&rome)?;
    for (_, original) in &originals {
        let to = rome.join(original.file_name().ok_or("no file name")?);
        fs::copy(original, &to)?;
        fs::OpenOptions::new()
            .append(true)
            .open(&to)?
            .write_all(b"\0control-demo relink step\0")?;
    }
    // A stray copy of Rome's first photo, catalogued outside Pictures.
    let selects = dir.join("relink").join("Selects");
    fs::create_dir_all(&selects)?;
    let stray = originals[0].1.file_name().ok_or("no file name")?;
    fs::copy(rome.join(stray), selects.join(stray))?;
    let selects = text(&selects.canonicalize()?)?;
    let pictures = text(&pictures.canonicalize()?)?;
    let share = Share::new(dir, bytes)?;
    let archive = share.root.join("Archive");
    fs::create_dir_all(&archive)?;
    let archive_text = text(&archive.canonicalize()?)?;
    eprintln!(
        "relink: the share is {} ({})",
        share.root.display(),
        if share.image.is_some() {
            "a disk image"
        } else {
            "a folder"
        }
    );

    // All three catalogued; Rome's first photo picked.
    client.execute("library.folder.add", json!({ "path": archive_text }))?;
    client.execute("library.folder.add", json!({ "path": selects }))?;
    client.execute("library.open_folder", json!({ "path": pictures }))?;
    wait(client, "Pictures catalogued", &|library| {
        idle(library) && library["photos"] == count
    })?;
    client.execute("library.select", json!({ "index": 0 }))?;
    client.execute("cull.flag", json!({ "flag": "pick" }))?;

    // rsync to the share, the local copy to the Trash, then the scans.
    let copy = archive.join("Rome");
    fs::create_dir_all(&copy)?;
    for entry in fs::read_dir(&rome)? {
        let entry = entry?;
        fs::copy(entry.path(), copy.join(entry.file_name()))?;
    }
    let trash = dir.join("relink").join("Trash");
    fs::create_dir_all(&trash)?;
    fs::rename(&rome, trash.join("Rome"))?;
    client.execute("library.folder.sync", json!({ "folder": archive_text }))?;
    wait(client, "the share's scan", &|library| idle(library))?;
    client.execute("library.folder.sync", json!({ "folder": pictures }))?;
    let (library, took) = wait(client, "the detected move", &|library| {
        idle(library)
            && library["move_candidates"]
                .as_array()
                .is_some_and(|moves| moves.len() == 1)
    })?;
    eprintln!(
        "relink: {} missing, move detected {took} ms after the scan: {}",
        library["missing"], library["move_candidates"][0]
    );
    check(
        library["missing"] == count
            && library["move_candidates"][0]["photos"] == count
            && library["move_candidates"][0]["from"]
                .as_str()
                .is_some_and(|from| from.ends_with("Pictures ▸ Rome"))
            && library["move_candidates"][0]["to"]
                .as_str()
                .is_some_and(|to| to.ends_with("Archive ▸ Rome"))
            && library["move_candidates"][0]["alternatives"]
                .as_array()
                .is_some_and(|others| {
                    others.len() == 1
                        && others[0]["photos"] == 1
                        && others[0]["to_path"]
                            .as_str()
                            .is_some_and(|to| to.ends_with("relink/Selects"))
                }),
        "the scans propose Rome's move to the share, not to the stray copy, \
         without applying it",
    )?;
    client.screenshot("02-relink-banner")?;

    // Review…: the dry run, off the UI thread.
    client.execute("library.relink.review", json!({ "index": 0 }))?;
    let (library, _) = wait(client, "the plan", &|library| {
        library["relink"]["phase"] == "ready"
    })?;
    let plan = &library["relink"];
    eprintln!(
        "relink plan: {} found, {} by name, {} not found, {} merges in {} ms",
        plan["found"], plan["by_name"], plan["not_found"], plan["merges"], plan["plan_ms"]
    );
    check(
        plan["found"] == count
            && plan["confirm"] == count
            && plan["not_found"] == 0
            && plan["destinations"]
                .as_array()
                .is_some_and(|to| to.len() == 2),
        "the plan matches every photo on name, size, content and capture time, \
         and offers the stray copy's folder as another destination",
    )?;
    client.screenshot("02-relink-plan")?;
    client.check_labelled("the relink sheet")?;
    client.execute("library.relink.confirm", json!({}))?;
    let (library, took) = wait(client, "the relink", &|library| {
        library["relink"]["open"] == false && library["last_relink"]["relinked"] == count
    })?;
    eprintln!("relink: applied in {took} ms: {}", library["last_relink"]);
    check(
        library["missing"] == 0 && library["move_candidates"] == json!([]),
        "one click relinks Rome to the share",
    )?;
    let copy_text = text(&copy.canonicalize()?)?;
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": copy_text }),
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.execute("library.select", json!({ "index": 0 }))?;
    let library = client.call("ui.inspect", json!({}))?["library"].clone();
    check(
        library["photos"] == count && library["culling"]["flag"] == "pick",
        "the share's Rome holds the photos, the pick kept",
    )?;
    client.execute("library.undo", json!({}))?;
    wait(client, "the undo", &|library| library["missing"] == count)?;
    client.execute("library.redo", json!({}))?;
    wait(client, "the redo", &|library| library["missing"] == 0)?;

    // Remove from Catalog…, all three folders, so the later steps see the
    // catalog as it was.
    for path in [&archive_text, &selects, &pictures] {
        client.execute(
            "library.folder.remove",
            json!({ "folder": path, "confirm": true }),
        )?;
    }
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    drop(share);
    Ok(())
}

/// A photo for a card: its name and bytes.
type CardPhoto = (std::ffi::OsString, Vec<u8>);

/// The photos of the import steps' card (#305): the folder's three
/// smallest, then four more of the smallest and one more of each of the
/// others, each with its own name and capture time (minutes on), so the
/// sheet shows a day of five photos wrapping into a second row and days of
/// two. Every file gets `marker` and its own number appended, so none
/// has another's content or the folder's photo's (neither duplicate rule
/// takes it for one). Names and bytes, to be written to the card.
fn card_photos(folder: &Path, marker: &str) -> Result<Vec<CardPhoto>, Box<dyn Error>> {
    let mut originals: Vec<(u64, PathBuf)> = fs::read_dir(folder)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| raw_loader::formats::is_raw_path(path))
        .filter_map(|path| Some((fs::metadata(&path).ok()?.len(), path)))
        .collect();
    originals.sort();
    originals.truncate(3);
    let mut photos = Vec::new();
    for (index, (_, original)) in originals.iter().enumerate() {
        let name = original.file_name().ok_or("no file name")?;
        let bytes = fs::read(original)?;
        let more = if index == 0 { 4 } else { 1 };
        for copy in 0..=more {
            let mut bytes = if copy == 0 {
                bytes.clone()
            } else {
                retimed(&bytes, copy)
            };
            bytes.extend_from_slice(format!("{marker} {}", photos.len()).as_bytes());
            let name = if copy == 0 {
                name.to_owned()
            } else {
                let path = Path::new(name);
                let mut numbered = path.file_stem().ok_or("no stem")?.to_owned();
                numbered.push(format!("-{}", copy + 1));
                if let Some(extension) = path.extension() {
                    numbered.push(".");
                    numbered.push(extension);
                }
                numbered
            };
            photos.push((name, bytes));
        }
    }
    Ok(photos)
}

/// `bytes` with every copy of its first EXIF date and time
/// (`YYYY:MM:DD HH:MM:SS`, NUL-ended) moved `minutes` on within its hour,
/// so it stays the same day; unchanged if it has none.
fn retimed(bytes: &[u8], minutes: u8) -> Vec<u8> {
    let stamp = |at: &[u8]| {
        at.len() == 20
            && at[19] == 0
            && at
                .iter()
                .take(19)
                .enumerate()
                .all(|(index, byte)| match index {
                    4 | 7 => *byte == b':',
                    10 => *byte == b' ',
                    13 | 16 => *byte == b':',
                    _ => byte.is_ascii_digit(),
                })
    };
    let Some(found) = bytes.windows(20).position(stamp) else {
        return bytes.to_vec();
    };
    let old = bytes[found..found + 20].to_vec();
    let mut new = old.clone();
    let minute = (old[14] - b'0') * 10 + (old[15] - b'0');
    let minute = (minute + minutes) % 60;
    new[14] = b'0' + minute / 10;
    new[15] = b'0' + minute % 10;
    let mut out = bytes.to_vec();
    let mut at = 0;
    while let Some(next) = out[at..].windows(20).position(|window| window == old) {
        let start = at + next;
        out[start..start + 20].copy_from_slice(&new);
        at = start + 20;
    }
    out
}

/// File ▸ Import Photos… in Add mode (#305): a card-like folder (DCIM,
/// photos, a clip) is listed by day with thumbnails, the clip skipped; one
/// photo is unchecked and the rest are added where they are, shown as
/// CATALOG ▸ Previous Import; listed again, those are dimmed as already in
/// the catalog. Remove from Catalog… then takes the folder out again, so
/// later steps see the catalog as before. The photos are content-unique
/// copies (a marker appended), like the relink step's, and are never
/// changed by the import.
fn import(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(
                    format!("timed out waiting for {what}: {:#}", library["import"]).into(),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };

    // The folder's photos on a "card", a day of five among them.
    let originals = card_photos(folder, "photo-workflow import demo")?;
    let count = originals.len() as u64;
    check(count >= 2, "the folder has two photos to import")?;
    let _ = fs::remove_dir_all(dir.join("import"));
    let card = dir.join("import").join("CARD");
    let dcim = card.join("DCIM").join("100TEST");
    fs::create_dir_all(&dcim)?;
    let mut sources = Vec::new();
    for (name, bytes) in originals {
        let copy = dcim.join(name);
        fs::write(&copy, bytes)?;
        sources.push(copy);
    }
    fs::write(dcim.join("CLIP0001.MOV"), b"not really a clip")?;
    let card = card.canonicalize()?;
    let card_text = text(&card)?;
    let stamps = |paths: &[PathBuf]| -> Result<Vec<(u64, std::time::SystemTime)>, Box<dyn Error>> {
        paths
            .iter()
            .map(|path| {
                let metadata = fs::metadata(path)?;
                Ok((metadata.len(), metadata.modified()?))
            })
            .collect()
    };
    let before = stamps(&sources)?;

    // The sheet lists the card: every photo checked, the clip skipped.
    let started = Instant::now();
    client.execute("library.import.open", json!({ "path": card_text }))?;
    let (library, _) = wait(client, "the listing", &|library| {
        library["import"]["sheet"]["listing"] == false
            && library["import"]["sheet"]["read"] == count
    })?;
    let sheet = &library["import"]["sheet"];
    eprintln!(
        "import sheet: {} listed in {} ms, previews read in {} ms; {}",
        sheet["count"],
        sheet["listed_ms"],
        started.elapsed().as_millis(),
        sheet["summary"]
    );
    check(
        sheet["count"] == count
            && sheet["checked"] == count
            && sheet["catalogued"] == 0
            && sheet["skipped"]["videos"] == 1
            && sheet["mode"] == "add",
        "the sheet lists the card's photos, all checked, the clip skipped",
    )?;
    client.screenshot("import-1-sheet")?;
    client.check_labelled("the import sheet")?;

    // Leave the first one out; Add the rest.
    let left_out = sheet["candidates"][0]["index"].clone();
    client.execute(
        "library.import.check",
        json!({ "index": left_out, "checked": false }),
    )?;
    let started = Instant::now();
    client.execute("library.import.start", json!({}))?;
    let (library, took) = wait(client, "the import", &|library| {
        library["import"]["running"].is_null()
            && library["import"]["previous_import"]["photos"] == count - 1
            && library["source"]["kind"] == "import"
            && library["photos"] == count - 1
    })?;
    eprintln!(
        "import: {} photos added in {} ms ({} ms to settle); {}",
        count - 1,
        library["import"]["last"]["ms"],
        took.max(started.elapsed().as_millis()),
        library["import"]["status"]["label"]
    );
    check(
        library["import"]["sheet"]["open"] == false
            && library["import"]["last"]["added"] == count - 1,
        "Previous Import shows the photos added",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-2-previous")?;
    client.execute("library.import.dismiss", json!({}))?;

    // Listed again: what was added is dimmed and cannot be checked; the
    // one left out starts unchecked, as skipped before.
    client.execute("library.import.open", json!({ "path": card_text }))?;
    let (library, _) = wait(client, "the second listing", &|library| {
        library["import"]["sheet"]["listing"] == false
            && library["import"]["sheet"]["read"] == count
    })?;
    let sheet = &library["import"]["sheet"];
    check(
        sheet["catalogued"] == count - 1 && sheet["checked"] == 0 && sheet["left_out_before"] == 1,
        "the photos already added are dimmed and the one left out is unchecked",
    )?;
    client.screenshot("import-3-again")?;
    client.execute("library.import.cancel", json!({}))?;
    check(
        stamps(&sources)? == before,
        "the import left the card's files as they were",
    )?;

    // Remove from Catalog…, so the later steps see the catalog as it was.
    client.execute(
        "library.folder.remove",
        json!({ "folder": card_text, "confirm": true }),
    )?;
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": text(folder)? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    Ok(())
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

/// A small ExFAT disk image (EOS_DIGITAL standing in for a camera's card,
/// or the copies' destination drive), attached at `mount` (not under
/// /Volumes, so a real volume of that name is never in the way) and
/// detached when dropped.
struct Card {
    image: PathBuf,
    mount: PathBuf,
}

impl Card {
    fn create(image: &Path, mount: &Path, name: &str, size: &str) -> Result<Self, Box<dyn Error>> {
        let _ = fs::remove_file(image);
        let created = Command::new("hdiutil")
            .args(["create", "-quiet", "-size", size, "-fs", "ExFAT"])
            .args(["-volname", name])
            .arg(image)
            .stdin(Stdio::null())
            .status()?;
        check(created.success(), "hdiutil made the ExFAT image")?;
        let card = Self {
            image: image.to_path_buf(),
            mount: mount.to_path_buf(),
        };
        card.attach(false)?;
        Ok(card)
    }

    fn attach(&self, read_only: bool) -> Result<(), Box<dyn Error>> {
        fs::create_dir_all(&self.mount)?;
        let mut attach = Command::new("hdiutil");
        attach
            .args(["attach", "-quiet", "-mountpoint"])
            .arg(&self.mount);
        if read_only {
            attach.arg("-readonly");
        }
        let status = attach.arg(&self.image).stdin(Stdio::null()).status()?;
        check(status.success(), "hdiutil attached the ExFAT image")
    }

    fn detach(&self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(&self.mount)
            .stdin(Stdio::null())
            .status();
    }

    fn mounted(&self) -> bool {
        mounted_at(&self.mount)
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        if self.mounted() {
            self.detach();
        }
        let _ = fs::remove_file(&self.image);
    }
}

/// Import's Copy mode (#305) from a card: an ExFAT disk image named
/// EOS_DIGITAL with DCIM/100CANON ([`card_photos`]: nine content-unique
/// photos over three days, one with an XMP sidecar) is attached; the import
/// bar offers it; Import… opens the sheet on it in Copy, which copies the
/// photos by date onto a second ExFAT image (a drive without an exclusive
/// rename or hard links), verified, catalogues the copies as Previous
/// Import and ejects the card. Attached again read-only, the card's files
/// are as they were. Remove from Catalog… then takes the destination out
/// again. Never ~/Pictures: the destination is set first.
fn import_copy(
    client: &mut Client,
    photos: u64,
    folder: &Path,
    dir: &Path,
) -> Result<(), Box<dyn Error>> {
    if Command::new("hdiutil")
        .arg("help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_err()
    {
        eprintln!("import copy: no hdiutil; skipped");
        return Ok(());
    }
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(
                    format!("timed out waiting for {what}: {:#}", library["import"]).into(),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let text = |path: &Path| -> Result<String, Box<dyn Error>> {
        Ok(path.to_str().ok_or("not UTF-8")?.to_owned())
    };

    // The card's photos, made content-unique, a day of five among them.
    let contents = card_photos(folder, "photo-workflow import copy demo")?;
    let count = contents.len() as u64;
    check(count >= 2, "the folder has photos for the card")?;
    let work = dir.join("import-copy");
    // The images a failed run left attached: only these two, and only
    // when they are mounted there.
    for name in ["EOS_DIGITAL", "PWL_COPIES"] {
        let mount = work
            .canonicalize()
            .unwrap_or_else(|_| work.clone())
            .join(name);
        if mounted_at(&mount) {
            let _ = Command::new("hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&mount)
                .stdin(Stdio::null())
                .status();
        }
    }
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    let work = work.canonicalize()?;
    // The destination drive first: removable, so it may be offered for
    // import too; that offer is let go.
    let drive = Card::create(
        &work.join("copies.dmg"),
        &work.join("PWL_COPIES"),
        "PWL_COPIES",
        "256m",
    )?;
    let offered = Instant::now();
    while offered.elapsed() < Duration::from_secs(6) {
        let library = client.call("ui.inspect", json!({}))?["library"].clone();
        if library["import"]["card_offer"]["name"] == "PWL_COPIES" {
            client.execute("library.import.offer", json!({ "action": "dismiss" }))?;
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let card = Card::create(
        &work.join("card.dmg"),
        &work.join("EOS_DIGITAL"),
        "EOS_DIGITAL",
        "192m",
    )?;
    let dcim = card.mount.join("DCIM").join("100CANON");
    fs::create_dir_all(&dcim)?;
    for (name, bytes) in &contents {
        fs::write(dcim.join(name), bytes)?;
    }
    let first_stem = Path::new(&contents[0].0)
        .file_stem()
        .ok_or("no stem")?
        .to_owned();
    let mut sidecar_name = first_stem.clone();
    sidecar_name.push(".xmp");
    let sidecar = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>\n".to_vec();
    fs::write(dcim.join(&sidecar_name), &sidecar)?;
    fs::write(dcim.join("MVI_0001.MP4"), b"not really a clip")?;
    // Off and on again, as a card is put in, now that it holds photos.
    card.detach();
    std::thread::sleep(Duration::from_secs(3));
    card.attach(false)?;
    let mount_text = text(&card.mount)?;

    // The import bar offers the card.
    let (library, took) = wait(client, "the card offer", &|library| {
        library["import"]["card_offer"]["name"] == "EOS_DIGITAL"
    })?;
    eprintln!(
        "import copy: EOS_DIGITAL offered {took} ms after it was attached ({})",
        library["import"]["card_offer"]["path"]
    );
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-4-card-offer")?;

    // Import… opens the sheet on the card, in Copy (a card's default).
    client.execute("library.import.offer", json!({ "action": "import" }))?;
    let (library, _) = wait(client, "the card's listing", &|library| {
        let sheet = &library["import"]["sheet"];
        sheet["listing"] == false && sheet["read"] == count && sheet["mode"] == "copy"
    })?;
    let sheet = &library["import"]["sheet"];
    check(
        sheet["source"] == mount_text.as_str()
            && sheet["card"] == "EOS_DIGITAL"
            && sheet["checked"] == count
            && sheet["duplicates"] == 0
            && sheet["skipped"]["videos"] == 1,
        "the sheet lists the card in Copy, every photo checked",
    )?;
    // A destination on the ExFAT drive, by date, the original names.
    let destination = drive.mount.join("Copies");
    client.execute(
        "library.import.destination",
        json!({ "path": text(&destination)? }),
    )?;
    client.execute("library.import.organise", json!({ "preset": "date" }))?;
    client.execute("library.import.rename", json!({ "preset": "original" }))?;
    client.execute("library.import.eject", json!({ "on": true }))?;
    let (library, _) = wait(client, "Copy's choices", &|library| {
        library["import"]["sheet"]["copy"]["destination"] == json!(destination)
            && library["import"]["sheet"]["eject"] == true
    })?;
    let copy = &library["import"]["sheet"]["copy"];
    let example = copy["example"].as_str().unwrap_or_default();
    check(
        copy["problem"].is_null() && example.contains("/import-copy/PWL_COPIES/Copies/"),
        "Copy's preview shows where the first photo goes",
    )?;
    eprintln!("import copy: e.g. {example}");
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-5-copy-sheet")?;
    client.check_labelled("the import sheet in Copy")?;

    // Copy: verified, catalogued as they arrive, then the card ejected.
    let started = Instant::now();
    client.execute("library.import.start", json!({}))?;
    let (library, took) = wait(client, "the copy", &|library| {
        let import = &library["import"];
        import["running"].is_null()
            && import["last"]["copy"]["finished"] == true
            && import["previous_import"]["photos"] == count
            && library["source"]["kind"] == "import"
            && library["photos"] == count
            && import["last"]["copy"]["eject"]
                .as_str()
                .is_some_and(|eject| eject != "ejecting" && eject != "wanted")
    })?;
    let last = &library["import"]["last"];
    eprintln!(
        "import copy: {} photos copied ({} bytes) and catalogued in {} ms ({} ms to settle); {}",
        last["copy"]["copied"],
        last["copy"]["bytes"],
        last["ms"],
        took.max(started.elapsed().as_millis()),
        library["import"]["status"]["label"]
    );
    check(
        last["copy"]["copied"] == count
            && last["copy"]["failed"] == json!([])
            && last["copy"]["sidecars"] == 1
            && library["import"]["previous_import"]["mode"] == "copy"
            && library["import"]["previous_import"]["destination"] == json!(destination),
        "every photo was copied, verified and catalogued",
    )?;
    check(
        last["copy"]["eject"] == "ejected" && !card.mounted(),
        "the card was ejected after the import",
    )?;
    // Each copy is the card's photo, byte for byte, under YYYY/YYYY-MM-DD.
    let mut copies = Vec::new();
    let mut folders = vec![destination.clone()];
    while let Some(next) = folders.pop() {
        for entry in fs::read_dir(&next)?.flatten() {
            let path = entry.path();
            // Where macOS keeps extended attributes on ExFAT.
            if entry.file_name().to_string_lossy().starts_with("._") {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else {
                copies.push(path);
            }
        }
    }
    for (name, bytes) in &contents {
        let copy = copies
            .iter()
            .find(|copy| copy.file_name() == Some(name.as_os_str()))
            .ok_or_else(|| format!("no copy of {}", name.to_string_lossy()))?;
        let day = copy.parent().and_then(Path::file_name).ok_or("no day")?;
        let day = day.to_string_lossy();
        check(
            day.len() == 10 && day.as_bytes()[4] == b'-' && day.as_bytes()[7] == b'-',
            "the copies are organised by date",
        )?;
        check(&fs::read(copy)? == bytes, "each copy is identical")?;
    }
    check(
        copies
            .iter()
            .any(|copy| copy.file_name() == Some(sidecar_name.as_os_str())),
        "the sidecar was copied with its photo",
    )?;
    check(
        copies.len() == contents.len() + 1,
        "nothing else is in the destination (no unfinished copies)",
    )?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    client.screenshot("import-6-copied")?;
    client.execute("library.import.dismiss", json!({}))?;

    // The card, attached again read-only, is as it was.
    card.attach(true)?;
    for (name, bytes) in &contents {
        check(
            &fs::read(dcim.join(name))? == bytes,
            "the card's photos are as they were",
        )?;
    }
    check(
        fs::read(dcim.join(&sidecar_name))? == sidecar,
        "the card's sidecar is as it was",
    )?;
    card.detach();
    drop(card);

    // Remove from Catalog…, so the later steps see the catalog as it was.
    client.execute(
        "library.folder.remove",
        json!({ "folder": text(&destination)?, "confirm": true }),
    )?;
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": text(folder)? }),
    )?;
    let back = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    check(
        back["inspect"]["library"]["source"]["kind"] == "folder"
            && back["inspect"]["library"]["photos"] == photos,
        "the folder is the source again",
    )?;
    client.execute("library.select", json!({ "index": 0 }))?;
    drive.detach();
    drop(drive);
    let _ = fs::remove_dir_all(&work);
    Ok(())
}

/// `--only offline`, `relink`, `import`, `presets-help`, `nef`, `tiers` or
/// `export-profiles`: that step alone (`export-profiles` then the NEF step,
/// whose exports follow it in the full demo).
fn only_step(app: &mut App, dir: &Path, folder: &Path, step: &str) -> Result<(), Box<dyn Error>> {
    let mut client = Client::connect(app, dir)?;
    let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    if step == "settings" {
        app_settings(&mut client)?;
    } else if step == "info-overlay" {
        info_overlay(&mut client)?;
    } else if step == "appearance" {
        client.execute("library.open", json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
        appearance(&mut client, &dir.join("appearance"))?;
    } else if step == "relink" {
        let photos = settled["inspect"]["library"]["photos"]
            .as_u64()
            .unwrap_or(0);
        relink(&mut client, photos, folder, dir)?;
    } else if step == "import" {
        client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
        let photos = settled["inspect"]["library"]["photos"]
            .as_u64()
            .unwrap_or(0);
        import(&mut client, photos, folder, dir)?;
        import_copy(&mut client, photos, folder, dir)?;
    } else if step == "nef" {
        nikon_nef(&mut client, &dir.join("nef"), folder)?;
    } else if step == "tiers" {
        support_tiers(&mut client, &dir.join("tiers"), folder)?;
    } else if step == "export-profiles" {
        export_profiles(
            &mut client,
            &dir.join("export-profiles"),
            &dir.join("presets"),
        )?;
        // As in the full demo: the NEF step's exports follow, and must not
        // inherit the profile's template or sharpening.
        nikon_nef(&mut client, &dir.join("nef"), folder)?;
    } else if step == "presets-help" {
        // The preset imports and the Help menu (#175, #255), without
        // Develop's renders and exports.
        preset_import(
            &mut client,
            &dir.join("preset-import"),
            &dir.join("presets"),
        )?;
        preset_formats(
            &mut client,
            &dir.join("preset-formats"),
            &dir.join("presets"),
        )?;
        help_menu(&mut client, &dir.join("help"))?;
    } else {
        offline_previews(&mut client, folder, dir)?;
    }
    app.quit(&mut client)?;
    Ok(())
}

fn app_settings(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let commands = client.call("commands.list", json!({}))?;
    let commands = commands
        .as_array()
        .or_else(|| commands["commands"].as_array())
        .ok_or("commands.list has no commands")?;
    for (id, menu) in [
        ("app.settings", "Photo Workflow Lab"),
        ("settings.copy", "Photo"),
        ("settings.paste", "Photo"),
        ("develop.reset_all", "Photo"),
        ("view.before", "View"),
    ] {
        check(
            commands
                .iter()
                .any(|command| command["id"] == id && command["menu"] == menu),
            &format!("{id} belongs to {menu}"),
        )?;
    }
    check(
        !commands.iter().any(|command| {
            command["menu"]
                .as_str()
                .is_some_and(|menu| menu.starts_with("Settings"))
        }),
        "no former Settings menu remains",
    )?;
    #[cfg(target_os = "macos")]
    {
        let shortcut = client.call("ui.settings_shortcut", json!({}))?;
        check(shortcut["handled"] == true, "the native menu handles Cmd-,")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if client.call("ui.inspect", json!({}))?["settings"]["visible"] == true {
                break;
            }
            check(
                client.call("ui.inspect", json!({}))?["settings"]["open_requests"] == 1,
                "Cmd-, opens Settings exactly once",
            )?;
            check(Instant::now() < deadline, "Cmd-, opens Settings")?;
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    #[cfg(not(target_os = "macos"))]
    client.execute("app.settings", json!({}))?;
    for theme in ["graphite", "warm"] {
        client.execute("appearance.theme", json!({"name": theme}))?;
        let shot = client.call(
            "ui.screenshot",
            json!({
                "name": format!("settings-{theme}"), "window": "settings",
            }),
        )?;
        check(
            shot["inspect"]["settings"]["visible"] == true
                && shot["inspect"]["settings"]["theme"] == theme,
            "Settings follows the live app theme",
        )?;
    }
    #[cfg(target_os = "macos")]
    check(
        client.call("ui.settings_shortcut", json!({}))?["handled"] == true,
        "Cmd-, remains available while Settings is focused",
    )?;
    for open in ["import", "reopen"] {
        client.execute("app.at_launch", json!({"open": open}))?;
        let inspected = client.call("ui.inspect", json!({}))?;
        check(
            inspected["settings"]["launch_import"] == (open == "import"),
            "At Launch follows the stable command",
        )?;
    }
    client.execute("appearance.theme", json!({"name": "graphite"}))?;
    client.execute("app.settings", json!({"shown": false}))?;
    // Crop changes a tracked menu title and enabled states. This exercises
    // muda's teardown/rebuild after the native application menu was repaired.
    if client.call("ui.inspect", json!({}))?["mode"] != "develop" {
        client.execute("view.develop", json!({}))?;
    }
    client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
    for command in ["crop.toggle", "crop.cancel"] {
        client.execute(command, json!({}))?;
        client.call("ui.settle", json!({"timeout_ms": SETTLE_TIMEOUT_MS}))?;
        #[cfg(target_os = "macos")]
        {
            let before = client.call("ui.inspect", json!({}))?["settings"]["open_requests"]
                .as_u64()
                .ok_or("missing Settings open count")?;
            check(
                client.call("ui.settings_shortcut", json!({}))?["handled"] == true,
                "Cmd-, survives the menu rebuild",
            )?;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let state = client.call("ui.inspect", json!({}))?;
                if state["settings"]["visible"] == true {
                    check(
                        state["settings"]["open_requests"] == before + 1,
                        "the rebuilt menu opens Settings exactly once",
                    )?;
                    break;
                }
                check(Instant::now() < deadline, "rebuilt Cmd-, opens Settings")?;
                std::thread::sleep(Duration::from_millis(20));
            }
            client.execute("app.settings", json!({"shown":false}))?;
        }
    }
    Ok(())
}

/// The photos Delete Rejected Photos… works on (#316): copies of three
/// fixtures, never links, so Move to Trash can never move a fixture; the
/// Pentax gets a paired JPEG and an XMP sidecar, which go along with it.
fn copy_removal_fixtures(fixtures: &Path, shoot: &Path) -> Result<PathBuf, Box<dyn Error>> {
    if shoot.exists() {
        fs::remove_dir_all(shoot)?;
    }
    fs::create_dir_all(shoot)?;
    for name in REMOVAL_FIXTURES {
        fs::copy(fixtures.join(name), shoot.join(name))?;
    }
    fs::write(shoot.join("pentax-k10d-iso100.JPG"), b"paired jpeg")?;
    fs::write(shoot.join("pentax-k10d-iso100.xmp"), b"<x:xmpmeta/>")?;
    Ok(shoot.canonicalize()?)
}

const REMOVAL_FIXTURES: [&str; 3] = [
    "fujifilm-x-pro2-iso500-compressed.raf",
    "nikon-z-50-iso250-12bit-lossless.nef",
    "pentax-k10d-iso100.pef",
];

/// Photo ▸ Delete Rejected Photos… (#316), in a launch of its own: two of
/// the three copies rejected, the dialog (`remove-photos-dialog.png`, with
/// Remove from Catalog the default), Move to Trash, which takes the
/// Pentax's JPEG and sidecar along into the demo's trash folder, and one
/// undo, which moves every file back and restores the two photos with their
/// rejects.
fn remove_photos(app: &mut App, dir: &Path, shoot: &Path) -> Result<(), Box<dyn Error>> {
    let trash = dir.join("trash");
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    let started = Instant::now();
    loop {
        let settled = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        if settled["inspect"]["library"]["photos"] == 3 {
            break;
        }
        if started.elapsed() > Duration::from_secs(60) {
            return Err("the three copies were not indexed".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    for index in [0, 2] {
        client.execute("library.select", json!({ "index": index }))?;
        client.execute("cull.flag", json!({ "flag": "reject" }))?;
    }
    let inspect = client.call("ui.inspect", json!({}))?;
    check(
        inspect["library"]["remove_photos"]["rejected"] == 2,
        "two photos are rejected",
    )?;

    client.execute("library.photos.remove", json!({ "rejected": true }))?;
    let shot = client.screenshot("remove-photos-dialog")?;
    let dialog = &shot["inspect"]["library"]["remove_photos"]["dialog"];
    eprintln!("remove-photos: {dialog}");
    check(
        shot["inspect"]["library"]["remove_photos"]["open"] == true
            && dialog["title"] == "Delete 2 Rejected Photos"
            && dialog["can_trash"] == true,
        "Delete Rejected Photos… asks about the two rejected photos",
    )?;
    client.check_labelled("the remove photos dialog")?;
    let widgets = client.call("ui.widgets", json!({ "role": "button" }))?;
    let default = widgets["widgets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|widget| widget["id"] == "remove_photos.catalog");
    check(
        default.is_some_and(|widget| widget["label"] == "Remove from Catalog"),
        "Remove from Catalog is offered",
    )?;

    client.call("ui.click", json!({ "id": "remove_photos.trash" }))?;
    let inspect =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    let status = inspect["library"]["status"].as_str().unwrap_or_default();
    eprintln!("remove-photos: {status}");
    let left = names_in(shoot)?;
    let trashed = names_in(&trash)?;
    eprintln!("remove-photos: left {left:?}, in the trash {trashed:?}");
    check(
        inspect["library"]["photos"] == 1 && inspect["library"]["remove_photos"]["open"] == false,
        "the two photos left the catalog",
    )?;
    check(
        left == ["nikon-z-50-iso250-12bit-lossless.nef"],
        "the two photos' files, the JPEG and the sidecar left the folder",
    )?;
    check(
        trashed
            == [
                "fujifilm-x-pro2-iso500-compressed.raf",
                "pentax-k10d-iso100.JPG",
                "pentax-k10d-iso100.pef",
                "pentax-k10d-iso100.xmp",
            ],
        "they are in the demo's trash folder",
    )?;
    check(
        status.starts_with("Moved 2 photos to the Trash"),
        "the status line says what moved",
    )?;
    client.screenshot("remove-photos-trashed")?;

    client.execute("library.undo", json!({}))?;
    let inspect =
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"].clone();
    let left = names_in(shoot)?;
    eprintln!(
        "remove-photos: undo: {}; {left:?}",
        inspect["library"]["status"]
    );
    check(
        left.len() == 5 && names_in(&trash)?.is_empty(),
        "undo moved every file back",
    )?;
    check(
        inspect["library"]["photos"] == 3 && inspect["library"]["remove_photos"]["rejected"] == 2,
        "undo restored both photos, still rejected",
    )?;
    app.quit(&mut client)?;
    Ok(())
}

/// The names in `folder`, sorted; none when it does not exist.
fn names_in(folder: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

/// File ▸ Import Lightroom Catalog… with a root on a volume that is not
/// connected (#227 step 5), in a launch of its own: the dry run names the
/// volume and how many photos import as offline; the import adds the roots
/// to FOLDERS and the photos as offline; Lightroom's previews become their
/// thumbnails in the background; Choose… offers the volume for the root
/// that is missing; and a disk image of that name, attached where the share
/// would mount, is adopted: the same photos, now indexed, with the
/// imported pick.
fn lightroom_offline(
    app: &mut App,
    dir: &Path,
    work: &Path,
    fixtures: &Path,
) -> Result<(), Box<dyn Error>> {
    let fixture = lightroom_import::synthetic::create_offline(&work.join("lightroom"))?;
    let volume = fixture
        .volume
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the volume has no name")?
        .to_owned();
    let lrcat = fs::read(&fixture.catalog)?;
    let mut client = Client::connect(app, dir)?;
    client.call("window.resize", json!({ "width": 1440, "height": 900 }))?;
    client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let inspect = client.call("ui.inspect", json!({}))?;
            if done(&inspect) {
                return Ok((inspect, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!(
                    "timed out waiting for {what}: lightroom {}, folders {}",
                    inspect["lightroom"], inspect["library"]["folders"]
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let catalog_path = fixture
        .catalog
        .to_str()
        .ok_or("the fixture path is not UTF-8")?
        .to_owned();
    let open = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        client.execute("lightroom.open", json!({ "path": catalog_path }))?;
        let (inspect, _) = wait(client, "the dry run", &|inspect| {
            inspect["lightroom"]["has_report"] == true && inspect["lightroom"]["busy"] == false
        })?;
        Ok(inspect["lightroom"].clone())
    };
    let root_of = |state: &Value, recorded: &str| -> Value {
        state["roots"]
            .as_array()
            .and_then(|roots| roots.iter().find(|root| root["recorded"] == recorded))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let the_volume = |inspect: &Value| -> Value {
        inspect["library"]["folders"]["volumes"]
            .as_array()
            .and_then(|volumes| {
                volumes
                    .iter()
                    .find(|entry| entry["name"] == volume.as_str())
            })
            .cloned()
            .unwrap_or(Value::Null)
    };

    // The dry run.
    let state = open(&mut client)?;
    let offline = root_of(&state, &fixture.offline_root);
    eprintln!(
        "lightroom offline: {} imported as offline; {}",
        state["counts"]["Imported as offline"], offline["status"]
    );
    check(
        state["counts"]["Imported as offline"] == "3" && state["counts"]["Missing"] == "1",
        "the dry run imports the volume's 3 photos as offline and misses 1",
    )?;
    check(
        offline["offline"] == true
            && offline["status"]
                == format!("{volume}: not connected; 3 photos will be imported as offline")
                    .as_str(),
        &format!("the volume's root is not connected ({offline})"),
    )?;
    client.screenshot("10-lightroom-offline")?;
    client.check_labelled("the Lightroom dialog with an offline root")?;

    // The import, and Lightroom's previews as thumbnails.
    client.execute("lightroom.import", json!({}))?;
    let (inspect, _) = wait(&mut client, "the import", &|inspect| {
        inspect["lightroom"]["dialog_open"] == false
    })?;
    let status = inspect["library"]["status"].as_str().unwrap_or_default();
    eprintln!("lightroom offline: {status}");
    check(
        status.contains("4 added (3 offline)") && status.contains("2 new folders in FOLDERS"),
        "the import adds 4 photos, 3 offline, and 2 folders",
    )?;
    let (inspect, took) = wait(&mut client, "Lightroom's thumbnails", &|inspect| {
        let thumbnails = &inspect["lightroom"]["thumbnails"];
        the_volume(inspect)["photos"] == 3
            && thumbnails["made"].as_u64() >= Some(2)
            && thumbnails["busy"] == false
    })?;
    let thumbnails = &inspect["lightroom"]["thumbnails"];
    eprintln!("lightroom offline: thumbnails {thumbnails} after {took} ms");
    check(
        the_volume(&inspect)["state"] != "online"
            && thumbnails["made"] == 2
            && thumbnails["without_preview"] == 1
            && thumbnails["failed"] == 0,
        "Lightroom's previews give the 2 offline photos that have one a thumbnail",
    )?;

    // Choose… offers the volume for the missing root.
    let state = open(&mut client)?;
    let choice = state["root_choices"]
        .as_array()
        .and_then(|choices| {
            choices
                .iter()
                .find(|choice| choice["label"] == format!("This root is on {volume}").as_str())
        })
        .and_then(|choice| choice["id"].as_str())
        .and_then(|id| id.strip_prefix("volume-"))
        .and_then(|id| id.parse::<i64>().ok())
        .ok_or_else(|| format!("Choose… offers {volume} ({})", state["root_choices"]))?;
    let gone = root_of(&state, &fixture.gone_root)["index"].clone();
    client.execute(
        "lightroom.remap",
        json!({ "index": gone, "volume": choice }),
    )?;
    let (inspect, _) = wait(&mut client, "the root on the volume", &|inspect| {
        inspect["lightroom"]["busy"] == false
            && root_of(&inspect["lightroom"], &fixture.gone_root)["offline"] == true
    })?;
    let pinned = root_of(&inspect["lightroom"], &fixture.gone_root);
    check(
        pinned["status"]
            == format!("{volume}: not connected; 1 photo will be imported as offline").as_str(),
        &format!("Choose… points the missing root at {volume} ({pinned})"),
    )?;
    client.screenshot("10-lightroom-offline-choose")?;
    client.execute("lightroom.cancel", json!({}))?;

    // The share mounts: the first scan adopts the photos.
    let share = work.join("share");
    for file in &fixture.offline_files {
        let target = share.join("Archive").join(file);
        fs::create_dir_all(target.parent().ok_or("no parent")?)?;
        let name = Path::new(file).file_name().ok_or("no file name")?;
        fs::copy(fixtures.join(name), target)?;
    }
    let Some(mut disk) = DiskImage::attach_as_volume(work, &volume, &share)? else {
        eprintln!("lightroom offline: no disk image at /Volumes/{volume}; adoption skipped");
        app.quit(&mut client)?;
        return Ok(());
    };
    let archive = disk.mount.join("Archive");
    client.execute("library.volume.refresh", json!({}))?;
    let (inspect, took) = wait(&mut client, "the share's adoption", &|inspect| {
        let entry = the_volume(inspect);
        entry["state"] == "online"
            && entry["photos"] == 3
            && entry["folders"][0]["missing"] == 0
            && inspect["library"]["scans"]
                .as_array()
                .is_some_and(Vec::is_empty)
    })?;
    eprintln!(
        "lightroom offline: {volume} adopted after {took} ms: {}",
        the_volume(&inspect)
    );
    let archive_text = archive.to_str().ok_or("the share is not UTF-8")?.to_owned();
    client.execute("library.open_folder", json!({ "path": archive_text }))?;
    let (inspect, _) = wait(&mut client, "the share's folder", &|inspect| {
        inspect["library"]["photos"] == 3
    })?;
    let mut picked = 0;
    for index in 0..3 {
        client.execute("library.select", json!({ "index": index }))?;
        let culling = client.call("ui.inspect", json!({}))?["library"]["culling"].clone();
        if culling["flag"] == "pick" && culling["rating"] == 3 {
            picked += 1;
        }
    }
    check(
        inspect["library"]["photos"] == 3 && picked == 1,
        "the adopted photos keep the pick and rating imported from Lightroom",
    )?;
    client.screenshot("10-lightroom-offline-adopted")?;
    check(
        fs::read(&fixture.catalog)? == lrcat,
        "the Lightroom catalog is unchanged",
    )?;
    app.quit(&mut client)?;
    disk.detach()?;
    Ok(())
}

/// A disk image attached for the offline previews step, detached when
/// dropped.
struct DiskImage {
    mount: PathBuf,
    /// Attached at `mount` rather than at `/Volumes/<name>`.
    at_mount: bool,
    attached: bool,
}

impl DiskImage {
    /// A small APFS image at `dir/share.sparseimage`, attached at
    /// `dir/share` (an external volume to the app). `None` where `hdiutil`
    /// is unavailable.
    fn attach(dir: &Path) -> Result<Option<Self>, Box<dyn Error>> {
        if !cfg!(target_os = "macos") {
            return Ok(None);
        }
        let image = dir.join("share");
        let created = Command::new("hdiutil")
            .args([
                "create", "-quiet", "-size", "200m", "-fs", "APFS", "-type", "SPARSE",
            ])
            .args(["-volname", "PWL Demo Share"])
            .arg(&image)
            .status();
        if !created.is_ok_and(|status| status.success()) {
            return Ok(None);
        }
        let mount = dir.join("share-mount");
        fs::create_dir_all(&mount)?;
        let mut image = image.into_os_string();
        image.push(".sparseimage");
        let mut disk = Self {
            mount,
            at_mount: true,
            attached: false,
        };
        disk.reattach(Path::new(&image))?;
        Ok(Some(disk))
    }

    /// An APFS image at `dir/<name>.dmg` named `name` with `contents`,
    /// attached where macOS mounts it: `/Volumes/<name>`, as a share would
    /// be, with its files there from the start. `None` where `hdiutil` is
    /// unavailable or the name is taken.
    fn attach_as_volume(
        dir: &Path,
        name: &str,
        contents: &Path,
    ) -> Result<Option<Self>, Box<dyn Error>> {
        let mount = Path::new("/Volumes").join(name);
        if !cfg!(target_os = "macos") || mount.exists() {
            return Ok(None);
        }
        let image = dir.join(format!("{name}.dmg"));
        let created = Command::new("hdiutil")
            .args(["create", "-quiet", "-fs", "APFS", "-format", "UDRW"])
            .args(["-volname", name, "-srcfolder"])
            .arg(contents)
            .arg(&image)
            .status();
        if !created.is_ok_and(|status| status.success()) {
            return Ok(None);
        }
        let mut disk = Self {
            mount,
            at_mount: false,
            attached: false,
        };
        disk.reattach(Path::new(&image))?;
        check(disk.mount.is_dir(), "the disk image mounts under /Volumes")?;
        Ok(Some(disk))
    }

    fn reattach(&mut self, image: &Path) -> Result<(), Box<dyn Error>> {
        let mut attach = Command::new("hdiutil");
        attach.args(["attach", "-quiet"]);
        // Not `-nobrowse`: the app ignores volumes the Finder hides.
        if self.at_mount {
            attach.arg("-mountpoint").arg(&self.mount);
        }
        let status = attach.arg(image).status()?;
        check(status.success(), "the demo share's disk image attaches")?;
        self.attached = true;
        Ok(())
    }

    fn detach(&mut self) -> Result<(), Box<dyn Error>> {
        if self.attached {
            let status = Command::new("hdiutil")
                .args(["detach", "-quiet", "-force"])
                .arg(&self.mount)
                .status()?;
            check(status.success(), "the demo share's disk image detaches")?;
            self.attached = false;
        }
        Ok(())
    }
}

impl Drop for DiskImage {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}

/// Offline previews (#227, step 3) on a disk image standing in for a
/// share: its photos' thumbnails are durable; Offline Previews… costs each
/// choice and *All*, one click there, makes a 2048 px preview of each in
/// the background; switching back to *Selected* keeps them as viewed ones;
/// Available Offline, from the folder's menu, pins a folder and badges it;
/// and with the share detached nothing is evicted, the grid badges the
/// photo with only a thumbnail, the availability filter finds both kinds,
/// the Loupe shows the stored preview with its chip, Develop explains why
/// it is read-only and export reports what it skipped.
fn offline_previews(client: &mut Client, folder: &Path, dir: &Path) -> Result<(), Box<dyn Error>> {
    let Some(mut disk) = DiskImage::attach(dir)? else {
        eprintln!("offline previews: no hdiutil; skipped");
        return Ok(());
    };
    let originals: Vec<PathBuf> = {
        let mut originals: Vec<PathBuf> = fs::read_dir(folder)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| raw_loader::formats::is_raw_path(path))
            .collect();
        originals.sort();
        originals.truncate(3);
        originals
    };
    let year = disk.mount.join("2024");
    fs::create_dir_all(&year)?;
    for original in &originals {
        fs::copy(
            original,
            year.join(original.file_name().ok_or("no file name")?),
        )?;
    }
    let expected = originals.len() as u64;
    let year = year.canonicalize()?;
    let year_text = year.to_str().ok_or("the share is not UTF-8")?.to_owned();
    client.execute("library.volume.refresh", json!({}))?;
    client.execute("library.folder.add", json!({ "path": year_text }))?;
    let wait = |client: &mut Client,
                what: &str,
                done: &dyn Fn(&Value) -> bool|
     -> Result<(Value, u128), Box<dyn Error>> {
        let started = Instant::now();
        loop {
            let library = client.call("ui.inspect", json!({}))?["library"].clone();
            if done(&library) {
                return Ok((library, started.elapsed().as_millis()));
            }
            if started.elapsed() > Duration::from_millis(SETTLE_TIMEOUT_MS) {
                return Err(format!(
                    "timed out waiting for {what}: {} (marks {}, collections {}, sidebar {})",
                    library["offline_previews"],
                    library["offline_view"]["marks"],
                    library["offline_view"]["collections"],
                    library["collections"],
                )
                .into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let share_volume = |library: &Value| -> Option<Value> {
        library["folders"]["volumes"]
            .as_array()?
            .iter()
            .find(|volume| {
                volume["folders"].as_array().is_some_and(|folders| {
                    folders
                        .iter()
                        .any(|folder| folder["path"].as_str() == Some(year_text.as_str()))
                })
            })
            .cloned()
    };
    let (library, took) = wait(client, "the share's photos", &|library| {
        share_volume(library).is_some_and(|volume| volume["photos"] == expected)
            && library["scans"].as_array().is_some_and(Vec::is_empty)
    })?;
    let volume = share_volume(&library).ok_or("the share is not listed")?["id"].clone();
    eprintln!("offline previews: the share's {expected} photos catalogued in {took} ms");
    let previews_of = |library: &Value| -> Value {
        library["offline_previews"]["volumes"]
            .as_array()
            .and_then(|volumes| volumes.iter().find(|status| status["volume"] == volume))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let settled = |library: &Value| library["offline_previews"]["settled"] == true;

    // The trial default: Selected with Picked only; nothing is picked.
    let (library, _) = wait(client, "the first pass", &|library| {
        settled(library) && !previews_of(library).is_null()
    })?;
    let status = previews_of(&library);
    let all = &status["choices"][3];
    eprintln!(
        "offline previews: {} (rules {}); All would pin {} photos, {} bytes more, {} bytes read",
        status["policy"], status["rules"], all["pinned"], all["more_disk_bytes"], all["read_bytes"]
    );
    check(
        status["policy"] == "selected"
            && status["rules"]["picked"] == true
            && status["pinned"] == 0
            && status["thumbnail_only"] == expected
            && status["durable_thumbnails"] == expected,
        &format!("the share starts on Selected with durable thumbnails only ({status})"),
    )?;
    check(
        all["pinned"] == expected
            && number(&all["more_disk_bytes"]).is_some_and(|bytes| bytes > 0.0),
        "Offline Previews… costs All before switching",
    )?;

    // Offline Previews…: the share's row, each choice with its cost.
    client.execute("library.previews.show", json!({}))?;
    let shown = client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
    let sheet = shown["inspect"]["library"]["offline_view"]["sheet"].clone();
    let position = sheet["volumes"]
        .as_array()
        .and_then(|rows| rows.iter().position(|row| row["volume"] == volume))
        .ok_or_else(|| format!("Offline Previews… lists the share ({sheet})"))?;
    let row = &sheet["volumes"][position];
    let costs: Vec<&str> = row["choices"]
        .as_array()
        .map(|choices| {
            choices
                .iter()
                .filter_map(|choice| choice["cost"].as_str())
                .collect()
        })
        .unwrap_or_default();
    eprintln!(
        "offline previews: the sheet shows {} ({}), costs {costs:?}",
        row["name"], row["policy"]
    );
    check(
        sheet["open"] == true
            && row["policy"] == "selected"
            && row["rules"]["picked"] == true
            && costs.len() == 4
            && costs[3].contains("about"),
        &format!("Offline Previews… shows the share's policy and what All costs ({row})"),
    )?;
    client.screenshot("08-offline-previews-sheet")?;

    // All: one click, previews made in the background.
    let started = Instant::now();
    client.call(
        "ui.click",
        json!({ "id": format!("offline_previews.{position}.policy.all") }),
    )?;
    let (library, _) = wait(client, "All's previews", &|library| {
        settled(library) && previews_of(library)["offline_previews"] == expected
    })?;
    let status = previews_of(&library);
    let bytes = number(&status["bytes"]).unwrap_or(0.0);
    eprintln!(
        "offline previews: All made {expected} previews in {} ms, {:.0} kB each",
        started.elapsed().as_millis(),
        bytes / expected as f64 / 1000.0
    );
    check(
        status["pinned"] == expected && status["queued"] == 0 && bytes > 0.0,
        &format!("All pins a preview of every photo ({status})"),
    )?;
    check(
        library["offline_view"]["sheet"]["volumes"][position]["policy"] == "all",
        "the sheet shows All",
    )?;
    client.call("ui.click", json!({ "id": "offline_previews.done" }))?;
    let closed = client.call("ui.inspect", json!({}))?;
    check(
        closed["library"]["offline_view"]["sheet"]["open"] == false,
        "Done closes Offline Previews…",
    )?;

    // Back to Selected: nothing is deleted; the previews are viewed ones.
    let started = Instant::now();
    client.execute(
        "library.previews.policy",
        json!({ "volume": volume, "policy": "selected" }),
    )?;
    let (library, _) = wait(client, "Selected again", &|library| {
        settled(library) && previews_of(library)["policy"] == "selected"
    })?;
    let status = previews_of(&library);
    eprintln!(
        "offline previews: back to Selected in {} ms",
        started.elapsed().as_millis()
    );
    check(
        status["pinned"] == 0 && status["offline_previews"] == expected,
        &format!("switching back keeps the previews, unpinned ({status})"),
    )?;

    // Available Offline, from the folder's menu, pins its photos again
    // and badges the folder; choosing it again clears the mark.
    let widgets = client.call("ui.widgets", json!({ "contains": ":2024" }))?;
    let row = widgets["widgets"]
        .as_array()
        .and_then(|widgets| {
            widgets.iter().find_map(|widget| {
                widget["id"]
                    .as_str()
                    .filter(|id| id.starts_with("sidebar.folder.") && id.ends_with(":2024"))
                    .map(str::to_owned)
            })
        })
        .ok_or("FOLDERS lists the share's folder")?;
    let menu_pick = |client: &mut Client, row: &str| -> Result<(), Box<dyn Error>> {
        client.call("ui.click", json!({ "id": row, "button": "right" }))?;
        client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?;
        client.call("ui.click", json!({ "id": "sidebar.menu.offline-pin" }))?;
        Ok(())
    };
    menu_pick(client, &row)?;
    let (library, took) = wait(client, "the folder's mark", &|library| {
        settled(library) && previews_of(library)["pinned"] == expected
    })?;
    eprintln!("offline previews: Available Offline pinned the folder in {took} ms");
    let marks = &library["offline_view"]["marks"];
    check(
        marks.as_array().is_some_and(|marks| {
            marks.len() == 1 && marks[0]["folder"] == "2024" && marks[0]["mark"] == "pin"
        }),
        &format!("the folder is marked Available Offline ({marks})"),
    )?;
    widget(client, &row.replace("sidebar.", "sidebar.offline."))?;
    // Opened right of the badge, so both show.
    client.call(
        "ui.click",
        json!({ "id": row, "button": "right", "x": 0.9 }),
    )?;
    client.screenshot("08-offline-folder-menu")?;
    client.call("ui.click", json!({ "id": "sidebar.menu.offline-pin" }))?;
    let (library, _) = wait(client, "the folder's mark to clear", &|library| {
        settled(library) && previews_of(library)["pinned"] == 0
    })?;
    check(
        library["offline_view"]["marks"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "choosing Available Offline again clears the mark",
    )?;

    // A collection marked Available Offline pins its photo; its previews
    // discarded, the last photo keeps only its thumbnail.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": year_text }),
    )?;
    client.execute("library.select", json!({ "index": expected - 1 }))?;
    client.execute(
        "library.collection.new",
        json!({ "name": "Offline demo", "add": "selection" }),
    )?;
    let made = client.call("ui.inspect", json!({}))?;
    let collection = made["library"]["collections"]
        .as_array()
        .and_then(|collections| {
            collections
                .iter()
                .find(|collection| collection["name"] == "Offline demo")
        })
        .map(|collection| collection["id"].clone())
        .ok_or("the demo collection is listed")?;
    menu_pick(client, &format!("sidebar.collection.{collection}"))?;
    let (library, _) = wait(client, "the collection's mark", &|library| {
        settled(library) && previews_of(library)["pinned"] == 1
    })?;
    check(
        library["offline_view"]["collections"] == json!([collection]),
        "the collection is marked Available Offline",
    )?;
    widget(client, &format!("sidebar.offline.collection.{collection}"))?;
    menu_pick(client, &format!("sidebar.collection.{collection}"))?;
    client.execute(
        "library.previews.discard",
        json!({ "collection": collection }),
    )?;
    wait(client, "the collection's previews to go", &|library| {
        settled(library)
            && library["offline_view"]["collections"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && previews_of(library)["offline_previews"] == expected - 1
    })?;

    // The share goes away: its previews stay, even past the budget.
    disk.detach()?;
    client.execute("library.volume.refresh", json!({}))?;
    let (library, took) = wait(client, "the share to go offline", &|library| {
        settled(library) && previews_of(library)["online"] == false
    })?;
    let status = previews_of(&library);
    eprintln!("offline previews: the share went offline in {took} ms");
    check(
        status["offline_previews"] == expected - 1,
        &format!("nothing is evicted while the share is offline ({status})"),
    )?;
    offline_viewing(client, &year_text, expected)?;
    // Back to the demo folder for the steps that follow.
    client.execute(
        "library.source",
        json!({ "kind": "folder", "path": folder.to_str().ok_or("the folder is not UTF-8")? }),
    )?;
    Ok(())
}

/// With the share offline: the grid's ◌ badge, the availability filter,
/// the Loupe from the stored preview and its chip, Develop's read-only
/// notice and export's skip report (#227 step 3).
fn offline_viewing(client: &mut Client, year: &str, expected: u64) -> Result<(), Box<dyn Error>> {
    client.execute("library.source", json!({ "kind": "folder", "path": year }))?;
    let settle = |client: &mut Client| -> Result<Value, Box<dyn Error>> {
        Ok(
            client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }))?["inspect"]
                .clone(),
        )
    };
    let inspect = settle(client)?;
    let badges = &inspect["library"]["offline_view"]["badges"];
    let thumbnail_only = badges
        .as_array()
        .and_then(|badges| badges.iter().position(|badge| badge == "◌"))
        .ok_or_else(|| format!("the grid badges the photo with only a thumbnail ({badges})"))?;
    check(
        badges.as_array().is_some_and(|badges| {
            badges.iter().filter(|badge| *badge == "").count() as u64 == expected - 1
        }),
        &format!("the other photos show their stored previews ({badges})"),
    )?;

    for (availability, shown) in [("available_offline", expected - 1), ("thumbnail_only", 1)] {
        client.execute("library.filter", json!({ "availability": availability }))?;
        let library = settle(client)?["library"].clone();
        eprintln!(
            "offline previews: {availability} shows {} of {expected}",
            library["shown"]
        );
        check(
            library["filter"]["availability"] == availability && library["shown"] == shown,
            &format!(
                "the availability filter's {availability} ({})",
                library["filter"]
            ),
        )?;
    }
    client.execute("library.filter", json!({ "availability": "any" }))?;

    // The Loupe shows the stored preview, read-only, with its chip.
    let stored = usize::from(thumbnail_only == 0);
    client.execute("library.select", json!({ "index": stored }))?;
    client.execute("view.loupe", json!({}))?;
    let loupe = client.screenshot("08-offline-loupe")?;
    let view = &loupe["inspect"]["library"]["offline_view"];
    let current = &loupe["inspect"]["library"]["current"];
    eprintln!(
        "offline previews: the Loupe shows {} with \"{}\"",
        current["offline_shows"], view["chip"]
    );
    check(
        view["active"] == true
            && view["chip"] == "Original offline"
            && current["offline_shows"] == "preview"
            && current["stored_preview"] == "current",
        &format!("the Loupe shows the stored preview offline ({view})"),
    )?;
    let delta = thumbnail_only as i64 - stored as i64;
    let step = |client: &mut Client, delta: i64| -> Result<(), Box<dyn Error>> {
        for _ in 0..delta.abs() {
            client.execute("nav.step", json!({ "delta": delta.signum() }))?;
        }
        Ok(())
    };
    step(client, delta)?;
    let view = settle(client)?["library"]["offline_view"].clone();
    check(
        view["chip"] == "Thumbnail only · original offline",
        &format!("the Loupe says when only the thumbnail is kept ({view})"),
    )?;

    // Develop: read-only, saying why.
    step(client, -delta)?;
    client.execute("view.develop", json!({}))?;
    let develop = client.screenshot("08-offline-develop")?;
    let view = &develop["inspect"]["library"]["offline_view"];
    check(
        develop["inspect"]["mode"] == "develop"
            && view["notice"]
                .as_str()
                .is_some_and(|notice| notice.contains("not connected")),
        &format!("Develop explains that the original is offline ({view})"),
    )?;
    widget(client, "develop.offline_notice")?;

    // Export skips every offline original and says so.
    client.execute("view.grid", json!({}))?;
    client.execute("library.select_all", json!({}))?;
    client.execute("export.open", json!({}))?;
    let export = client.screenshot("08-offline-export")?;
    let status = &export["inspect"]["export"];
    eprintln!("offline previews: export says {}", status["status"]);
    check(
        status["dialog_open"] == false
            && status["status"].as_str().is_some_and(|status| {
                status.contains(&format!("{expected} photos skipped")) && status.contains("offline")
            }),
        &format!("export reports the offline photos it skipped ({status})"),
    )?;
    Ok(())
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

/// The longest a frame's composition may take while a zoom glides (#71):
/// within one 60 Hz refresh, the pump's interval, even on a busy machine.
const GLIDE_COMPOSE_BUDGET_MS: f64 = 16.7;
/// The window frames' mean time while gliding, when the window draws.
const GLIDE_FRAME_BUDGET_MS: f64 = 33.4;

/// Z glides between Fit and 100 % (#71) through views in between, sampled
/// from `ui.inspect` while it moves, unless Reduce Motion is on. With the
/// tiles of both ends resident, a round trip runs only the final pass per
/// frame: no source, linear or spatial stage; and every composition and
/// the window's frames stay within budget.
fn zoom_glides(client: &mut Client) -> Result<(), Box<dyn Error>> {
    let settle =
        |client: &mut Client| client.call("ui.settle", json!({ "timeout_ms": SETTLE_TIMEOUT_MS }));
    let start = settle(client)?;
    let motion = start["inspect"]["motion"].clone();
    let glide_ms = number(&motion["zoom_ease_ms"]).ok_or("no motion")?;
    eprintln!(
        "zoom glide: {glide_ms} ms (reduce motion {})",
        motion["reduced"]
    );
    check(
        motion["reduced"] == true || (150.0..=250.0).contains(&glide_ms),
        "zooms glide for 150-250 ms unless Reduce Motion is on",
    )?;
    let fit_zoom = number(&start["inspect"]["views"][0]["zoom"]).ok_or("no zoom")?;
    // Warm both ends: their tiles and stage outputs become resident.
    client.execute("view.toggle_zoom", json!({}))?;
    settle(client)?;
    client.execute("view.toggle_zoom", json!({}))?;
    let before = settle(client)?;

    let runs = |inspect: &Value| {
        let runs = &inspect["render"]["stage_runs"];
        ["source", "linear", "spatial", "final"].map(|stage| runs[stage].as_u64().unwrap_or(0))
    };
    // The window's own frames: all Slint frames less the offscreen
    // captures, which render in software.
    let frames = |inspect: &Value| {
        let frames = &inspect["frames"];
        let count = number(&frames["rendered"]["count"]).unwrap_or(0.0);
        let total = count * number(&frames["rendered"]["mean_ms"]).unwrap_or(0.0);
        (
            number(&frames["window"]).unwrap_or(0.0),
            total - number(&frames["offscreen_total_ms"]).unwrap_or(0.0),
        )
    };
    let (runs_before, frames_before) = (runs(&before["inspect"]), frames(&before["inspect"]));
    let mut between = Vec::new();
    let mut compose_ms: Vec<f64> = Vec::new();
    for _ in 0..2 {
        client.execute("view.toggle_zoom", json!({}))?;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs_f64(glide_ms / 1000.0 * 1.5) {
            let inspect = client.call("ui.inspect", json!({}))?;
            let view = &inspect["render"]["view"];
            if let Some(ms) = number(&view["compose_cpu_ms"]) {
                compose_ms.push(ms);
            }
            if let Some(zoom) = number(&view["zoom"])
                && zoom > fit_zoom + 1e-9
                && zoom < 1.0 - 1e-9
            {
                between.push(zoom);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let landed = settle(client)?;
        compose_ms.extend(number(
            &landed["inspect"]["render"]["view"]["compose_cpu_ms"],
        ));
    }
    let after = settle(client)?;
    let runs_after = runs(&after["inspect"]);
    let frames_after = frames(&after["inspect"]);
    let window_frames = frames_after.0 - frames_before.0;
    let window_mean =
        (window_frames > 0.0).then(|| (frames_after.1 - frames_before.1) / window_frames);
    let worst_compose = compose_ms.iter().copied().fold(0.0, f64::max);
    eprintln!(
        "zoom round trip: {} views in between sampled, compose max {worst_compose:.2} ms over {} samples, {window_frames} window frames (mean {window_mean:.2?} ms); stage runs {runs_before:?} -> {runs_after:?}",
        between.len(),
        compose_ms.len(),
    );
    check(
        number(&after["inspect"]["views"][0]["zoom"]) == Some(fit_zoom),
        "the round trip lands back at Fit",
    )?;
    check(
        runs_after[..3] == runs_before[..3],
        "a glide runs no source, linear or spatial stage per frame",
    )?;
    check(
        runs_after[3] > runs_before[3],
        "a glide composes frames (the final pass)",
    )?;
    check(
        !compose_ms.is_empty() && worst_compose <= GLIDE_COMPOSE_BUDGET_MS,
        "every composition while gliding fits in a frame",
    )?;
    check(
        window_mean.is_none_or(|mean| mean <= GLIDE_FRAME_BUDGET_MS),
        "the window's frames stay within budget while gliding",
    )?;
    if motion["reduced"] == true {
        check(between.is_empty(), "Reduce Motion jumps")?;
    }
    Ok(())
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
