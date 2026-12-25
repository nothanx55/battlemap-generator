# District wall export (.bmap)

Turns the campaign's battlemap pages into Battlemap Generator maps (`.bmap`) you can open and edit. The pages are the 100 × 100 m city and village maps with numbered plots and blueprints, plus the adventure sites.

For each map you get:

- `NAME.bmap`: one level per plane (Ground floor, Upper floor, Upper floor 2, …, Cellar). It has walls on square edges, solid wall squares, placeholder floors and the elevation layer.
- `NAME_preview_N.png`: each level, drawn from the written `.bmap`. Each texture is a flat colour, lighter or darker by height. Solid squares are dark and empty squares black.
- `NAME_report.txt`: the materials used, what was snapped to the grid, and notes, plot by plot.

Only walls are exported: building outer walls, room walls, yard walls and fences, and town walls and palisades. Doors, windows, furniture and text are left for you to place. 1 square = 1 m.

## Running it

It needs Node.js, and Python 3 with Pillow for the previews.

```sh
python tools/district_export/export_district.py SRC_DIR PAGE OUT_DIR
```

`SRC_DIR` is the folder with the page's JS data. `PAGE` names the page:

| PAGE | Page | Files read | Maps written |
|---|---|---|---|
| `gs` | Great Square | `render.js`, `plans*.js`, `main.js` | `gs` |
| `d2`, `d3`, `d4` | Lower Town, wall ring, Heltau Gate | `templates.js`, `common.js`, `PAGE.js`, `shell.html` (and `d4_elev.js`) | `d2`, `d3`, `d4` |
| `ras` | Rășinari | same, with `ras_elev.js` | `ras` |
| `ca` | Curtea de Argeș | same, with `ca_elev.js` and `MAPS` | `ca_surface` (100 × 100), `ca_under` (60 × 36) |
| `rv` | Râmnicu Vâlcea | `rv_elev.js`, `rv.js` with `SITE.maps` | `rv_town`, `rv_court` |
| `sp` | Solomonar's Peak | `maps.js`, `sp.js` with `SPMAPS` and `ADV.P` | `sp_lower`, `sp_upper` |

The data is evaluated the way the page evaluates it, and nothing about the layouts is hard-coded. After the maps are edited, run the same command again.

| Option | What it does |
|---|---|
| `--solid-doors` | Keeps walls closed at doors and archways. By default they are left as gaps, which show where the doors go. Secret doors and windows always stay wall. |
| `--texture floor.KIND=PATH` / `wall.KIND=PATH` / `mat.MATERIAL=PATH` | Uses another texture reference (see the tables below). Repeatable. |
| `--void-solid` | Makes Solomonar's Peak cloud squares solid as well. |
| `--no-preview` | Skips the preview pictures. |
| `--illf` | Deprecated. Also writes Floorplan Generator `.illf` files (see the end of this page). |

## Textures in Battlemap Generator

A `.bmap` refers to each texture by a path inside a terrain folder of your library. The app finds a file by that path first, and then by its file name alone.

The exporter uses descriptive placeholder names under `District export/`, such as `District export/Walls/Limewashed daub wall.png`. No such files ship with the app, so when you open a map they show as missing. In the missing-textures window, point each name at one of your own textures. Each name is one palette entry, so this changes every wall or floor of that kind in the map at once.

You can also put files with these names in your library, or pass `--texture mat.daub="(A) Walls/My daub__w.png"` to refer to your own file directly.

**Walls by building material:**

| Material | Texture | Used for |
|---|---|---|
| stone | `Walls/Stone wall` | Saxon houses, towers, churches, cellars |
| daub | `Walls/Limewashed daub wall` | white wattle-and-daub peasant houses |
| wattle | `Walls/Wattle fence` | wattle huts and folds; yard fences round daub, timber and wattle houses |
| timber | `Walls/Log and plank wall` | log houses, barns, sheds, wooden churches, palisades |
| brick | `Walls/Brick wall` | brick churches and palaces where the plan says brick |
| tent | `Walls/Tent cloth` | tents and pavilions |
| ice | `Walls/Ice wall` | the ice cave |
| rail | `Walls/Porch rail` | porch rails, where a plan marks one |
| any other name | `Walls/Unknown material` | listed in the report |

**Other walls:**
- Partitions inside stone or brick houses use `Walls/Timber partition`. Partitions in other houses use the house's material.
- Yard walls of stone or brick plots use `Walls/Stone yard wall`.
- Masonry town walls use `Walls/Town wall`, as thin walls or solid squares.

**Floors:**

| Floors | Kinds |
|---|---|
| Town and buildings | `Cobblestones` (street), `Packed earth`, `Yard earth`, `Wooden floor` (rooms), `Porch planks`, `Flagstones` (vaults), `Garden beds` |
| Ground cover | `Grass`, `Forest floor`, `Rough slope`, `Bare rock`, `Ash and cinders`, `Rubble`, `Cave floor`, `Water` |
| Mountain | `Alpine meadow`, `Dwarf pine`, `Scree`, `Snow`, `Ice`, `Hail-stones`, `Mountain path`, `Crag rock`, `Cloud drop` |

All floor names are under `District export/Floors/`.

## Which material a building gets

1. **An explicit `mat` on the plot, the floor or the plan.**
   - It can be a short name (`daub`, `wattle`, `log`, `timber`, `stone`, `brick`).
   - Or it can be a description such as Rășinari's "Log walls plastered with clay and limewashed white, on a low fieldstone plinth".
   - In a description, limewashed walls count as daub, because they look white. Otherwise the first material word counts.
   - What a house stands on is ignored, such as a fieldstone sill, stone pads or a stone cellar.
2. **The first material word in the plan's label.** For example, "Timber church" gives timber and "Court church (stone)" gives stone.
3. **The kind of building:**

   | Kind of building | Material |
   |---|---|
   | tents, pavilions, wagons | tent |
   | barns, sheds, stables, folds, pens, mills, huts | timber |
   | churches, chapels, towers, gates, palaces, monasteries, and the Saxon plans (burgher, craft, tenement, tavern, guild, warehouse) | stone |
4. **The page default:**

   | Page | Default |
   |---|---|
   | everything on an underground map | stone |
   | Great Square, Lower Town and wall ring | stone |
   | Solomonar's Peak | timber (log huts) |
   | Rășinari, Heltau Gate, Râmnicu Vâlcea and Curtea de Argeș | limewashed daub |

Cellars are stone unless the plan names their material. Town walls are stone, except Rășinari's palisade and any wall labelled palisade, stockade or fence, which are timber. Dashed fences are wattle.

## How the layout becomes the map

- **Plots.**
  - Each blueprint is turned and mirrored as on the page (the page's own `getFloors`/`FM`), then placed on its map rectangle.
  - Room outlines (not yards, water or cave rooms), building outlines and outline polygons become walls. So do yard walls and the Great Square plot walls.
- **Levels.**
  - A plot's first floor goes on the ground plane, unless its name says it is underground.
  - Later floors go on the upper floors in order, or on the cellars if their name says cellar, vault, crypt, pit and so on.
  - On a map that is itself underground (the Undercroft), everything is on one plane.
- **Porches (prispă).** A room of kind `p`, or with `{porch:true, elev:1}`, is `Porch planks` floor with no walls of its own, so its open side stays open. Only `rail:true` (or a list of sides) adds a rail edge.
- **Elevation.** Each square's level (−3..+3) goes into the `.bmap` `elevation` layer, and the app draws the steps and cliffs. Heights come from:
  - the map's `elev` rows, or a `PAGE_elev.js` next to the data (`RAS_ELEV`, `PAGE_ELEV`, `ELEV_CA`, …), with character code − 51 = level;
  - porches (their `elev`, by default +1);
  - plinths (`plinth: 1` raises a plan's ground-floor rooms).

  These are combined by taking the higher value, so nothing is counted twice.
- **Town walls.**
  - Walls 1 m wide or more become solid squares.
  - Thinner walls become thin walls on square edges.
  - A 1 m wall drawn centred on a grid line becomes a thin wall on that line.
  - Diagonal pieces become a staircase of edges.
- **Off the grid.** Any coordinate off the grid is rounded to the nearest edge (halves round up). The report lists every snapped, diagonal or thin-made piece.
- **Solomonar's Peak.**
  - Every square gets the floor of its terrain code.
  - Crag squares (`x`) are solid.
  - Cloud squares (`v`, where the mountain falls away) are `Cloud drop` floor at their low level, not solid, because a drop is not a wall. `--void-solid` makes them solid.
  - Cliffs are elevation steps, not walls. Only the huts and cells have walls.
- **Checking.** Each written `.bmap` is read back and compared square by square: floor, walls, height and solid flag. The same files load with bm-core's `Map::load` with no repairs.

## Floorplan Generator (.illf), deprecated

`--illf` also writes `.illf` maps: one file with a plane per level, plus one file per level. Every placeholder name is replaced by a Floorplan Generator built-in stand-in, listed in `ILLF_BUILTIN` in the script. Each file is checked by reading it back through `research/illf.py`.

These files have no elevation, and the header bytes are not known. `--template FILE` copies them from a map that Floorplan Generator saved. This path is no longer developed.
