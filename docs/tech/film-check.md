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
slide is scanned with the slide view gain new looks have
(`--no-slide-gain` for spektrafilm's plain view) and developed with
grey-referenced couplers, as new looks are (`--no-grey-referenced` for
spektrafilm's couplers, as older looks have; adding `--crosstalk` gives
crosstalk development, a lab model the app does not use), a negative
printed on its usual paper. Mid-grey is matched
to the chart's: Camera exposure for a slide, Print exposure for a print, as
the Film panel's brightness match does. It does not meter slides (the
default **Film exposure** in Settings): its rules compare films at the
same mid-grey, which the meter would not give. The table is Athanor 2027
unless `--table` names another. The Negs stocks pack includes both
`athanor2027` and `arctic2026beta04`.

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
right, so it is reported rather than failed. Each Fotufilm stock renders
once, several side by side (about a minute for all of them). Fotufilm
renders only when built with Halide (`brew install halide`, then
`rm -rf .build` so Swift sees it, and rebuild). Fotufilm writes Display P3,
and the check reads it as such. (Until 28 December 2026 it read it as
sRGB, which understated Fotufilm's colour; see below.)

**Experiment: unmixing.** `--unmix-status-a pixel` or `grey` reads each
slide's curves as Status A densities, as the makers measure them, and turns
them into dye amounts before the scan, with a mid-grey white balance after.
`pixel` does it for every colour, as Fotufilm does for slides; `grey` does
it once along the grey axis, which is all a profile's own curves could
carry. It is for finding out where colour goes, not a fix.

**Stage traces.** `--trace DIR` writes, for each stock, every chart patch
at each stage of the model to `DIR/<pack>/<stock>.json`: the light reaching
each layer (`log_exposure`), the density off the curves before the couplers
(`curve_density`), the dye amounts the scan sees (`dye_amount`), their
Status A density above the base (`status_a`), the slide's scanned colour
(`xyz`, clear film at Y 1; none for a print) and the final `lab`. Another
engine can write the same format. `--continue STAGE=DIR` renders each stock
on from `DIR/<stock>.json` at `log_exposure` (shifted per layer so mid-grey
lines up, since engines put log E 0 in different places) or `status_a`
(unmixed into our dyes), so one engine's earlier stages meet the other's
later ones. Swapping stages like this shows which part of the model makes
a film look the way it does. Continuing from our own trace gives our own
render back exactly.

**Extra patches.** `--extra-patches FILE` adds patches after the
ColorChecker (`{"patches": [[name, [r, g, b]], ...]}`, sRGB on 0 to 255),
for checks against other published charts. They are rendered, traced and
written to the summary like the rest; the exposure match, saturation and
the mean difference to Fotufilm still use the ColorChecker alone.

**Athanor 2027 vs Arctic 2026 (beta04), January 2027.** Both runs used the
same released packs (Starter 1.0.0, spektrafilm 1.0.0 and Negs stocks
0.23.0-1df3b85), with the default render settings and filters solved again
where needed. Both rendered 102 stock entries, passed all 30 saturation
order checks, and passed every check on the five starter stocks.

Arctic failed four grey checks and Athanor failed eight. Both flagged
crossover in Pro 160NS, Reala 100 and Superia 200, and mid-grey chroma in
Superia 1600. Athanor also put Superia 200 (2.07), Harman Phoenix 200
(2.28) and both copies of Portra 800 Push 2 (2.27) over the mid-grey
chroma limit of 2.0. The largest saturation change was Velvia 50 in
the Negs pack, from 1.16 to 1.21. This comparison did not run Fotufilm
or use starter 1.1.0.

A separate run with Athanor and starter 1.1.0 passed every check on its
five stocks, both on its own and alongside the other packs. Mid-grey
chroma matched starter 1.0.0 on Athanor to two decimal places for all
five stocks. The largest change was less than 0.00004 CIELAB chroma.

**What it found first (December 2026, Arctic 2026 beta04).**

- spektrafilm's own stocks and the starter pack pass the rules. Velvia 50
  (from Fotufilm) is the least saturated slide in the Negs pack and fails
  the order against every Provia 100F. Pro 160NS, Reala 100 and Superia 200
  (also from Fotufilm) print with strong crossover.
- Fotufilm renders the converted slides about 0.2 more saturated than we
  do, and Velvia 50 0.38 more (1.14 against 0.76), with the data sheets'
  order (Velvia 50, Provia, Astia). Its couplers add only about 0.05 and its
  auto levels nothing.
- The conversions copy Fotufilm's Status A curves as dye amounts. Fotufilm
  instead unmixes each colour's Status A densities into dye amounts, which
  takes out the dyes' unwanted absorptions the way a real slide's
  interlayer effects do. With `pixel`, Velvia 50 goes to 1.10, Kodachrome
  200 to 1.09 and Agfachrome 200 to 1.06 (Fotufilm 1.16, 1.03, 1.06). With
  `grey` almost nothing changes, so the curves alone cannot fix it.
  spektrafilm's own slides already carry dye amounts and should not be
  unmixed.
- Without the slide view gain, every slide's white comes out about 10 L*
  darker than Fotufilm's (about 81 against 92), spektrafilm's own Provia
  included: the match has to over-expose a slide shown as it is. With the
  gain, the greys come within about 1 to 4 L* of Fotufilm's and every
  slide is more saturated (Velvia 50 0.91, Provia 1.05), but Astia 100F
  (1.08) now passes Provia, against its data sheet. Velvia 50 still fails
  the order: the gain fixes the tone, not the conversion's colour.

- Correction: those Fotufilm figures read its Display P3 output as sRGB.
  Read as P3, Fotufilm is more saturated across the board (Velvia 50 1.35,
  Provia 1.17, Astia 1.09, Ektachrome 1.37, Kodachrome 64 1.31), about 6
  ΔE00 from ours on average. The order and the conclusions about where
  Velvia loses colour still hold; the size of the gap grew.

**Adding a rule.** Add it to `order` in `xtask/film-check.json` with a
source a reader can follow. A rule we cannot source does not belong here:
the point is that a failure means the data is wrong, not that it differs
from someone's taste.
