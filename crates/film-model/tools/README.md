<!-- SPDX-License-Identifier: GPL-3.0-only -->
# Tools

Both scripts need Python spektrafilm at commit `28bf883` (`experimental`)
and its environment. They run outside the build; nothing here is needed to
use or test the crate.

```sh
git clone https://github.com/andreavolpato/spektrafilm && cd spektrafilm
git checkout 28bf883
python -m venv venv && venv/bin/pip install -e .
```

- `oracle.py DATA OUT` writes the reference vectors (run from
  `tests/vectors`: `venv/bin/python ../../tools/oracle.py
  /path/to/spektrafilm/src/spektrafilm/data .`). It takes about 10 s.
  Add `--diffusion-only` to regenerate just the camera diffusion samples.
- `gen_colour_data.py` rewrites `src/colour/tables.rs` from colour-science.

The four Gaussian widths in `src/diffusion.rs` are shared across RGB.
To reproduce the fit, evaluate spektrafilm's
`diffusion_filter_radial_profile` at 512 log-spaced radii from 0.1 to
10,000 µm. Fit each channel's density times `2πr²` with four normalized
Gaussians, dividing residuals by `(0.04 + target)^0.25` before least
squares. Constrain the weights to be positive and normalize them per
channel. The center residual is the radial profile at zero minus the fit
at zero.
