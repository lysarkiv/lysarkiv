# Product Vision

## The short version

Create a fast, open-source desktop application that helps photographers:

1. Find and organize their photos.
2. Compare similar images quickly.
3. Nondestructively develop RAW and standard image files.
4. Move completed work safely from active storage into long-term archives.
5. Export finished images predictably.
6. Retain ownership and control of their libraries and original files.

The application should combine a polished desktop experience with an open and modular processing engine.

## Product pillars

1. **Fast browsing.**
   Large libraries should remain fluid while importing, filtering, sorting, and scrolling.

2. **Responsive development.**
   Editing controls should update the image quickly without blocking the interface.

3. **Nondestructive by default.**
   Originals remain untouched. Edits are stored as parameters and can be revised or removed.

4. **Local and user-controlled.**
   The application should not require a cloud service or subscription.

5. **Modular image processing.**
   Decoders, transformations, profiles, and output stages should be independently understandable and testable.

6. **Agent-friendly development.**
   Architecture, tests, fixtures, and performance budgets should make focused agentic contributions practical and reviewable.

## The problem

Existing photography applications often involve one or more compromises:

- subscription pricing
- cloud-oriented workflows
- dated or highly technical interfaces
- slow browsing of large libraries
- weak archive functionality
- limited platform support
- tightly coupled processing pipelines
- difficulty extending or testing individual transformations
- awkward separation between active work and long-term archives

There may be room for an application that combines:

- the responsiveness and polish expected from commercial software
- the transparency and user control of open-source software
- a modern, modular implementation
- strong automated and agentic testing
- first-class support for large, decades-spanning libraries

## Intended users

### Primary user

A photographer who:

- keeps thousands, hundreds of thousands, or more images across years or decades
- stores terabytes of originals across one or more devices
- shoots some combination of RAW and JPEG
- wants fast culling, tagging, filtering, and nondestructive editing
- may keep recent work on fast storage and older work on archival storage
- prefers local files and local archives
- wants a polished alternative to subscription software

### Possible secondary users

- hobbyist photographers
- open-source photography enthusiasts
- film photographers organizing scans
- developers experimenting with image-processing algorithms
- people building custom photography workflows

## Core workflows

### Import and browse

- Open or import one or more folders.
- Begin showing embedded or cached previews quickly.
- Continue indexing metadata in the background.
- Sort and filter without waiting for the complete import.
- Keep browsing useful when some originals or storage volumes are offline.

### Cull a shoot

- Move quickly between images.
- Compare similar images at useful zoom levels.
- Assign flags, ratings, colors, labels, and hierarchical keywords using the keyboard.
- Stack bursts, brackets, and related images.
- Filter the library down to selected or unreviewed images.

### Browse and filter metadata

- Search and filter using capture date, camera, lens, exposure settings, file type, location, keywords, ratings, flags, labels, and file availability.
- Combine multiple facets into one query.
- Save frequently used searches.
- Browse indexed metadata without requiring access to every original file.

### Develop an image

- Open an image in a large, color-managed viewport.
- Change exposure, white balance, crop, tone, and lens correction.
- See a responsive preview.
- Compare the edit with the original or another version.
- Reset or revisit any adjustment.

### Move completed work to an archive

- Keep recent shoots and active projects in a Working Library on fast storage.
- Open an independent Archive Library in the same workspace.
- Select completed photos or shoots and choose **Archive selected photos…**.
- Transfer originals, sidecars, metadata, edits, versions, relationships, and selected collection structure.
- Verify copied files and destination records before removing anything from the source.
- Resume safely after interruption, a full disk, or an unavailable archive volume.
- Choose whether to move archive data only, move originals and archive data, or copy rather than move.

### Export

- Choose dimensions, format, quality, color profile, and destination.
- Save export presets.
- Run exports without disrupting browsing or editing.

## Library direction

A single logical library should be capable of spanning decades, many folders, multiple storage devices, and offline originals. Users should not be forced to split a library merely because the files are large or distributed.

The application may also keep multiple independent libraries open in one workspace. This supports workflows such as a compact Working Library on fast storage and a long-term Archive Library on large or occasionally offline storage.

Each library retains its own database, edits, collections, cache index, storage configuration, backup lifecycle, and stable identity. Cross-library operations should be explicit, resumable, and failure-safe.

See [Library and Archive Direction](library-and-catalog.md) for the proposed culling, metadata, filtering, multi-library, and transfer model.

## Experience principles

### Fast before feature-rich

A narrow set of responsive features is more valuable than a large set of sluggish features.

### Progressive results

The interface should show the best result currently available:

1. Embedded thumbnail
2. Cached preview
3. Low-resolution developed preview
4. Full viewport-quality preview
5. Full-resolution result when required

### Keyboard-friendly, but discoverable

Frequent actions should have efficient shortcuts without making the interface inaccessible to new users.

### Calm and photography-focused

The image should be the visual focus. Interface chrome should be compact, restrained, and consistent.

### Honest status

Background indexing, rendering, cache generation, transfer, and export should be visible without becoming distracting.

### Safe, resumable operations

Indexing, file relocation, library transfer, and archive operations should tolerate interruption without losing originals, metadata, or edits.

### Original, not imitative

The project can learn from established workflows without copying another application’s exact layout, icons, terminology, assets, or visual identity.

## Tentative feature priorities

### Essential

- Folder and archive browsing
- large libraries spanning multiple folders and storage volumes
- offline-original and storage-relocation handling
- JPEG and PNG support
- high-bit-depth TIFF support for scanned film and other large raster sources
- embedded RAW previews
- thumbnail caching
- grid and single-image views
- ratings, flags, labels, hierarchical keywords, and normalized metadata
- indexed, composable metadata filtering and saved searches
- exposure and white balance
- crop and rotation
- undo and edit history
- sidecar or archive-based edit storage
- archive backup, migration, integrity checking, and repair
- basic export
- macOS and Linux support

### Important later

- multiple libraries open in one workspace
- failure-safe Working → Archive transfers
- general copy, link, and merge operations between libraries
- unified read-only search across open libraries
- high-quality RAW demosaicing
- ICC color management
- camera and development profiles
- lens profiles and correction
- tone curves
- local adjustments and masks
- compare and survey modes
- collections and saved searches
- import and export presets
- GPU-accelerated preview rendering

### Explicitly later

- cloud synchronization
- mobile clients
- collaborative editing
- face recognition
- generative and other AI editing
- loading external plugins (see [Initial modularity versus plugins](tech/initial-modularity-versus-plugins.md#initial-modularity-versus-plugins))
- print and book layout
- video management
- Lightroom catalog import, and compatibility with every proprietary catalog format

## Success indicators

The project is promising if early prototypes demonstrate that:

- the interface feels professional rather than experimental
- a large grid can scroll smoothly
- culling and metadata filters respond without reading original RAW files
- large high-bit-depth scans remain browsable and editable without whole-image
  interaction stalls
- the viewport remains interactive while processing occurs
- users understand the library/develop workflow without explanation
- a Working → Archive transfer can be interrupted and safely resumed
- transformations can be developed and tested independently
- agents can complete bounded tasks without destabilizing unrelated areas
