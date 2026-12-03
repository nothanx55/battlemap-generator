"""Reader for Floorplan Generator scheme (.doer) files -- research version.
Layout taken from the program's own save routine (see illf.py for shared conventions).
  Header: u32 magic 0x8720e1, u32 version, u32 last built-in terrain index,
          u32 last terrain index, terrain table (as in .illf), i32 last room index.
  Room:   name text; u16 ?, u16 width, u16 height, u16 background terrain;
          squares (u16 x, u16 y, u16 terrain) for squares differing from the background, end 0xFFFF;
          edges (u16 x, u16 y, 4 x u16 edge terrain), end 0xFFFF;
          specials (u16 x, u16 y, u16 slot, u32 code, u32 value), end 0xFFFF;
          properties (u32 code, u32 value) pairs, end 0xFFFFFFFF;
          i16 last icon index, icons (name text, x, y, angle, scale as 6-byte fixed,
          u16 chance of appearing %, u32 content fingerprint, u32 flags); end marker u16 0xFFB3.

Meanings (from the program's own room-info panel, labels and the user's schemes):
  rarity (u16 after the name): 0 Common, 1 Uncommon, 2 Rare, 10 Common Unique,
      11 Uncommon Unique, 12 Rare Unique, 20 Foundation.
  square specials: 10001 key (value = key number), 10002 blocked, 10024 key variant
      (probably high-priority key; value = key number), 10003 / 10004 / 20000 not yet confirmed
      (10003/10004 are handled next to the "Monster String" setting).
  room properties: 10019 rotation immune, 10023 unique number, 10015 max overlap,
      10016 min floor part, 10017 max floor part, 10021 tunnel dead-end removal %,
      10022 corridor dead-end removal %, 10011 unknown.
"""
RARITY = {0: 'Common', 1: 'Uncommon', 2: 'Rare', 10: 'Common Unique', 11: 'Uncommon Unique',
          12: 'Rare Unique', 20: 'Foundation'}
import struct
from illf import _text

def _fx(r, o):
    return int.from_bytes(r[o:o + 6], 'little', signed=True) / 65536

def read(path):
    r = open(path, 'rb').read()
    magic, ver, nb, total = struct.unpack_from('<Iiii', r, 0)
    if magic != 0x8720e1: raise ValueError('not a scheme file')
    nb, total = nb + 1, total + 1
    o = 16
    terrains = []
    for _ in range(total - nb):
        tn, o = _text(r, o); tp, o = _text(r, o)
        a, flags, variant = struct.unpack_from('<iii', r, o); o += 12
        terrains.append(dict(name=tn, path=tp, flags=flags, elevation=variant))
    nrooms, = struct.unpack_from('<i', r, o); o += 4
    rooms = []
    for _ in range(nrooms + 1):
        name, o = _text(r, o)
        u0, w, h, bg = struct.unpack_from('<hhhH', r, o); o += 8
        squares = []
        while struct.unpack_from('<H', r, o)[0] != 0xFFFF:
            squares.append(struct.unpack_from('<HHH', r, o)); o += 6
        o += 2
        edges = []
        while struct.unpack_from('<H', r, o)[0] != 0xFFFF:
            edges.append(struct.unpack_from('<HH4H', r, o)); o += 12
        o += 2
        specials = []
        while struct.unpack_from('<H', r, o)[0] != 0xFFFF:
            specials.append(struct.unpack_from('<HHHII', r, o)); o += 14
        o += 2
        props = []
        while struct.unpack_from('<I', r, o)[0] != 0xFFFFFFFF:
            props.append(struct.unpack_from('<II', r, o)); o += 8
        o += 4
        nic, = struct.unpack_from('<h', r, o); o += 2
        icons = []
        for _ in range(nic + 1):
            nm, o = _text(r, o)
            x, y, ang, sc = (_fx(r, o + 6 * k) for k in range(4)); o += 24
            chance, fp, flags = struct.unpack_from('<HII', r, o); o += 10
            icons.append(dict(name=nm, x=x, y=y, angle=ang, scale=sc, chance=chance, hash=fp, flags=flags))
        end, = struct.unpack_from('<H', r, o); o += 2
        if end != 0xFFB3: raise ValueError('room %r: bad end marker at %d' % (name, o))
        rooms.append(dict(name=name, rarity=u0, width=w, height=h, background=bg, squares=squares,
                          edges=edges, specials=specials, props=props, icons=icons))
    return dict(builtin_count=nb, terrains=terrains, rooms=rooms, tail=r[o:])
