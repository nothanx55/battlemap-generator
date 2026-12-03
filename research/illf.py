"""Reader for Floorplan Generator (.illf) map files -- research version.

Format notes (reverse-engineered from the user's own saved maps, for import):
  * Numbers are little-endian. Text is XOR'd with 0x4F, terminated by 0x4F (a XOR'd zero).
  * Header: u32 magic, u32 version, 4 bytes, u16 number of extra planes (levels) at 12.
  * Then for each plane: name text, i32, u16 width, u16 height, grid, end marker a8 ff.
  * Grid: (width+1) x (height+1) cells, stored column by column. Each cell:
      u16 terrain index, 4 x u16 edge terrains (0xFFFF = none), u16 count,
      then count x 8-byte "special" entries.
  * Cell terrain value v: v < builtin_count -> BUILTIN[v]; else terrains[v - builtin_count].
  * Terrain table: entries of (name text, path text, i32, i32 flags, i32 elevation -3..+3).
      The same texture appears once per elevation it is used at.
      flags: 1 = wall, 4/8/1024 = straightness 2/3/4, 256 = fuzziness 1.
  * Icons: i32 last index (-1 = none), then per icon: i32 library index, name text, 36 bytes:
      0  x (6-byte fixed 32.16), 6 y (same), 12 angle in degrees (same),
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
    extra_planes, = struct.unpack_from('<H', r, 12)
    o = 14
    planes = []
    for p in range(extra_planes + 1):
        pname, o = _text(r, o)
        pval, w, h = struct.unpack_from('<iHH', r, o)
        if not (0 < w <= 2000 and 0 < h <= 2000): raise ValueError('bad size %dx%d' % (w, h))
        o += 8
        W, H = w + 1, h + 1
        grid = [[None] * H for _ in range(W)]
        for i in range(W * H):
            t, a, b, c, d, n = struct.unpack_from('<6H', r, o)
            if n > 64: raise ValueError('bad cell at %d' % o)
            o += 12
            specials = [r[o + k * 8:o + k * 8 + 8] for k in range(n)]
            o += 8 * n
            grid[i // H][i % H] = dict(t=t, edges=(a, b, c, d), specials=specials)
        if r[o:o + 2] != b'\xa8\xff': raise ValueError('no plane end marker at %d' % o)
        o += 2
        planes.append(dict(name=pname, value=pval, width=w, height=h, grid=grid))
    # u32 ?, u32 last built-in terrain index, u32 last terrain index
    _, nb, total = [v + 1 for v in struct.unpack_from('<iii', r, o)]
    o += 12
    terrains = []
    for _ in range(total - nb):
        tn, o = _text(r, o)
        tp, o = _text(r, o)
        a, flags, variant = struct.unpack_from('<iii', r, o)
        terrains.append(dict(name=tn, path=tp, flags=flags, elevation=variant, a=a))
        o += 12
    count, = struct.unpack_from('<i', r, o)
    if not -1 <= count <= 200000: raise ValueError('bad icon count %d' % count)
    o += 4
    icons = []
    for _ in range(count + 1):  # stored as last index; -1 = no icons
        idx, = struct.unpack_from('<i', r, o)
        o += 4
        nm, o = _text(r, o)
        f = r[o:o + 36]
        o += 36
        icons.append(dict(index=idx, name=nm, x=_fx(f, 0), y=_fx(f, 6), angle=_fx(f, 12),
                          scale_raw=struct.unpack_from('<H', f, 18)[0],
                          flags=struct.unpack_from('<I', f, 28)[0],
                          colour=struct.unpack_from('<i', f, 32)[0],
                          hash=struct.unpack_from('<I', f, 24)[0], raw=f))
    return dict(builtin_count=nb, planes=planes, name=planes[0]['name'], width=planes[0]['width'],
                height=planes[0]['height'], grid=planes[0]['grid'], terrains=terrains, icons=icons, tail=r[o:])


def fingerprint(data):
    """Floorplan Generator's content fingerprint of an icon file (stored per placed icon).
    It depends only on the file's bytes, so renamed icons can still be found by it."""
    h = 0
    for i, x in enumerate(data, 1):
        h = ((h << 6) | (h >> 26)) & 0xFFFFFFFF
        h ^= x
        h = (h + (((x + 1) * i) << 8)) & 0xFFFFFFFF
    return h
