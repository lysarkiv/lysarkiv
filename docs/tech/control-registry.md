### Control registry

Each numeric control is declared once in the `develop-settings` registry with a
stable dotted id (`light.exposure`), label, section, panel group (the heading
it shows under in the Develop panel; the section's label unless a section is
split, as Geometry is into Transform and Lens), minimum, maximum, default,
keyboard step, display precision, unit, and a typed field accessor. The
registry provides get, set, clamp, normalize (round to display precision),
reset, is-default, and format by id. The desktop panel renders its rows from
the registry, so labels, ranges, steps, formatting, and double-click reset are
not duplicated in Slint. Ids are persisted by history labels and future
presets, so they are never renamed or reused. A test asserts that every
registered id is unique and round-trips, clamps, and formats.

Adding the next numeric control therefore needs exactly:

1. a field with a neutral default in the appropriate adjustment group;
2. one registry entry;
3. its evaluation in the current process (CPU reference and shader), with
   reference tests.
