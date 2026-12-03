# Notes from running Illwinter's Floorplan Generator (v1.50)

Observed by hand, to guide our own interface and rendering. Ours should feel similar, not be a copy.

## Interface
- The map fills the whole window. Everything else floats over it.
- Top-left: a dark translucent panel showing the current tool, the active terrain or icon
  (name plus a small thumbnail), and the hints/hotkeys relevant to that tool.
- Right: a column of translucent tool buttons (Edge Paint, 1x1..5x5 Paint, Bucket Fill,
  Selection Rect, Put Icon, Text, Pan) plus File Menu / Settings. The active tool is highlighted blue-violet.
- Top centre: small plane/level tabs.
- F11 hides the whole interface.
- **T** opens "Active Terrain": a framed window with a thumbnail grid (name under each), grouped
  by folder under bright olive bars ("- Outdoor"), each with a darker "Walls" sub-group.
  Hovering tints a thumbnail and shows its full name in a box at the bottom. A click picks and closes it.
- **I** opens "Select Icon": the map is dimmed, folders are collapsed olive bars ("+ Items").
  Hovering shows a large preview on the left with the full name and size in squares.
  A click picks the icon and switches to Put Icon. Ctrl+I searches.
- Menus are framed windows with a small title tab; items are listed on parchment panels.

## Hotkeys
- d delete edge, e edge paint, w diagonal edge, r rectangle, t terrain, v cut corner, s no shadow
  for a square, y text, B bucket, R replace terrain, 0-5 brush size, right click = pick terrain.
- i icon, alt+b/d/t summon bush/door/tree, Delete removes the icon under the cursor,
  right click = pick that icon type, ctrl+right click = pick up (move) the icon.
- With an icon: x rotate 90 (shift+x sets step 30/45/90), alt+x random rotation, alt+z random scale,
  h / shift+h mirror, < under walls, > over walls, shift+s no shadow, c colour filter, g snap,
  ctrl+wheel rotate, alt+wheel resize.
- +/- set the elevation used while painting. Shift+G toggles the grid. Ctrl+S save, Ctrl+E quick export.

## Look
- Borders between floors with fuzzy terrains are torn, fractal edges (about 0.1-0.2 squares deep).
- Elevation: same texture, no lightening. The higher area gets a rough edge, and a soft dark
  shadow (about 0.15 squares wide) falls onto the lower ground.
- Edge walls are about 0.3 squares thick. The texture is sampled at map scale and turned 90 degrees on
  vertical walls, so it never stretches. At corners one wall runs through and the other stops
  against it (no overlap). A soft shadow falls on the floor beside walls.
- Icons cast a soft dark shadow, subtle, slightly offset, not a strong halo.
