### LUTs

LUTs (`.cube` files) live in one **LUTs** folder for the whole app, beside
your presets, so every archive and preset can use them. The **LUTs** panel
(under Presets) lists them by folder and works like Presets: type in the
filter to find one, rest the pointer on a row (or use the arrow keys) to
preview it, and click or press Enter to apply it. A preview changes the
photo without moving the list or changing the applied LUT's controls.
Move the pointer out of the list or press Esc to return to the applied
look. The panel's **⋯** imports a `.cube`
file or a folder of them (a folder's subfolders become the panel's
folders), and each LUT's **⋯** renames it, moves it to another folder,
duplicates it, shows it in the Finder or deletes it. A photo or preset
remembers a LUT by its content, so renaming or moving it, or moving or
deleting the original file you imported, never breaks a look. Deleting
asks first and says which photos in this archive and which presets use
the LUT; other archives are not checked, and their photos show it missing.

The **LUT** section shows the photo's LUT, with a button to clear it.
**Input** says what the LUT expects: **Display** (most creative LUTs)
grades the finished picture, while **F-Log** and **F-Log2** (Fujifilm's
camera-log LUTs, such as ETERNA) take the photo after white balance,
exposure and the tone sliders, in place of the base tone curve.
**Strength** blends it in; 0 % is exactly no LUT. If the LUT goes missing,
the photo shows without it and the section says so until the same file is
imported again. No LUTs are bundled.

LUTs from earlier versions, which each archive kept beside it, and the
presets' own copies are moved into the LUTs folder the first time a
archive is opened; a file that cannot be moved stays where it was and is
tried again next time.
