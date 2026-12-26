<!-- SPDX-License-Identifier: CC-BY-SA-4.0 -->
# Reference vectors

Derived from spektrafilm by Andrea Volpato
<https://github.com/andreavolpato/spektrafilm>
Licensed CC BY-SA 4.0 (`SPEKTRAFILM_LICENSE.txt`, unchanged).
Modified by the photo-workflow-lab contributors: these files are outputs of
Python spektrafilm (commit `28bf883`) run on spektrafilm's profiles,
presets and Arctic spectral table, written by `tools/oracle.py`. No
profile, table or photo is stored here.

- `core_input.npy`: 300 input colours (20 greys, 280 random ProPhoto
  colours); `core_<case>.npy`: Python's sRGB output with spatial and random
  effects off.
- `spatial_input.npy`: a 64 × 48 synthetic image; `spatial_<case>.npy`:
  Python's output with the spatial effects on (5 µm pixels), grain off.
- `diffusion.json` and `diffusion_*.npy`: samples from a synthetic Portra 400 scan with camera
  diffusion grades ⅛, ½ and 1 at preview and export pitches; other spatial
  effects and grain are off. Regenerate with `tools/oracle.py DATA OUT
  --diffusion-only`.
- `grain.json`: mean and standard deviation of the output per grey level
  with grain on (6 µm pixels).
- `neutral.json`: `solve_neutral_filter_shifts` results.
- `manifest.json`: the cases and the sha256 of every data file read.
