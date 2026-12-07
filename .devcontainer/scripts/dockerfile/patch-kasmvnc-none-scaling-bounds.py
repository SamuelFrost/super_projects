#!/usr/bin/env python3
"""Keep Scaling Mode None from dropping the desktop framebuffer.

KasmVNC 1.5.2's web client stores a screen box on each display. Rectangle
routing keeps a framebuffer update when it touches that box. The box's right
and bottom (`x2`, `y2`) are written by `getScreenSize()`, and the client calls
`getScreenSize()` from `_updateScale()` only when `scaleViewport` is on.

Local Scaling sets `scaleViewport`. Remote Resizing sets it too: the
`resizeSession` setter turns `scaleViewport` on. Scaling Mode None leaves
`scaleViewport` off, so a fresh page never writes `x2` and `y2`. They stay 0.
Every update that is not on the top or left edge is then discarded, and the
canvas stays black except for that edge. Switching from Remote Resizing to
None and reloading is the usual way to get there, because Remote Resizing had
already filled the box in, and only a new page starts from 0.

`viewportChangeSize()` runs for every mode when the framebuffer size arrives.
It records `serverWidth` and `serverHeight` and leaves `x2` and `y2` alone.
Recording the box there covers None without changing the scaling modes.
"""

import pathlib
import sys

OLD = "i.serverWidth=e,i.serverHeight=t,this.viewportChangePos(0,0),this._rescale(this._scale)"
NEW = "i.serverWidth=e,i.serverHeight=t,i.x2=i.x+e,i.y2=i.y+t,this.viewportChangePos(0,0),this._rescale(this._scale)"

bundles = sorted(pathlib.Path("/usr/share/kasmvnc/www/assets").glob("ui-*.js"))
if len(bundles) != 1:
    print(f"Expected one KasmVNC UI bundle, found {bundles}", file=sys.stderr)
    sys.exit(1)

bundle = bundles[0]
source = bundle.read_text()
count = source.count(OLD)
if count != 1:
    print(f"{bundle} contains the viewport size assignment {count} times", file=sys.stderr)
    sys.exit(1)

bundle.write_text(source.replace(OLD, NEW, 1))
print(f"Patched {bundle}")
