# Product Vision

## The short version

Create a fast, open-source desktop application that helps photographers:

1. Find and organize their photos.
2. Compare similar images quickly.
3. Nondestructively develop RAW and standard image files.
4. Export finished images predictably.
5. Retain ownership and control of their library.

The application should combine a polished desktop experience with an open and modular processing engine.

## The problem

Existing photography applications often involve one or more compromises:

- subscription pricing
- cloud-oriented workflows
- dated or highly technical interfaces
- slow browsing of large libraries
- weak catalog functionality
- limited platform support
- tightly coupled processing pipelines
- difficulty extending or testing individual transformations

There may be room for an application that combines:

- the responsiveness and polish expected from commercial software
- the transparency and user control of open-source software
- a modern, modular implementation
- strong automated and agentic testing

## Intended users

### Primary user

A photographer who:

- keeps thousands or tens of thousands of images
- shoots some combination of RAW and JPEG
- wants fast culling and nondestructive editing
- prefers local files and local catalogs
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

### Cull a shoot

- Move quickly between images.
- Compare similar images at useful zoom levels.
- Assign flags, ratings, colors, and labels using the keyboard.
- Filter the library down to selected images.

### Develop an image

- Open an image in a large, color-managed viewport.
- Change exposure, white balance, crop, tone, and lens correction.
- See a responsive preview.
- Compare the edit with the original or another version.
- Reset or revisit any adjustment.

### Export

- Choose dimensions, format, quality, color profile, and destination.
- Save export presets.
- Run exports without disrupting browsing or editing.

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

Background indexing, rendering, cache generation, and export should be visible without becoming distracting.

### Original, not imitative

The project can learn from established workflows without copying another application’s exact layout, icons, terminology, assets, or visual identity.

## Tentative feature priorities

### Essential

- Folder and catalog browsing
- JPEG and PNG support
- embedded RAW previews
- thumbnail caching
- grid and single-image views
- ratings, flags, and basic metadata
- exposure and white balance
- crop and rotation
- undo and edit history
- sidecar or catalog-based edit storage
- basic export
- macOS and Linux support

### Important later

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
- generative editing
- print and book layout
- video management
- compatibility with every proprietary catalog format

## Success indicators

The project is promising if early prototypes demonstrate that:

- the interface feels professional rather than experimental
- a large grid can scroll smoothly
- the viewport remains interactive while processing occurs
- users understand the library/develop workflow without explanation
- transformations can be developed and tested independently
- agents can complete bounded tasks without destabilizing unrelated areas
