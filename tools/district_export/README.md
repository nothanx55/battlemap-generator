# District wall export (.illf and .bmap)

Turns a district battlemap page (the 100 × 100 m city and village maps with numbered plots and
blueprints) into maps you can open and edit:

- `PAGE.illf`: a Floorplan Generator map with one plane per level (ground floor, upper floors, cellars).
- `PAGE_ground.illf`, `PAGE_upper1.illf`, … : the same levels as separate one-plane maps.
- `PAGE.bmap`: the same map for Battlemap Generator (this repository's app).
- `PAGE_preview_N.png`: each plane, read back from the written `.illf` by `research/illf.py` and
  drawn by `research/preview.py` with flat placeholder colours.
- `PAGE_report.txt`: what was snapped to the grid, plot by plot.

Only walls are exported: building outer walls, room walls, yard walls, and town walls and
palisades. Doors, windows, furniture and text are left for you to place. 1 square = 1 m.

## Running it

Needs Python 3 with Pillow (for the previews) and Node.js.

```sh
python tools/district_export/export_district.py SRC_DIR PAGE OUT_DIR [--template blank.illf]
```

- `SRC_DIR` is the folder with the page's JS data:
  - for the Great Square build: `render.js`, `plans*.js`, `main.js`;
  - for the other districts: `templates.js`, `common.js`, `PAGE.js` (and `shell.html`).
- `PAGE` is `gs` for the Great Square, or the data file name for the others (`d2`, `d3`, `d4`, `ras`).

The data is evaluated as the page evaluates it, so after the maps are edited, run the same
command again. Nothing about the layouts is hard-coded.

Options:

| Option | What it does |
|---|---|
| `--template FILE` | Copies the header and settings from a map saved by your Floorplan Generator. See "Uncertain parts of the format". |
| `--solid-doors` | Keeps walls closed at doors and archways. By default they are left as gaps, which show where the doors go. Secret doors and windows always stay wall. |
| `--texture floor.KIND=NAME` / `wall.KIND=NAME` | Uses another built-in texture. Repeatable. |
| `--no-split` | Skips the one-plane-per-file copies. |
| `--no-preview` | Skips the preview pictures. |

## How the layout becomes walls

- **Plots.** Each plot's blueprint is turned and mirrored exactly as on the page, then placed on its map rectangle.
  - Every wall rectangle becomes thin walls on square edges: room outlines (not yards, gardens or water), building outlines, yard walls, and the plot wall of the Great Square houses.
- **Levels.**
  - The first floor of a plot goes on the ground plane, unless its name says it is underground ("Below ground", "Crypt", …).
  - Later floors go on Upper floor, Upper floor 2, … in order, or on Cellar, Cellar 2, … if their name says cellar, vault, crypt, pit and so on.
- **Town walls.**
  - Walls 1 m wide or more become solid wall squares.
  - Thinner walls, palisades and fences become thin walls.
  - Diagonal pieces become a staircase of square edges. Each one is listed in the report.
- **Off the grid.** Any coordinate off the grid is rounded to the nearest square edge (halves round up), and each one is listed in the report.
- **Floors.** These only make the map readable: street, yard, interior, water and so on. Upper floors and cellars are dark grey outside the rooms in `.illf`, and empty in `.bmap`.

Textures are Floorplan Generator built-ins, so the `.illf` needs no terrain table and works in every install.

| Kind | Built-in | | Kind | Built-in |
|---|---|---|---|---|
| wall.outer / wall.outline | mapstonewall3 | | floor.street | mapcobble |
| wall.inner | mapwoodwall | | floor.interior | mapwoodfloor |
| wall.yard / wall.town (and solid town wall squares) | mapstonewall4 | | floor.yard / floor.paper | mapearth |
| wall.fence | mapwoodwall | | floor.vault | mapstone |
| | | | floor.water | mapwater |
| | | | floor.field / garden / forest / slope | mapgrass / mapgrass2 / mapgrassdark / mapdeadgrass2 |
| | | | floor.outside (upper floors and cellars) | mapdarkgrey |

To use your own textures, open the map in Floorplan Generator and use **R** (replace terrain, see `docs/ifg-reference.md`) to swap a built-in for your texture across the whole map. Each kind has its own built-in, so outer walls, inner walls and yard or town walls can be swapped separately. In Battlemap Generator the textures show as missing until Floorplan Generator's `data` folder is added to the library, or until you replace them there.

## Uncertain parts of the format

The `.illf` writer is the reverse of `research/illf.py`. The reader was worked out from saved maps; the writer was never checked against the program itself, because no sample map is in the repository. Every written file reads back square for square through `research/illf.py` and through `bm_core::illf::import`. These parts are not known:

- **Bytes 0–11 of the header** (magic number, version and 4 unknown bytes) and the **i32 stored with each plane**.
- **The i32 before the built-in terrain count**.
- **Whatever follows the icon list** (probably map settings).

Without `--template`, these parts are written as zeros and nothing. Floorplan Generator may refuse such a file. With `--template FILE`, they are copied from a map your copy of the program saved, along with its built-in terrain count. To make a template, start a new empty map in Floorplan Generator, save it as `blank.illf`, and pass `--template blank.illf`.

There are no checksums in the parts that are understood. The icon fingerprint (`ifghash.c`) is not needed, because no icons are written.
