### Film check: stock data against sourced rules

Part of [film simulation](../design/film-simulation.md). A film stock can pass every model test and
still look wrong, because the test vectors only show that we compute what
the data says. `cargo xtask film-check` checks the data: does each installed
stock render the way the film is known to look?

```sh
cargo run --release --locked -p xtask -- film-check ~/film-packs
cargo run --release --locked -p xtask -- film-check ~/film-packs \
    --fotufilm /path/to/fotufilm-engine/.build/release/fotufilm
```

The folder holds unpacked film packs (from the `lysarkiv/film-profiles`
releases), as for `look-drift`'s `FILM_PACKS`.

**What it renders.** The ColorChecker chart in `xtask/film-check.json`,
through `film-model` at the Film panel's defaults (sRGB scene-linear in,
the stock's own couplers, the pack's neutral print filters, re-solved when
they were solved for another table), without grain or spatial effects. A
slide is scanned, a negative printed on its usual paper. Mid-grey is matched
to the chart's: Camera exposure for a slide, Print exposure for a print, as
the Film panel's brightness match does. The table is Arctic 2026 unless
`--table` names another.

**What it checks.**

- *Grey balance:* the colour left in mid-grey (limit 2 CIELAB chroma).
- *Grey crossover:* how far the lighter and darker greys drift from
  mid-grey, such as yellow highlights and blue shadows (limit 6).
- *Saturation order:* sourced statements such as "Velvia 50 is more
  saturated than Provia 100F", between every installed version of each
  stock. Saturation is the chart's colour patches' total chroma out over in.
  Each rule names its source, a manufacturer's data sheet where we have one.
- Stocks made to shift colour (infrared, LomoChrome) skip the grey checks.

**Against Fotufilm.** With `--fotufilm`, the slides that came from
Fotufilm also render through Fotufilm's own command line (`--paper screen`,
grain, halation and regional tone off, mid-grey matched with `--ev`), and
the report gives both saturations and the mean CIEDE2000 between them. A
difference says the conversion may have lost something, not which engine is
right, so it is reported rather than failed. Fotufilm renders only when
built with Halide.

**What it found first (December 2026).** spektrafilm's own stocks and the
starter pack pass. Velvia 50 (from Fotufilm) is the least saturated slide
in the Negs pack and fails the order against every Provia 100F: its dye
curves and sensitivities mix the colours more than the other Velvias'.
Pro 160NS, Reala 100 and Superia 200 (also from Fotufilm) print with strong
crossover. These are the profiles to rebuild first.

**Adding a rule.** Add it to `order` in `xtask/film-check.json` with a
source a reader can follow. A rule we cannot source does not belong here:
the point is that a failure means the data is wrong, not that it differs
from someone's taste.
