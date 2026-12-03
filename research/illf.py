"""Reader for Floorplan Generator (.illf) map files -- research version.

Format notes (reverse-engineered from the user's own saved maps, for import):
  * Numbers are little-endian. Text is XOR'd with 0x4F, terminated by 0x4F (a XOR'd zero).
  * Header: u32 magic, u32 version, ..., name text at 14, then u16 width, u16 height.
  * Grid: (width+1) x (height+1) cells, stored column by column. Each cell:
      u16 terrain index, 4 x u16 edge terrains (0xFFFF = none), u16 count,
      then count x 8-byte "special" entries.
  * Cell terrain value v: v < builtin_count -> BUILTIN[v]; else terrains[v - builtin_count].
  * Terrain table: entries of (name text, path text, i32, i32 flags, i32 variant).
      flags: 1 = wall, 4/8/1024 = straightness 2/3/4, 256 = fuzziness 1.
  * Icons: i32 count, then per icon: i32 library index, name text, 36 bytes:
      0  y (6-byte fixed 32.16), 6 x (same), 12 angle in degrees (same),
      18 u16 scale, 24 u32 name hash, 28 u32 flags, 32 i32 colour (-1 = none).
"""
import struct

# Floorplan Generator's 78 built-in terrains, in its internal order. Cell values below
# len(BUILTIN) refer to these; higher values refer to the file's own terrain table.
BUILTIN = ['mapgrass', 'mapshadeland', 'mapsavanna', 'mapsand', 'mapwaste', 'mapash', 'mapsnow', 'mapwater', 'mapdeep', 'mapblacksea', 'mapwater', 'mapfrozen', 'mapcave', 'maplava', 'mapstone', 'mapmarble', 'mapchess', 'mapcloud', 'mapflames', 'mapvoid', 'mapsewer', 'mapmurky', 'mapstonewall3', 'mapwoodfloor', 'mapearth', 'mapwoodwall', 'mapsky', 'mapcliff', 'mapdeadgrass2', 'mapwhite', 'mapdarkgrey', 'mapgrey', 'mapbwsea', 'mapbwfire', 'mapgrassdark', 'mapwhite', 'mapdots', 'mapstripes', 'mapbwdebris', 'mapcobble', 'maphexfloor', 'mapmudsnow', 'mapspacestructure2', 'mapspacecorridor2', 'mapbwspace1', 'mapbwcorridor1', 'mapwhite', 'mapgranite', 'mapstone2', 'mapbwlines', 'mapbwlines', 'mapblood', 'mapwhite', 'mapicewall', 'mapbwmushroom', 'mapstonewall4', 'mapdarkness', 'mapglitterwater1', 'mapglitterwater2', 'mapshallowsea2', 'mapsea2', 'mapdeepsea2', 'mapseafoam1', 'mapseafoam2', 'mapseafoam3', 'mapseafoam4', 'mapclifffloor', 'mapclifffloor2', 'mapcliff', 'mapgrass2', 'mapmossy1', 'mapmossydark1', 'mapmossybrown1', 'mapsandy1', 'mapcrackedmud1', 'mapbwmarblefloor1', 'mapford', 'mapfarm', 'mapfarmgreen']

def _text(r, o):
    e = r.index(b'\x4f', o)
    return bytes(b ^ 0x4F for b in r[o:e]).decode('latin1'), e + 1

def _fx(b, o):
    return int.from_bytes(b[o:o + 6], 'little', signed=True) / 65536

def read(path):
    r = open(path, 'rb').read()
    name, _ = _text(r, 14)
    w, h = struct.unpack_from('<HH', r, 31)
    W, H = w + 1, h + 1
    o = 35
    grid = [[None] * H for _ in range(W)]
    for i in range(W * H):
        t, a, b, c, d, n = struct.unpack_from('<6H', r, o)
        o += 12
        specials = [r[o + k * 8:o + k * 8 + 8] for k in range(n)]
        o += 8 * n
        grid[i // H][i % H] = dict(t=t, edges=(a, b, c, d), specials=specials)
    # 14-byte block: u32 ?, u16 ?, u32 last built-in index, u32 last terrain index
    nb, total = [v + 1 for v in struct.unpack_from('<ii', r, o + 6)]  # stored as last index
    o += 14
    terrains = []
    while True:
        try:
            tn, o2 = _text(r, o)
            tp, o3 = _text(r, o2)
        except ValueError:
            break
        if not tp.lower().endswith(('.png', '.tga', '.jpg')):
            break
        a, flags, variant = struct.unpack_from('<iii', r, o3)
        terrains.append(dict(name=tn, path=tp, flags=flags, variant=variant, a=a))
        o = o3 + 12
    count, = struct.unpack_from('<i', r, o)
    o += 4
    icons = []
    for _ in range(count):
        idx, = struct.unpack_from('<i', r, o)
        o += 4
        nm, o = _text(r, o)
        f = r[o:o + 36]
        o += 36
        icons.append(dict(index=idx, name=nm, y=_fx(f, 0), x=_fx(f, 6), angle=_fx(f, 12),
                          scale_raw=struct.unpack_from('<H', f, 18)[0],
                          flags=struct.unpack_from('<I', f, 28)[0],
                          colour=struct.unpack_from('<i', f, 32)[0]))
    assert len(terrains) == total - nb, (len(terrains), total, nb)
    return dict(builtin_count=nb, name=name, width=w, height=h, grid=grid, terrains=terrains, icons=icons, tail=r[o:])
