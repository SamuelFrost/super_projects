#!/usr/bin/env python3
"""Keep the pointer-lock cursor on the desktop when the canvas is letterboxed.

KasmVNC 1.5.2 draws its own cursor while the browser pointer is locked.
`Cursor.move()` places that cursor with `position: fixed`, so it expects
viewport coordinates. `_handleMouse()` calls it for every locked event,
including the click, with the position inside the desktop canvas and without
the canvas origin.

The relative-pointer `mousemove` branch adds `getBoundingClientRect()` before
the same call. A click therefore draws the cursor short by the canvas offset,
and the next move puts it back. Pointer lock without relative pointer never
reaches that branch, so the cursor stays short for the whole lock. The gap is
visible when the desktop does not fill the browser window.

The early call now adds the same origin. Both locked paths then agree.
"""

import pathlib
import sys

OLD = "this._cursor.move(t.x,t.y)"
NEW = "this._cursor.move(t.x+this._canvas.getBoundingClientRect().left,t.y+this._canvas.getBoundingClientRect().top)"

bundles = sorted(pathlib.Path("/usr/share/kasmvnc/www/assets").glob("ui-*.js"))
if len(bundles) != 1:
    print(f"Expected one KasmVNC UI bundle, found {bundles}", file=sys.stderr)
    sys.exit(1)

bundle = bundles[0]
source = bundle.read_text()
count = source.count(OLD)
if count != 1:
    print(f"{bundle} contains the pointer-lock cursor move {count} times", file=sys.stderr)
    sys.exit(1)

bundle.write_text(source.replace(OLD, NEW, 1))
print(f"Patched {bundle}")
