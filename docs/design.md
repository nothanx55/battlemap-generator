# Battlemap Generator: Design Proposal

Status: draft for approval. Nothing here is built yet.

## 1. The look

Goal: maps that look like Floorplan Generator's, at full asset resolution.

### 1.1 Floors (terrain)
- Each square has one floor texture, tiled seamlessly across squares, so large textures (512 px) span several squares the way they do now.
- **Blending between floor types**: where two floors meet, the border is a noisy, wobbly line instead of a hard square edge. Two settings per texture, chosen in an attributes panel (no filename codes):
  - **Straightness 1–4**: how far the border may wander from the grid line (4 = perfectly straight, for tiles, roads and floors inside buildings).
  - **Fuzziness 1–4**: how soft the transition is (1 = crisp, 4 = wide and soft).
  - The noise is seeded by map position, so a map always looks identical each time it is opened or exported.

### 1.2 Walls
- Walls sit on the edges between squares (thin walls) or fill whole squares (thick walls), as now. Diagonal walls and cut corners are supported.
- A texture is marked as a wall in its attributes panel, along with options carried over from the old filename codes: black border, never shaded, casts no shadow, reduced wall shade.
- Wall roughness follows its own straightness/fuzziness settings, so cave walls are ragged and marble walls are clean.

### 1.3 Shadows and light
- Only **walls and elevation changes** cast shadows, as in the original. Shadows on trees, statues and similar objects stay baked into your art.
- Two styles, as now:
  - **Dungeon**: shadows fall inward from every wall.
  - **Outdoor**: shadows fall in one direction, with an adjustable angle.
- **Shadow strength**: 0–100, default 65. **Wall light glow**: 0–100, default 50. Both are adjustable per map.
- Shadows are computed once per map region and cached. They redraw only when walls change, not on every frame.

### 1.4 Elevation and planes (two separate things)
- **Elevation** (−3 to +3) is a height per square.
  - Where heights differ, the app draws cliff edges, and lower ground is shaded darker and higher ground brighter, as in the original.
  - In the old program, height was tied to the floor type, so changing it meant re-picking the texture square by square. Here it is its own layer:
    - an **elevation brush** (any brush size, or a rectangle) raises or lowers everything under it, whatever the floor;
    - textures are never touched.
  - **Elevation also works in scheme rooms and foundations**, so the generator can produce raised plazas, sunken pits, hills and so on.
- **Planes** are separate whole maps stored in one file, such as an upper floor of a building (Konoso Palace has two). They get a plane list with add, rename, reorder and switch.

### 1.5 Placed objects (icons)
- Drawn at their **original resolution**, scaled smoothly on screen and never shrunk to 64 px per square in exports.
- Every icon gets a **very soft black glow** around its outline, so it sits into the floor. Glow strength and size are global settings, and each icon can turn it off.
- Per-icon options are carried over as visible toggles:
  - low or long shadow;
  - door (drawn over walls);
  - carpet (drawn under everything);
  - above or below walls;
  - mirror, colour filter, snap to grid, chance of appearing (for scheme rooms).
- Default size and settings per icon file are remembered, like the old program's icon defaults. These are imported from your existing defaults file.

## 2. Speed on low-end PCs

- **Graphics vs memory**: one settings page with three presets plus manual sliders:
  - Low: small textures on screen, small graphics memory budget.
  - Balanced.
  - High: full resolution live.
- **Exports**: always use full resolution. The map is rendered in tiles and streamed to the image file, so even a 10,000 px export works on a basic laptop.
- **Quick startup**: the icon library is indexed in the background and thumbnails are cached on disk. Opening the app doesn't load 22,000 full images.
- **Redraw only on change**: no CPU or graphics use while you aren't doing anything.

## 3. The generator

Same model as now, so existing schemes keep working:
- **Foundation**: one per scheme. It sets the map size, the background floor and the starting keys.
- **Keys**: each key *n* spawns a room carrying key *n*, aligned on it. Rooms can carry more keys, so generation spreads outward.
- **High-priority keys** always get their room: they are placed first, so nothing can crowd them out. **Unique keys** never link to the same room twice.
- **Rarity**: Common, Uncommon, Rare, plus the Unique variants (at most once per map).
  - **Fixed**: in the old program, Uncommon felt like a ~5% chance and Rare almost never appeared, so in practice only Common rooms spawned.
  - New defaults are relative weights: Common 100, Uncommon 60, Rare 25. So an Uncommon room is a bit less likely than a Common one, not twenty times less.
  - The weights are adjustable per scheme, and any room can be given its own custom weight.
  - The room list shows each room's actual chance as a percentage next to its name.
- **Unique number**: only one room per number per map.
- **Rotation and mirroring** are automatic unless a room is rotation immune.
- **Blocked squares** stay clear. Optionally, the app can add a margin around every room automatically.
- **Foundation settings**: max overlap, min/max floor share, tunnel and corridor dead-end removal.
- **Every generation has a seed number**: the same seed always gives the same map. You can re-roll one room without regenerating everything.
- **The scheme editor** has a "preview here" button, so you don't need to switch editors.

## 4. Importing your existing work
- **Maps (.illf)**:
  - Floors, walls and planes/levels, by name.
  - Objects with position, angle and size, matched by content fingerprint, so renamed files are still found.
- **Schemes (.doer)**: rooms, rarity, keys, high-priority keys, blocked squares, room and foundation settings, and objects with their chance of appearing.
- **Not lost**: unknown markers are kept unchanged.
- **Missing files**: anything that can't be found is listed, with an option to point to its replacement.
- **Testing**: all 55 sample maps and 6 sample schemes already read correctly. They will become automatic tests.

## 5. Build order
1. **App shell and asset library**: folders, background indexing, thumbnails, the attributes panel for floors and icons.
2. **Map view and editing**:
   - painting, walls and icons;
   - undo/redo and saving (a new open format with relative paths);
   - PNG export.
3. **The look**: blending, wall shadows, cliffs, icon glow, quality presets.
4. **Importer** for .illf and .doer.
5. **Scheme editor and generator.**
6. **Foundry VTT wall export** (high priority). Walls first:
   - Doors are left as open gaps by default, so you can draw animated doors in Foundry yourself.
   - Automatic door export comes later, as an option.
7. **Extras**: Universal VTT export, printing, black-and-white mode.

## 6. Decisions
- Default export resolution: **64 px per square**, adjustable per export.
- Virtual tabletop: **Foundry**. Wall export is critical; door export comes later.
- Rarity: **new adjustable weights** (see section 3), not the old odds.
