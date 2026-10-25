# plugins

Plugins, each hosted at a Client.

- `cli`: the cli buffer: a typed line in a region of its own, run by
  `exec.line` as the process cli runs it. `clients/sh` owns line editing
  and declaration-based completion.
- `explorer`: a Container listed in a Buffer, with the keys that
  walk it.
- `markdown`: the looks a `.md` draft's constructs are, served over
  the Buffer to whoever draws it; it holds no region.
- [pairs](pairs/README.md): owned insert suffixes over the draft syntax view.
- `vim`: keys in, calls out, over the text and the cursor it holds.
