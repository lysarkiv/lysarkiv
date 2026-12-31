# Tentative Technical Direction

This is an exploratory direction rather than a final architecture.

[File metadata freshness](tech/file-metadata.md) covers sidecar scans, XMP GPS
and first-index ratings and labels (library schema v16).
[Versions inside one photo](tech/versions.md) covers the library v17
model, how Develop, Compare, Export and Library undo work with it,
[stacks in the grid](tech/versions.md#grid-stacks-step-3), and
[how Lightroom copies are imported](tech/versions.md#lightroom-copies-step-4).

Process 18 adds [Fujifilm exposure-bias compensation](tech/fujifilm-exposure-bias.md)
without changing settings schema 25 or earlier process rendering.
Process 19 adds [two-matrix camera colour](tech/process-versions.md)
for raw files, so colours stay right under warm light.
See [Look stability](tech/process-versions.md#look-stability-199) for the
policy on changing how photos look and the report to run for a process bump.

[XMP sidecar writing](tech/xmp-sidecar-writing.md) covers the atomic writer,
per-archive settings, conflict handling, last-write stamps and saves that
still wait (library schema v18, #191).

[JPEG export metadata](tech/final-renders-outside-the-viewport-render-core.md)
covers Exif, XMP, IPTC and the four export privacy choices (#191), without
changing the archive or develop settings schemas.

[Lightroom import progress](tech/lightroom-import-progress.md) covers the
bounded orientation reads, progress checkpoints and atomic cancellation
(#364), and the import running in the background with its progress in a
status bar while the Library stays usable.

[Large offline Lightroom imports](tech/lightroom-roots-and-offline-import.md#large-offline-imports-518)
covers the rule-input change counter (library schema v20), the folder that
shows its first 400 photos at once, and the low-priority thumbnails
(#518).

<!-- Topic links also keep the former in-page anchors working. -->
- [Archive switching (#333)](tech/catalog-switching.md#archive-switching-333)
- <a name="proposed-stack"></a>[Proposed stack](tech/proposed-stack.md#proposed-stack)
- <a name="architectural-goals"></a>[Architectural goals](tech/architectural-goals.md#architectural-goals)
- <a name="tentative-workspace"></a>[Tentative workspace](tech/workspace.md#tentative-workspace)
- <a name="implemented-first-durable-slice"></a>[Implemented first durable slice](tech/implemented-first-durable-slice.md#implemented-first-durable-slice)
- <a name="develop-settings-controls-and-process-versions"></a>[Develop settings, controls, and process versions](tech/develop-settings.md#develop-settings-controls-and-process-versions)
  - <a name="settings-document"></a>[Settings document](tech/settings-document.md#settings-document)
  - <a name="control-registry"></a>[Control registry](tech/control-registry.md#control-registry)
  - <a name="process-versions"></a>[Process versions](tech/process-versions.md#process-versions)
    - <a name="look-stability-199"></a>[Look stability (#199)](tech/process-versions.md#look-stability-199)
  - <a name="white-balance-59"></a>[White balance (#59)](tech/white-balance.md#white-balance-59)
  - <a name="tone-and-colour-controls-56"></a>[Tone and colour controls (#56)](tech/tone-and-colour-controls.md#tone-and-colour-controls-56)
  - <a name="black--white-130"></a>[Black & white (#130)](tech/black--white.md#black--white-130)
  - <a name="colour-mixer-and-calibration-249"></a>[Colour Mixer and Calibration (#249)](tech/colour-mixer-and-calibration.md#colour-mixer-and-calibration-249)
  - <a name="camera-profiles-254"></a>[Camera profiles (#254)](tech/camera-profiles.md#camera-profiles-254)
  - <a name="luts-81"></a>[LUTs (#81)](tech/luts.md#luts-81)
  - <a name="tone-curve-248"></a>[Tone Curve (#248)](tech/tone-curve.md#tone-curve-248)
  - <a name="colour-grading-267"></a>[Colour Grading (#267)](tech/colour-grading.md#colour-grading-267)
  - <a name="edit-history"></a>[Edit history](tech/edit-history.md#edit-history)
  - <a name="copying-pasting-and-syncing-settings-58"></a>[Copying, pasting and syncing settings (#58)](tech/copying-pasting-and-syncing-settings.md#copying-pasting-and-syncing-settings-58)
  - <a name="presets-188"></a>[Presets (#188)](tech/presets.md#presets-188)
  - <a name="importing-lightroom-presets-175-step-1"></a>[Importing Lightroom presets (#175, step 1)](tech/importing-lightroom-presets.md#importing-lightroom-presets-175-step-1)
- <a name="derived-images-and-live-rendering"></a>[Derived images and live rendering](tech/rendering.md#derived-images-and-live-rendering)
  - <a name="durable-develop-view-51"></a>[Durable Develop view (#51)](tech/durable-develop-view.md#durable-develop-view-51)
  - <a name="drafts-readback-and-the-frame-pool-28-25"></a>[Drafts, readback and the frame pool (#28, #25)](tech/drafts-readback-and-the-frame-pool.md#drafts-readback-and-the-frame-pool-28-25)
  - <a name="spatial-stage-process-6-55"></a>[Spatial stage (process 6, #55)](tech/spatial-stage-process.md#spatial-stage-process-6-55)
  - <a name="sharpening-controls-127"></a>[Sharpening controls (#127)](tech/sharpening-controls.md#sharpening-controls-127)
  - <a name="texture-and-clarity-128"></a>[Texture and Clarity (#128)](tech/texture-and-clarity.md#texture-and-clarity-128)
  - <a name="sharpening-drag-cost-138"></a>[Sharpening drag cost (#138)](tech/sharpening-drag-cost.md#sharpening-drag-cost-138)
  - <a name="spatial-shader-cost-152"></a>[Spatial shader cost (#152)](tech/spatial-shader-cost.md#spatial-shader-cost-152)
  - <a name="presence-detail-process-9-172-152"></a>[Presence detail, process 9 (#172, #152)](tech/presence-detail-process.md#presence-detail-process-9-172-152)
  - <a name="presence-drag-tick-184"></a>[Presence drag tick (#184)](tech/presence-drag-tick.md#presence-drag-tick-184)
  - <a name="vignetting-process-10-189"></a>[Vignetting, process 10 (#189)](tech/vignetting-process.md#vignetting-process-10-189)
  - <a name="noise-aware-sharpening-process-11-176"></a>[Noise-aware sharpening, process 11 (#176)](tech/noise-aware-sharpening-process.md#noise-aware-sharpening-process-11-176)
  - [Classical noise reduction: evaluation (#321)](tech/noise-reduction-evaluation.md)
  - <a name="noise-reduction-process-17-321"></a>[Noise reduction, process 17 (#321)](tech/noise-reduction.md#noise-reduction-process-17-321)
  - <a name="hue-preserving-highlight-reconstruction-process-13-213"></a>[Hue-preserving highlight reconstruction, process 13 (#213)](tech/hue-preserving-highlight-reconstruction-process.md#hue-preserving-highlight-reconstruction-process-13-213)
  - <a name="dng-rendering-process-14-284"></a>[DNG rendering, process 14 (#284)](tech/dng-rendering-process.md#dng-rendering-process-14-284)
  - <a name="scene-linear-jpeg-xl-process-15-290"></a>[Scene-linear JPEG XL, process 15 (#290)](tech/scene-linear-jpeg-xl-process.md#scene-linear-jpeg-xl-process-15-290)
  - <a name="crw-iso-process-16-288"></a>[CRW ISO, process 16 (#288)](tech/crw-iso-process.md#crw-iso-process-16-288)
  - <a name="floating-point-and-very-large-linearraw-dngs-285"></a>[Floating-point and very large LinearRaw DNGs (#285)](tech/floating-point-and-very-large-linearraw-dngs.md#floating-point-and-very-large-linearraw-dngs-285)
  - <a name="the-exposure-vignette-and-the-reusable-mask-197"></a>[The exposure vignette and the reusable mask (#197)](tech/the-exposure-vignette-and-the-reusable-mask.md#the-exposure-vignette-and-the-reusable-mask-197)
  - <a name="vignetting-range-lens-groups-and-the-scroll-gutter-204"></a>[Vignetting range, Lens groups and the scroll gutter (#204)](tech/vignetting-range-lens-groups-and-the-scroll-gutter.md#vignetting-range-lens-groups-and-the-scroll-gutter-204)
  - <a name="film-grain-265"></a>[Film grain (#265)](tech/film-grain.md#film-grain-265)
  - <a name="film-look-the-edit-model-478"></a>[Film look: the edit model (#478)](tech/film-look.md#film-look-the-edit-model-478)
  - <a name="film-stage-rendering-a-film-look-479"></a>[Film stage: rendering a film look (#479)](tech/film-stage.md#film-stage-rendering-a-film-look-479)
  - <a name="film-check-stock-data-against-sourced-rules"></a>[Film check: stock data against sourced rules](tech/film-check.md#film-check-stock-data-against-sourced-rules)
  - <a name="how-the-slide-film-work-was-checked-against-real-slides"></a>[How the slide film work was checked against real slides](tech/slide-film-evidence.md#how-the-slide-film-work-was-checked-against-real-slides)
  - <a name="masked-local-adjustments-198"></a>[Masked local adjustments (#198)](tech/masked-local-adjustments.md#masked-local-adjustments-198)
  - <a name="the-masks-tool-198-step-2"></a>[The Masks tool (#198, step 2)](tech/the-masks-tool.md#the-masks-tool-198-step-2)
  - <a name="local-temp-and-tint-198-step-3"></a>[Local Temp and Tint (#198, step 3)](tech/local-temp-and-tint.md#local-temp-and-tint-198-step-3)
  - <a name="local-texture-and-clarity-198-step-4"></a>[Local Texture and Clarity (#198, step 4)](tech/local-texture-and-clarity.md#local-texture-and-clarity-198-step-4)
  - <a name="brush-masks-198-step-5"></a>[Brush masks (#198, step 5)](tech/brush-masks.md#brush-masks-198-step-5)
  - <a name="range-masks-and-components-198-step-6"></a>[Range masks and components (#198, step 6)](tech/range-masks-and-components.md#range-masks-and-components-198-step-6)
  - <a name="histogram-and-clipping-144"></a>[Histogram and clipping (#144)](tech/histogram-and-clipping.md#histogram-and-clipping-144)
  - <a name="stepping-between-photos-52"></a>[Stepping between photos (#52)](tech/stepping-between-photos.md#stepping-between-photos-52)
  - <a name="comparing-two-photos-side-by-side-57-106"></a>[Comparing two photos side by side (#57, #106)](tech/comparing-two-photos-side-by-side.md#comparing-two-photos-side-by-side-57-106)
  - <a name="the-lightroom-reference-185-phase-2"></a>[The Lightroom reference (#185, phase 2)](tech/the-lightroom-reference.md#the-lightroom-reference-185-phase-2)
  - <a name="survey-n-up-132"></a>[Survey: N-up (#132)](tech/survey-n-up.md#survey-n-up-132)
  - <a name="collections-and-the-library-sidebar-228-step-1"></a>[Collections and the Library sidebar (#228, step 1)](tech/collections-and-the-library-sidebar.md#collections-and-the-library-sidebar-228-step-1)
  - <a name="the-keyword-tree-228-step-2"></a>[The keyword tree (#228, step 2)](tech/the-keyword-tree.md#the-keyword-tree-228-step-2)
  - <a name="exporting-keywords-with-their-hierarchy-228-step-3"></a>[Exporting keywords with their hierarchy (#228, step 3)](tech/exporting-keywords-with-their-hierarchy.md#exporting-keywords-with-their-hierarchy-228-step-3)
  - <a name="lightroom-keywords-and-collections-and-the-backfill-228-step-4"></a>[Lightroom keywords and collections, and the backfill (#228, step 4)](tech/lightroom-keywords-and-collections-and-the-backfill.md#lightroom-keywords-and-collections-and-the-backfill-228-step-4)
  - <a name="smart-collections-228-step-5"></a>[Smart collections (#228, step 5)](tech/smart-collections.md#smart-collections-228-step-5)
  - <a name="open-files-180"></a>[Open files (#180)](tech/open-files.md#open-files-180)
  - <a name="quitting-234"></a>[Quitting (#234)](tech/quitting.md#quitting-234)
  - <a name="volumes-227-step-1"></a>[Volumes (#227, step 1)](tech/volumes.md#volumes-227-step-1)
  - <a name="folders-and-the-library-sidebar-227-step-2"></a>[Folders and the Library sidebar (#227, step 2)](tech/folders-and-the-library-sidebar.md#folders-and-the-library-sidebar-227-step-2)
  - <a name="offline-previews-227-step-3"></a>[Offline previews (#227, step 3)](tech/offline-previews.md#offline-previews-227-step-3)
  - <a name="missing-photos-and-relinking-227-step-4"></a>[Missing photos and relinking (#227, step 4)](tech/missing-photos-and-relinking.md#missing-photos-and-relinking-227-step-4)
  - <a name="lightroom-roots-and-offline-import-227-step-5"></a>[Lightroom roots and offline import (#227, step 5)](tech/lightroom-roots-and-offline-import.md#lightroom-roots-and-offline-import-227-step-5)
  - <a name="versions-inside-one-photo-320-step-1"></a>[Versions inside one photo (#320, step 1)](tech/versions.md#versions-inside-one-photo-320-step-1)
  - [Develop, Export and Compare (#320, step 2)](tech/versions.md#develop-export-and-compare-320-step-2)
  - [Grid stacks (#320, step 3)](tech/versions.md#grid-stacks-step-3)
  - <a name="importing-photos-305"></a>[Importing photos (#305)](tech/importing-photos.md#importing-photos-305)
  - <a name="crop-and-rotate-61"></a>[Crop and rotate (#61)](tech/crop-and-rotate.md#crop-and-rotate-61)
  - <a name="perspective-and-lens-distortion-121"></a>[Perspective and lens distortion (#121)](tech/perspective-and-lens-distortion.md#perspective-and-lens-distortion-121)
  - <a name="lens-profile-corrections-92"></a>[Lens profile corrections (#92)](tech/lens-profile-corrections.md#lens-profile-corrections-92)
  - <a name="nikon-in-file-distortion-274"></a>[Nikon in-file distortion (#274)](tech/nikon-in-file-distortion.md#nikon-in-file-distortion-274)
  - <a name="lateral-chromatic-aberration-process-12-167"></a>[Lateral chromatic aberration, process 12 (#167)](tech/lateral-chromatic-aberration-process.md#lateral-chromatic-aberration-process-12-167)
  - <a name="defringe-axial-chromatic-aberration-173"></a>[Defringe: axial chromatic aberration (#173)](tech/defringe-axial-chromatic-aberration.md#defringe-axial-chromatic-aberration-173)
  - <a name="as-shot-dynamic-range-174"></a>[As-shot dynamic range (#174)](tech/as-shot-dynamic-range.md#as-shot-dynamic-range-174)
  - <a name="spot-removal-131"></a>[Spot removal (#131)](tech/spot-removal.md#spot-removal-131)
  - <a name="final-renders-outside-the-viewport-render-core-62"></a>[Final renders outside the viewport: render-core (#62)](tech/final-renders-outside-the-viewport-render-core.md#final-renders-outside-the-viewport-render-core-62)
  - <a name="developed-thumbnails-108"></a>[Developed thumbnails (#108)](tech/developed-thumbnails.md#developed-thumbnails-108)
- <a name="desktop-commands-32"></a>[Desktop commands (#32)](tech/desktop-commands.md#desktop-commands-32), including [zoom control visibility](tech/desktop-commands.md#zoom-controls)
- <a name="control-channel-30"></a>[Control channel (#30)](tech/control-channel.md#control-channel-30)
  - [Methods](tech/control-channel.md#methods)
  - [Inspecting app state](tech/control-inspect.md#inspecting-app-state)
- <a name="the-style-lab-260"></a>[The style lab (#260)](tech/style-lab.md#the-style-lab-260)
- <a name="the-component-family-264"></a>[The component family (#264)](tech/component-family.md#the-component-family-264)
- <a name="stage-benchmarks-29"></a>[Stage benchmarks (#29)](tech/stage-benchmarks.md#stage-benchmarks-29)
- <a name="processing-stage-contract"></a>[Processing-stage contract](tech/processing-stage-contract.md#processing-stage-contract)
- <a name="preview-scheduling"></a>[Preview scheduling](tech/preview-scheduling.md#preview-scheduling)
- <a name="initial-modularity-versus-plugins"></a>[Initial modularity versus plugins](tech/initial-modularity-versus-plugins.md#initial-modularity-versus-plugins)
  - <a name="raw-decoder-replacement-policy"></a>[RAW decoder replacement policy](tech/initial-modularity-versus-plugins.md#raw-decoder-replacement-policy)
- <a name="agentic-development-rules"></a>[Agentic development rules](tech/agentic-development-rules.md#agentic-development-rules)
- <a name="testing-layers"></a>[Testing layers](tech/testing-layers.md#testing-layers)
