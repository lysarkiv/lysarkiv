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
- `gen_colour_data.py` rewrites `src/colour/tables.rs` from colour-science.
