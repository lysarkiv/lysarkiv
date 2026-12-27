/// Every method, for `control.methods`.
pub const METHODS: &[(&str, &str)] = &[
    ("control.methods", "This list."),
    (
        "commands.list",
        "Every command (#32): id, label, menu, keys, params, enabled.",
    ),
    (
        "commands.execute",
        "{id, params?}: runs a command as its menu item or key would.",
    ),
    (
        "library.versions.list",
        "{photo?}: lists a photo's versions and the open and compared IDs.",
    ),
    (
        "library.versions.new",
        "{id?, name?}: copies a version and opens the new current version.",
    ),
    (
        "library.versions.open",
        "{id?}: opens a version, or shows the picker.",
    ),
    (
        "library.versions.rename",
        "{id?, name?}: renames a version, or shows the name field.",
    ),
    (
        "library.versions.current",
        "{id?}: makes a version current.",
    ),
    (
        "library.versions.delete",
        "{id?}: deletes a version, not its photo.",
    ),
    (
        "library.versions.compare",
        "{id?, right?}: compares two versions, or shows the picker.",
    ),
    (
        "ui.widgets",
        "{role?, contains?}: widgets with a semantic id, role, label, value and rect (logical px); `unlabelled` lists main-window interactive elements without a role or label.",
    ),
    (
        "ui.click",
        "{id, button?, x?, y?, count?}: presses and releases at a widget, count times (2 double-clicks); x, y are fractions of its rect (default 0.5).",
    ),
    ("ui.hover", "{id, x?, y?}: moves the pointer over a widget."),
    (
        "ui.drag",
        "{id, dx, dy, button?, x?, y?, release?, hold_ms?}: drags from a widget by dx, dy logical px, after holding still for hold_ms; with release false the button stays down, for a screenshot mid-drag, until ui.release.",
    ),
    (
        "ui.release",
        "{id, dx?, dy?, button?, x?, y?}: lets go of the button at a widget point, offset by dx, dy logical px, ending a held ui.drag.",
    ),
    (
        "ui.modifier",
        "{key: \"shift\", pressed}: presses or releases Shift for subsequent gestures.",
    ),
    (
        "ui.scroll",
        "{id, dx, dy, x?, y?}: scrolls over a widget by dx, dy logical px in a few steps, as a two-finger trackpad drag does.",
    ),
    (
        "ui.inspect",
        "Mode, photo, controls, Film look and installed data, archive and culling, the survey (photos, active photo, tile rects), export, render status and timings, queues, caches, frames, GPU, process memory, open files and window state.",
    ),
    (
        "ui.settle",
        "{timeout_ms?}: waits until scanning and thumbnails are idle, no export runs, the Develop panel's sections have finished opening or closing and the open photo's newest frame is settled, then renders a frame; returns settle_ms and ui.inspect.",
    ),
    (
        "ui.screenshot",
        "{name?, settle?, timeout_ms?}: settles (unless settle is false), renders the window in-process and saves DIR/name.png.",
    ),
    (
        "ui.settings_shortcut",
        "Sends Cmd-, through the macOS native menu; returns whether its key equivalent was handled.",
    ),
    (
        "ui.about_menu",
        "Selects About Lysarkiv from the macOS native application menu.",
    ),
    (
        "ui.about_screenshot",
        "{name}: captures the open About window in-process and saves DIR/name.png.",
    ),
    (
        "ui.theme",
        "{name?, accent?}: shows the app in a colour theme, graphite or warm, and an accent (theme, a swatch or #rrggbb), as Settings › Appearance does (the commands `appearance.theme` and `appearance.accent`); returns the active theme, accent and surround.",
    ),
    (
        "ui.layout",
        "{pane?, size?}: sets the view's side panel width or filmstrip height in logical px, as dragging its splitter does (the command `view.pane_size`; without size, its default); returns ui.inspect's layout, whose panes have each size and its bounds (#160).",
    ),
    (
        "window.resize",
        "{width, height}: asks for this window size in logical px; the window system applies it (and may shrink it) shortly after, as `ui.inspect`'s `window` shows.",
    ),
    ("app.quit", "Quits the app."),
];
