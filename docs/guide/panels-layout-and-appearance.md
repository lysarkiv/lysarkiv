## Panels, layout and appearance

The layout fits a 13" laptop (the window's minimum is 900 × 560): a slim
header with the **Library**, **Loupe** and **Develop** buttons, the side
panel and the filmstrip.

- **Tab** hides or shows the side panel (the grid's Library sidebar,
  Develop's panel, the Loupe's Info panel, the crop tool's panel) and
  **Shift-Tab** every panel (header, side panel and filmstrip). **View ▸ Show Header**, **Show Side Panel**,
  **Show Info Panel** and **Show Filmstrip** pick them one by one.
- Drag the edge of the side panel or the filmstrip to resize it.
- The Library, Compare, the Loupe and Develop each remember their own
  panels and sizes, next to the catalog.
- **Photo Workflow Lab ▸ Settings…** (**Cmd-,**) shows Settings in the
  main window, over the view you were in. **Esc**, **Done** or **Cmd-,**
  again goes back to exactly where you were. The list on the left goes to
  each section, and each option's explanation sits under it. Its
  **Appearance** section chooses **Graphite** (neutral
  greys, the default) or **Warm** (warm charcoal with an amber accent).
- **Accent**, in the same section, sets the colour that marks the current
  photo, primary buttons, a checked choice, changed values and the focus
  ring. The first swatch follows the theme (Graphite's blue, Warm's
  amber); the others are **Blue**, **Amber**, **Lime**, **Aqua**,
  **Lavender** and **Pink**, each with its own dark text for buttons drawn
  in it. To use your own, type a colour as `#rrggbb` in the field below
  the swatches and press **Return**; a colour too dark to read on the
  dark panels is refused with a note saying so. Or press **Pick…** to
  choose one by eye: drag in the square for saturation and brightness
  and along the strip below it for hue (or use the arrow keys, with
  **Shift** for bigger steps). The app shows the colour as you pick, on
  a sample button and selection and everywhere else; a colour too dark
  to read is lightened, keeping its hue, with a note saying so. **Use**
  (or **Return**) keeps it; **Cancel**, **Esc** or closing Settings goes
  back to the accent you had. The accent changes at once in every
  window. It never changes the photo's surround, the
  Develop and Loupe backgrounds, the pick, reject and star marks or the
  colour labels, so nothing that judges the photo moves with it.
- **Larger Text**, in the same section, sets the app's text one step
  larger (13 px for labels and values instead of 12), with a wider value
  column beside each slider. Every Develop, crop and mask control still
  fits a 13" MacBook's screen's width (the Develop panel scrolls for its
  lower sections). Like the theme, it applies at once and is
  remembered for every catalog.
- **At Launch**, in Settings, chooses what a launch without a photo or
  folder shows: **Reopen where I left off** (the default) or **Show the
  import screen**. See [Opening photos and the catalog](opening-photos.md#opening-photos-and-the-catalog).
- **Info Overlay**, in Settings, sets the lines of the Loupe's
  and Develop's [info overlay](info-panel.md#info-overlay), whether it shows briefly
  when changing photos or always, and its size: Small, Medium or Large.
- These preferences live in
  `~/Library/Application Support/Photo Workflow Lab/preferences`, a small
  versioned `key=value` file (`appearance.accent` is `theme`, a swatch's
  name or `#rrggbb`; `overlay.info1.line1` to
  `overlay.info2.line3` keep changed overlay lines, `overlay.show` is
  `briefly` or `always`, `overlay.size` is `small`, `medium` or
  `large`, `develop.histogram_type` is `colour`, `luminance` or
  `parade`, and `develop.panel.order` and `develop.panel.hidden` list the
  Develop panel's sections in a changed order and those hidden; see
  [The develop panel](the-develop-panel.md#the-develop-panel)). On the first launch without that file, the
  current catalog's old appearance, text-size and launch choices are adopted
  once. Later catalogs cannot override them. Layout files keep panel layout
  only; old preference lines are harmless and disappear when layout is saved.
  Changes apply and save immediately; close the window or press **Esc** when done.
  Unknown preferences are preserved when other choices change. A preferences
  file from a newer app version is read without being overwritten; update the
  app before changing its preferences.
- The app's icons are [Phosphor Icons](https://phosphoricons.com) (MIT
  License), drawn in the theme's colours. Each Develop heading has one.
  An icon-only button names what it does to VoiceOver, and Undo, Redo
  and the White Balance and colour pickers also say it, with their keys,
  when the pointer rests on them.
- Buttons, dropdowns, sliders and switches show a ring in the accent
  colour when you reach them with **Tab** or an arrow key, never when you
  click. **Space** or **Return** presses a focused button or opens a
  focused dropdown.
- A dropdown opens on its current choice. It shows up to sixteen rows and
  scrolls past that, with the wheel or the keys: **Up**/**Down** move one
  row from the current choice, **Page Up**/**Page
  Down** sixteen, **Home**/**End** go to the first or last, **Return** or
  **Space** chooses and **Esc** closes it.
- In the Export, Lightroom and Preset Import dialogs, **Tab** and
  **Shift-Tab** go round the dialog's own controls and never reach the
  window behind it.
