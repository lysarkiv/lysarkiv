<!-- SPDX-License-Identifier: GPL-3.0-only -->
# Credits

- **spektrafilm** by Andrea Volpato,
  <https://github.com/andreavolpato/spektrafilm>, GPL-3.0. This crate is a
  port of its Python code (`experimental` branch, commit `28bf883`): the
  model, its defaults and its numerics. Every source file says so in its
  header.
- **spektrafilm's data** (profiles, presets, spectral tables, neutral print
  filters) by Andrea Volpato, CC BY-SA 4.0. The crate embeds none of it;
  callers pass it in. `tests/vectors/` holds outputs of Python spektrafilm
  computed from that data, so they are derived from it and stay under CC
  BY-SA 4.0: see `tests/vectors/README.md` and
  `tests/vectors/SPEKTRAFILM_LICENSE.txt`.
- **colour-science** (BSD-3-Clause), <https://www.colour-science.org>: the
  CIE 1931 colour matching functions, the CIE illuminants and light
  sources, the RGB colour space, CAT02, CAT16 and Oklab matrices in
  `src/colour/tables.rs`, generated from colour 0.4.7 by
  `tools/gen_colour_data.py`. Oklab is Björn Ottosson's.
- **Luma grain** (`GrainParams::luma`) is ours, written from a description
  of the idea (Negs's public release notes and #336's design), not from
  Negs's code.
- **Crosstalk development** (`Couplers::crosstalk_strength`,
  `Look::develop_crosstalk`) is our addition, not spektrafilm's, is off
  by default and is only used in the lab. It and the helpers `couplers::status_a` and
  `Plan::neutral_status_a` use the Status A response from Hunt's table
  (The Reproduction of Colour, 6th ed., Table 14.1). The helpers
  `couplers::iso_visual` and `Plan::neutral_visual` are ours too; they
  weight by CIE illuminant A and the CIE 1931 y-bar the crate already
  carries, as ISO 5-3 defines visual density.
- The integer hash in `src/grain.rs` is Chris Wellons's `lowbias32`
  (public domain). The recursive Gaussian is Young and van Vliet's, as
  spektrafilm uses it.
