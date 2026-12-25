#!/usr/bin/env python3
"""Turn a battlemap page (plots + blueprints, or an adventure site) into wall-only Battlemap
Generator maps (.bmap) you can edit. See README.md beside this script.

    python tools/district_export/export_district.py SRC_DIR PAGE OUT_DIR [options]

  SRC_DIR   folder holding the page's JS data (see extract_layout.js)
  PAGE      gs, d2, d3, d4, ras, ca, rv or sp
  OUT_DIR   where NAME.bmap, NAME_preview_N.png and NAME_report.txt go. A page with one map
            writes PAGE.*; a page with several writes PAGE_<map>.* (e.g. ca_surface, ca_under).

Walls go on square edges, textured by building material; anything off the grid is snapped and
listed in the report. Elevation, porches, plinths and solid squares go into the .bmap.

Options:
  --solid-doors     keep walls closed at doors and archways (default: leave a gap there).
  --texture floor.KIND=PATH | wall.KIND=PATH | mat.MATERIAL=PATH
                    refer to another texture (a path in your library's terrain folder).
  --void-solid      make the mountain maps' cloud squares solid too (default: floor).
  --no-preview      skip the preview pictures.
  --illf            deprecated: also write Floorplan Generator .illf files (--template FILE,
                    --no-split apply to these).
"""
import argparse, json, math, os, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
RESEARCH = os.path.join(HERE, '..', '..', 'research')
sys.path.insert(0, RESEARCH)
import illf  # noqa: E402  (the repository's reader: also the source of the built-in terrain order)

W = H = 100
EPS = 1e-6

# Textures, by what they stand for. In the .bmap they are references into your Battlemap Generator
# library (AssetRef.path, relative to a terrain folder; the app finds a file by this path, then by
# its file name alone). None of them ship with the app: open the map, and the missing-textures
# window lets you point each name at one of your own textures once, for the whole map. Or put
# files with these names in your library, or pass --texture floor.KIND=PATH / wall.KIND=PATH /
# mat.MATERIAL=PATH.
TEX = 'District export/'
FLOORS = {
    'street': 'Floors/Cobblestones', 'paper': 'Floors/Packed earth', 'yard': 'Floors/Yard earth',
    'interior': 'Floors/Wooden floor', 'vault': 'Floors/Flagstones', 'garden': 'Floors/Garden beds',
    'water': 'Floors/Water', 'field': 'Floors/Grass', 'grass': 'Floors/Grass', 'forest': 'Floors/Forest floor',
    'slope': 'Floors/Rough slope', 'outside': 'Floors/Solid ground', 'rock': 'Floors/Bare rock',
    'ash': 'Floors/Ash and cinders', 'ruin': 'Floors/Rubble', 'cave': 'Floors/Cave floor',
    'porch': 'Floors/Porch planks',
    # mountain terrain codes (Solomonar's Peak `ter` rows)
    'meadow': 'Floors/Alpine meadow', 'pine': 'Floors/Dwarf pine', 'scree': 'Floors/Scree', 'snow': 'Floors/Snow',
    'ice': 'Floors/Ice', 'hail': 'Floors/Hail-stones', 'path': 'Floors/Mountain path', 'crag': 'Floors/Crag rock',
    'void': 'Floors/Cloud drop',
}
WALLS = {
    'outer': 'Walls/Stone wall', 'outline': 'Walls/Stone wall', 'inner': 'Walls/Timber partition',
    'yard': 'Walls/Stone yard wall', 'town': 'Walls/Town wall', 'fence': 'Walls/Wattle fence',
}
# Wall texture by building material (see extract_layout.js material()). Each material has its own
# name, so one replacement swaps every wall of that material.
MATERIALS = {
    'stone': 'Walls/Stone wall',                  # masonry: Saxon houses, towers, churches, palaces
    'daub': 'Walls/Limewashed daub wall',         # white wattle-and-daub peasant houses
    'wattle': 'Walls/Wattle fence',               # bare woven wattle: fences, folds, pens
    'timber': 'Walls/Log and plank wall',         # logs, planks, timber framing
    'brick': 'Walls/Brick wall',
    'tent': 'Walls/Tent cloth',                   # felt and canvas
    'ice': 'Walls/Ice wall',
    'rail': 'Walls/Porch rail',                   # porch rails (prispă)
    'unknown': 'Walls/Unknown material',          # any other material name: listed in the report
}
for _t in (FLOORS, WALLS, MATERIALS):
    for _k in _t:
        _t[_k] = TEX + _t[_k] + '.png'

# --illf only (deprecated): the Floorplan Generator built-in standing in for each name above.
ILLF_BUILTIN = {TEX + k + '.png': v for k, v in {
    'Floors/Cobblestones': 'mapcobble', 'Floors/Packed earth': 'mapearth', 'Floors/Yard earth': 'mapearth',
    'Floors/Wooden floor': 'mapwoodfloor', 'Floors/Flagstones': 'mapstone', 'Floors/Garden beds': 'mapgrass2',
    'Floors/Water': 'mapwater', 'Floors/Grass': 'mapgrass', 'Floors/Forest floor': 'mapgrassdark',
    'Floors/Rough slope': 'mapdeadgrass2', 'Floors/Solid ground': 'mapdarkgrey', 'Floors/Bare rock': 'mapgranite',
    'Floors/Ash and cinders': 'mapash', 'Floors/Rubble': 'mapbwdebris', 'Floors/Cave floor': 'mapcave',
    'Floors/Porch planks': 'mapwoodfloor', 'Floors/Alpine meadow': 'mapgrass2', 'Floors/Dwarf pine': 'mapgrassdark',
    'Floors/Scree': 'mapstone2', 'Floors/Snow': 'mapsnow', 'Floors/Ice': 'mapfrozen', 'Floors/Hail-stones': 'mapmudsnow',
    'Floors/Mountain path': 'mapearth', 'Floors/Crag rock': 'mapcliff', 'Floors/Cloud drop': 'mapsky',
    'Walls/Stone wall': 'mapstonewall3', 'Walls/Timber partition': 'mapwoodwall', 'Walls/Stone yard wall': 'mapstonewall4',
    'Walls/Town wall': 'mapstonewall4', 'Walls/Wattle fence': 'mapstripes', 'Walls/Limewashed daub wall': 'mapwhite',
    'Walls/Log and plank wall': 'mapwoodwall', 'Walls/Brick wall': 'mapcrackedmud1', 'Walls/Tent cloth': 'mapsand',
    'Walls/Ice wall': 'mapicewall', 'Walls/Porch rail': 'mapbwlines', 'Walls/Unknown material': 'mapdots',
}.items()}


def builtin(name):
    return name if name in illf.BUILTIN else ILLF_BUILTIN.get(name, 'mapdots')


# When two walls share an edge, the first kind in this list decides its texture.
WALL_PRIORITY = ['town', 'outer', 'outline', 'yard', 'fence', 'inner', 'rail']
GAP_CUTS = {'outer', 'outline', 'inner', 'yard'}  # door gaps never cut town walls or fences


def snap(v):
    return math.floor(v + 0.5)


def off(v):
    return abs(v - snap(v)) > EPS


def plane_order(keys):
    def rank(k):
        if k == 'ground':
            return (0, 0)
        if k.startswith('upper'):
            return (1, int(k[5:]))
        return (2, int(k[6:]))
    return sorted(keys, key=rank)


def plane_name(k, ground='Ground floor'):
    if k == 'ground':
        return ground
    if k.startswith('upper'):
        n = int(k[5:])
        return 'Upper floor' + ('' if n == 1 else ' %d' % n)
    n = int(k[6:])
    return 'Cellar' + ('' if n == 1 else ' %d' % n)


def staircase(x1, y1, x2, y2):
    """Grid edges approximating a diagonal segment: a staircase of square edges hugging the line."""
    p, q = (snap(x1), snap(y1)), (snap(x2), snap(y2))
    dx, dy = x2 - x1, y2 - y1
    norm = math.hypot(dx, dy) or 1

    def dist(x, y):
        return abs((x - x1) * dy - (y - y1) * dx) / norm
    sx = (q[0] > p[0]) - (q[0] < p[0])
    sy = (q[1] > p[1]) - (q[1] < p[1])
    x, y = p
    edges = []
    while (x, y) != q:
        cand = []
        if x != q[0]:
            cand.append((dist(x + sx, y), 'x'))
        if y != q[1]:
            cand.append((dist(x, y + sy), 'y'))
        step = min(cand)[1]
        if step == 'x':
            edges.append(('h', min(x, x + sx), y))
            x += sx
        else:
            edges.append(('v', x, min(y, y + sy)))
            y += sy
    return edges


def segment_edges(s, stats, what):
    """Square edges covered by a segment, snapping it to the grid. Edge ('v', x, y) is the west
    edge of square (x, y); ('h', x, y) its north edge."""
    x1, y1, x2, y2 = s['x1'], s['y1'], s['x2'], s['y2']
    if abs(x1 - x2) < EPS and abs(y1 - y2) < EPS:
        return []
    if abs(x1 - x2) < EPS:
        a, b = sorted((snap(y1), snap(y2)))
        if off(x1) or off(y1) or off(y2):
            stats[what + '_snapped'] += 1
            stats['log'].append('snapped %s (%s): x=%g, y %g..%g -> x=%d, y %d..%d' % (what, s['src'], x1, min(y1, y2), max(y1, y2), snap(x1), a, b))
        if a == b:
            stats[what + '_dropped'] += 1
        return [('v', snap(x1), y) for y in range(a, b)]
    if abs(y1 - y2) < EPS:
        a, b = sorted((snap(x1), snap(x2)))
        if off(y1) or off(x1) or off(x2):
            stats[what + '_snapped'] += 1
            stats['log'].append('snapped %s (%s): y=%g, x %g..%g -> y=%d, x %d..%d' % (what, s['src'], y1, min(x1, x2), max(x1, x2), snap(y1), a, b))
        if a == b:
            stats[what + '_dropped'] += 1
        return [('h', x, snap(y1)) for x in range(a, b)]
    stats[what + '_diagonal'] += 1
    stats['log'].append('diagonal %s (%s): (%g,%g)-(%g,%g) -> staircase' % (what, s['src'], x1, y1, x2, y2))
    return staircase(x1, y1, x2, y2)


def in_poly(x, y, pts):
    inside = False
    n = len(pts)
    for i in range(n):
        (ax, ay), (bx, by) = pts[i], pts[(i + 1) % n]
        if (ay > y) != (by > y) and x < (bx - ax) * (y - ay) / (by - ay) + ax:
            inside = not inside
    return inside


def thick_cells(pts, t):
    """Squares whose centre lies within a polyline drawn t squares wide (mitred joins)."""
    cells = set()
    half = t / 2 + EPS
    for k in range(len(pts) - 1):
        (ax, ay), (bx, by) = pts[k], pts[k + 1]
        L = math.hypot(bx - ax, by - ay)
        if L == 0:
            continue
        ux, uy = (bx - ax) / L, (by - ay) / L
        lo = -t / 2 if k > 0 else 0          # extend into joins so corners close
        hi = L + (t / 2 if k + 2 < len(pts) else 0)
        if abs(ux) < EPS or abs(uy) < EPS:
            # Straight along the grid: exactly round(t) rows of squares, starting at the snapped
            # inner edge of the band, so a 3 m wall on a grid line is 3 squares, not 4.
            n = max(1, snap(t))
            if abs(uy) < EPS:   # horizontal
                a = min(ax + ux * lo, ax + ux * hi)
                b = max(ax + ux * lo, ax + ux * hi)
                j0 = snap(ay - t / 2)
                cells.update((i, j) for i in range(max(0, snap(a)), min(W, snap(b))) for j in range(max(0, j0), min(H, j0 + n)))
            else:               # vertical
                a = min(ay + uy * lo, ay + uy * hi)
                b = max(ay + uy * lo, ay + uy * hi)
                i0 = snap(ax - t / 2)
                cells.update((i, j) for j in range(max(0, snap(a)), min(H, snap(b))) for i in range(max(0, i0), min(W, i0 + n)))
            continue
        x0, x1 = int(min(ax, bx) - t), int(max(ax, bx) + t) + 1
        y0, y1 = int(min(ay, by) - t), int(max(ay, by) + t) + 1
        for i in range(max(0, x0), min(W, x1 + 1)):
            for j in range(max(0, y0), min(H, y1 + 1)):
                cx, cy = i + .5 - ax, j + .5 - ay
                along, across = cx * ux + cy * uy, abs(-cx * uy + cy * ux)
                if lo - EPS <= along <= hi + EPS and across <= half:
                    cells.add((i, j))
    return cells


class Plane:
    def __init__(self, key, base, ground_name='Ground floor'):
        self.key, self.name = key, plane_name(key, ground_name)
        self.elev = [[0] * H for _ in range(W)]             # -3..+3, .bmap only
        self.floor = [[base] * H for _ in range(W)]         # [x][y]
        self.painted = [[key == 'ground'] * H for _ in range(W)]
        self.solid = [[False] * H for _ in range(W)]
        self.wv = [[None] * H for _ in range(W + 1)]        # west edge of (x, y); x in 0..W
        self.wh = [[None] * (H + 1) for _ in range(W)]      # north edge of (x, y); y in 0..H
        self.wkind = {}

    def set_wall(self, e, kind, tex):
        o, x, y = e
        if o == 'v' and not (0 <= x <= W and 0 <= y < H):
            return False
        if o == 'h' and not (0 <= x < W and 0 <= y <= H):
            return False
        old = self.wkind.get(e)
        if old and WALL_PRIORITY.index(old) <= WALL_PRIORITY.index(kind):
            return True
        self.wkind[e] = kind
        (self.wv[x] if o == 'v' else self.wh[x])[y] = tex
        return True

    def clear_wall(self, e):
        o, x, y = e
        if self.wkind.get(e) in GAP_CUTS:
            del self.wkind[e]
            (self.wv[x] if o == 'v' else self.wh[x])[y] = None
            return True
        return False


def wall_texture(kind, mat, walls, mats, stats):
    """Texture of a wall of this kind on a building (or town wall) of this material."""
    if mat and mat not in mats:
        stats['log'].append('unknown material %r: %s used' % (mat, mats['unknown']))
        stats['materials'][mat] = stats['materials'].get(mat, 0)
        mat = 'unknown'
    masonry = mat in (None, 'stone', 'brick')
    if kind in ('outer', 'outline'):
        return mats[mat or 'stone']
    if kind == 'inner':                 # partitions in masonry houses are timber-framed
        return walls['inner'] if masonry else mats[mat]
    if kind == 'yard':                  # yard walls: masonry, or a wattle fence round a peasant yard
        return walls['yard'] if masonry else mats['wattle']
    if kind == 'town':
        return walls['town'] if masonry else mats[mat]
    if kind == 'fence':
        return mats[mat or 'wattle']
    if kind == 'rail':
        return mats['rail']
    return walls.get(kind, mats['stone'])


def paint(p, f, floors, stats):
    if f['kind'] not in floors:
        stats['log'].append('unknown floor kind %r (%s): painted as %s' % (f['kind'], f['src'], 'interior' if f['src'].startswith('plot') else 'street'))
    tex = floors.get(f['kind'], floors['interior' if f['src'].startswith('plot') else 'street'])
    if 'rect' in f:
        x, y, w, h = f['rect']
        if any(off(v) for v in (x, y, x + w, y + h)):
            stats['fill_snapped'] += 1
        cells = ((i, j) for i in range(max(0, snap(x)), min(W, snap(x + w))) for j in range(max(0, snap(y)), min(H, snap(y + h))))
    else:
        cells = ((i, j) for i in range(W) for j in range(H) if in_poly(i + .5, j + .5, f['poly']))
    for i, j in cells:
        p.floor[i][j] = tex
        p.painted[i][j] = True
        p.solid[i][j] = False
        if f.get('elev') is not None:   # porches: raised floor (.bmap elevation)
            p.elev[i][j] = max(p.elev[i][j], max(-3, min(3, int(f['elev']))))


def build(layout, solid_doors, floors, walls, void_solid=False, mats=None):
    mats = mats or MATERIALS
    stats = {k: 0 for k in ('wall_snapped', 'wall_dropped', 'wall_diagonal', 'gap_snapped', 'gap_dropped',
                            'gap_diagonal', 'fill_snapped', 'thick_offgrid', 'outside', 'crag', 'void', 'thick_as_thin')}
    stats['log'] = []
    stats['materials'] = {}
    keys = {'ground'} | {w['level'] for w in layout['walls']} | {f['level'] for f in layout['fills']}
    planes = {}
    for k in plane_order(keys):
        base = layout.get('base', 'street')
        if base not in floors:
            stats['log'].append('unknown base floor %r: street used' % base)
            base = 'street'
        planes[k] = Plane(k, floors[base] if k == 'ground' else floors['outside'], layout.get('groundName') or 'Ground floor')
    g = planes['ground']
    if layout.get('elev'):
        # rows of characters, char code - 51 = level (-3..+3)
        for j, row in enumerate(layout['elev'][:H]):
            for i, c in enumerate(row[:W]):
                g.elev[i][j] = max(-3, min(3, ord(c) - 51))
    if layout.get('ter'):
        # Mountain terrain: every square has a code. Crag is solid rock; void (the drop into the
        # clouds) is sky floor, solid only with --void-solid.
        kinds = layout.get('terKinds', {})
        for j, row in enumerate(layout['ter'][:H]):
            for i, c in enumerate(row[:W]):
                k = kinds.get(c, 'meadow')
                g.floor[i][j] = floors[k]
                g.painted[i][j] = True
                if k == 'crag' or (k == 'void' and void_solid):
                    g.solid[i][j] = True
                if k in ('crag', 'void'):
                    stats[k] += 1
    background = [f for f in layout['fills'] if not f['src'].startswith('plot')]
    plots = [f for f in layout['fills'] if f['src'].startswith('plot')]
    thin = []
    # Order as the pages draw it: ground cover and water, then town walls, then the plots on top.
    for f in background:
        paint(planes[f['level']], f, floors, stats)
    for t in layout['thick']:
        p = planes[t['level']]
        segs = list(zip(t['pts'], t['pts'][1:]))
        straight = all(abs(ay - by) < EPS or abs(ax - bx) < EPS for (ax, ay), (bx, by) in segs)
        if straight and t['t'] < 1.5 and all(off((ay if abs(ay - by) < EPS else ax) - t['t'] / 2) for (ax, ay), (bx, by) in segs):
            # A 1 m wall drawn centred on a grid line straddles two half squares: it becomes a
            # thin wall on that grid line instead of a lopsided row of solid squares.
            stats['thick_as_thin'] += 1
            stats['log'].append('1 m wall on a grid line made a thin wall (%s)' % t['src'])
            thin.append(t)
            continue
        for (ax, ay), (bx, by) in segs:
            line = ay if abs(ay - by) < EPS else ax if abs(ax - bx) < EPS else None
            if line is None or off(line - t['t'] / 2):
                stats['thick_offgrid'] += 1
                stats['log'].append('thick wall off the grid or diagonal (%s): (%g,%g)-(%g,%g), %g wide' % (t['src'], ax, ay, bx, by, t['t']))
        for i, j in thick_cells(t['pts'], t['t']):
            p.floor[i][j] = wall_texture(t['kind'], t.get('mat'), walls, mats, stats)
            p.solid[i][j] = p.painted[i][j] = True
    for f in plots:
        paint(planes[f['level']], f, floors, stats)
    for t in thin:
        for (ax, ay), (bx, by) in zip(t['pts'], t['pts'][1:]):
            for e in segment_edges({'x1': ax, 'y1': ay, 'x2': bx, 'y2': by, 'src': t['src']}, stats, 'wall'):
                planes[t['level']].set_wall(e, t['kind'], wall_texture(t['kind'], t.get('mat'), walls, mats, stats))
    for s in layout['walls']:
        p = planes[s['level']]
        for e in segment_edges(s, stats, 'wall'):
            tex = wall_texture(s['kind'], s.get('mat'), walls, mats, stats)
            stats['materials'][s.get('mat') or '-'] = stats['materials'].get(s.get('mat') or '-', 0) + 1
            if not p.set_wall(e, s['kind'], tex):
                stats['outside'] += 1
    if not solid_doors:
        for g in layout['gaps']:
            p = planes[g['level']]
            for e in segment_edges(g, stats, 'gap'):
                p.clear_wall(e)
    return [planes[k] for k in plane_order(planes)], stats


# ---------------------------------------------------------------- .illf

def xtext(s):
    b = s.encode('latin1', 'replace')
    return bytes(c ^ 0x4F for c in b) + b'\x4f'


def parse_template(path):
    """The parts of a real Floorplan Generator map that are copied into the written file."""
    r = open(path, 'rb').read()
    extra, = struct.unpack_from('<H', r, 12)
    o = 14
    pvals = []
    for _ in range(extra + 1):
        _, o = illf._text(r, o)
        pval, w, h = struct.unpack_from('<iHH', r, o)
        pvals.append(pval)
        o += 8
        for _ in range((w + 1) * (h + 1)):
            n, = struct.unpack_from('<H', r, o + 10)
            o += 12 + 8 * n
        if r[o:o + 2] != b'\xa8\xff':
            raise ValueError('template: no plane end marker at %d' % o)
        o += 2
    unk, nb, total = struct.unpack_from('<iii', r, o)
    o += 12
    for _ in range(total - nb):
        _, o = illf._text(r, o)
        _, o = illf._text(r, o)
        o += 12
    last, = struct.unpack_from('<i', r, o)
    o += 4
    for _ in range(last + 1):
        o += 4
        _, o = illf._text(r, o)
        o += 36
    return dict(header=r[:12], plane_value=pvals[0], unk=unk, builtin_last=nb, tail=r[o:])


DEFAULT_TEMPLATE = dict(header=b'\0' * 12, plane_value=0, unk=0, builtin_last=len(illf.BUILTIN) - 1, tail=b'')


def write_illf(path, planes, tpl):
    idx = {n: i for i, n in reversed(list(enumerate(illf.BUILTIN)))}  # first index of each name
    nb = tpl['builtin_last'] + 1
    for n in set(illf.BUILTIN):
        if idx[n] >= nb:
            raise ValueError('the template has only %d built-in terrains; %s is #%d' % (nb, n, idx[n]))
    out = bytearray(tpl['header'])
    out += struct.pack('<H', len(planes) - 1)
    NONE = 0xFFFF
    for p in planes:
        out += xtext(p.name)
        out += struct.pack('<iHH', tpl['plane_value'], W, H)
        for x in range(W + 1):
            for y in range(H + 1):
                fx, fy = min(x, W - 1), min(y, H - 1)   # the extra border row/column repeats its neighbour
                t = idx[builtin(p.floor[fx][fy])]
                west = p.wv[x][y] if y < H else None
                north = p.wh[x][y] if x < W else None
                out += struct.pack('<6H', t, idx[builtin(west)] if west else NONE, idx[builtin(north)] if north else NONE, NONE, NONE, 0)
        out += b'\xa8\xff'
    out += struct.pack('<iii', tpl['unk'], nb - 1, nb - 1)  # no terrain table: built-ins only
    out += struct.pack('<i', -1)                             # no icons
    out += tpl['tail']
    with open(path, 'wb') as f:
        f.write(out)


def check_illf(path, planes):
    """Read the file back with the repository's reader and compare every square and edge."""
    m = illf.read(path)
    assert len(m['planes']) == len(planes), 'plane count'
    nb = m['builtin_count']
    raw = lambda v: None if v == 0xFFFF else illf.BUILTIN[v] if v < nb else m['terrains'][v - nb]['name']
    want = lambda n: None if n is None else builtin(n)
    bad = 0
    for mp, p in zip(m['planes'], planes):
        assert (mp['width'], mp['height'], mp['name']) == (W, H, p.name)
        g = mp['grid']
        for x in range(W + 1):
            for y in range(H + 1):
                c = g[x][y]
                if x < W and y < H and raw(c['t']) != want(p.floor[x][y]):
                    bad += 1
                if y < H and raw(c['edges'][0]) != want(p.wv[x][y]):
                    bad += 1
                if x < W and raw(c['edges'][1]) != want(p.wh[x][y]):
                    bad += 1
                if c['edges'][2:] != (0xFFFF, 0xFFFF) or c['specials']:
                    bad += 1
    assert not m['icons'], 'icons'
    return bad


# ---------------------------------------------------------------- .bmap (Battlemap Generator)

def write_bmap(path, planes):
    palette, index = [], {}

    def ref(n):
        if n is None:
            return 0xFFFF
        if n not in index:
            index[n] = len(palette)
            palette.append({'path': n})
        return index[n]
    out_planes = []
    for p in planes:
        floor = [ref(p.floor[x][y]) if p.painted[x][y] else 0xFFFF
                 for y in range(H) for x in range(W)]
        d = {'name': p.name, 'width': W, 'height': H, 'floor': floor, 'elevation': [p.elev[x][y] for y in range(H) for x in range(W)],
             'walls_v': [ref(p.wv[x][y]) for y in range(H) for x in range(W + 1)],
             'walls_h': [ref(p.wh[x][y]) for y in range(H + 1) for x in range(W)],
             'icons': []}
        solid = [p.solid[x][y] for y in range(H) for x in range(W)]
        if any(solid):
            d['solid'] = solid
        out_planes.append(d)
    with open(path, 'w') as f:
        json.dump({'version': 2, 'terrain_palette': palette, 'icon_palette': [], 'planes': out_planes}, f, separators=(',', ':'))


# ---------------------------------------------------------------- preview

COLOURS = {'mapcobble': (150, 140, 125), 'mapearth': (120, 95, 65), 'mapwoodfloor': (190, 150, 95),
           'mapstone': (130, 130, 135), 'mapgrass2': (95, 140, 70), 'mapwater': (60, 110, 170),
           'mapgrass': (110, 150, 80), 'mapgrassdark': (60, 95, 50), 'mapdeadgrass2': (150, 140, 90),
           'mapdarkgrey': (55, 55, 55), 'mapstonewall3': (20, 20, 20), 'mapwoodwall': (200, 40, 40),
           'mapstonewall4': (40, 40, 200), 'mapgranite': (105, 100, 95), 'mapash': (90, 85, 80),
           'mapbwdebris': (140, 120, 100), 'mapcave': (70, 75, 85), 'mapstone2': (160, 155, 145),
           'mapsnow': (235, 238, 245), 'mapfrozen': (180, 210, 230), 'mapmudsnow': (200, 200, 195),
           'mapcliff': (60, 55, 50), 'mapsky': (175, 195, 220), 'mapwhite': (245, 245, 240),
           'mapstripes': (160, 120, 60), 'mapcrackedmud1': (170, 70, 50), 'mapsand': (220, 200, 150),
           'mapicewall': (150, 200, 230), 'mapbwlines': (230, 150, 40), 'mapdots': (255, 0, 255)}


def check_bmap(path, planes):
    """Read the written .bmap back and compare every square, edge, height and solid flag."""
    m = json.load(open(path))
    pal = [t['path'] for t in m['terrain_palette']]
    name = lambda v: None if v == 0xFFFF else pal[v]
    bad = 0
    for mp, p in zip(m['planes'], planes):
        sol = mp.get('solid') or [False] * (W * H)
        for y in range(H):
            for x in range(W):
                i = y * W + x
                if p.painted[x][y] and name(mp['floor'][i]) != p.floor[x][y]:
                    bad += 1
                if mp['elevation'][i] != p.elev[x][y] or sol[i] != p.solid[x][y]:
                    bad += 1
        for y in range(H):
            for x in range(W + 1):
                bad += name(mp['walls_v'][y * (W + 1) + x]) != p.wv[x][y]
        for y in range(H + 1):
            for x in range(W):
                bad += name(mp['walls_h'][y * W + x]) != p.wh[x][y]
    return bad + abs(len(m['planes']) - len(planes))


def previews(path, out_prefix, ps=10):
    """Draw every plane of the written .bmap: flat colour per texture, lighter/darker by elevation,
    solid squares dark, walls in their texture's colour, empty squares black."""
    from PIL import Image, ImageDraw
    m = json.load(open(path))
    pal = [builtin(t['path']) for t in m['terrain_palette']]
    files = []
    for k, p in enumerate(m['planes']):
        w, h = p['width'], p['height']
        im = Image.new('RGB', (w * ps, h * ps), (20, 20, 20))
        d = ImageDraw.Draw(im)
        sol = p.get('solid') or [False] * (w * h)
        for y in range(h):
            for x in range(w):
                i = y * w + x
                t = p['floor'][i]
                if t == 0xFFFF:
                    continue
                c = COLOURS.get(pal[t], (255, 0, 255))
                f = 1 + 0.12 * p['elevation'][i]
                c = (25, 22, 20) if sol[i] else tuple(max(0, min(255, int(v * f))) for v in c)
                d.rectangle((x * ps, y * ps, x * ps + ps - 1, y * ps + ps - 1), fill=c)
        th = max(1, ps // 5)
        for y in range(h):
            for x in range(w + 1):
                t = p['walls_v'][y * (w + 1) + x]
                if t != 0xFFFF:
                    d.rectangle((x * ps - th, y * ps, x * ps + th, y * ps + ps), fill=COLOURS.get(pal[t], (255, 0, 255)))
        for y in range(h + 1):
            for x in range(w):
                t = p['walls_h'][y * w + x]
                if t != 0xFFFF:
                    d.rectangle((x * ps, y * ps - th, x * ps + ps, y * ps + th), fill=COLOURS.get(pal[t], (255, 0, 255)))
        png = '%s_%d.png' % (out_prefix, k)
        im.save(png)
        files.append(png)
    return files


# ---------------------------------------------------------------- main


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('src')
    ap.add_argument('page')
    ap.add_argument('out')
    ap.add_argument('--template')
    ap.add_argument('--solid-doors', action='store_true')
    ap.add_argument('--no-split', action='store_true')
    ap.add_argument('--no-preview', action='store_true')
    ap.add_argument('--void-solid', action='store_true')
    ap.add_argument('--illf', action='store_true')
    ap.add_argument('--texture', action='append', default=[], metavar='floor.KIND=NAME')
    a = ap.parse_args()
    floors, walls, mats = dict(FLOORS), dict(WALLS), dict(MATERIALS)
    for kv in a.texture:
        k, v = kv.split('=', 1)
        group, _, kind = k.partition('.')
        table = {'floor': floors, 'wall': walls, 'mat': mats}.get(group)
        if table is None or kind not in table:
            sys.exit('unknown kind %r: use floor.%s, wall.%s or mat.%s' % (k, '|'.join(floors), '|'.join(walls), '|'.join(mats)))
        table[kind] = v   # a path in your library's terrain folder, e.g. "(A) Floors/Stone__3.png"
    os.makedirs(a.out, exist_ok=True)
    result = json.loads(subprocess.run(['node', os.path.join(HERE, 'extract_layout.js'), a.src, a.page],
                                       check=True, capture_output=True, text=True).stdout)
    tpl = parse_template(a.template) if a.template else DEFAULT_TEMPLATE
    if a.template:
        a.illf = True
    failed = 0
    for layout in result['maps']:
        failed += export_map(a, result, layout, tpl, floors, walls, mats)
    if failed:
        sys.exit(1)


def export_map(a, result, layout, tpl, floors, walls, mats):
    global W, H
    W, H = layout['width'], layout['height']
    planes, stats = build(layout, a.solid_doors, floors, walls, a.void_solid, mats)
    base = os.path.join(a.out, layout['key'])
    written = []
    write_bmap(base + '.bmap', planes)
    written.append(base + '.bmap')
    bad = check_bmap(base + '.bmap', planes)
    bad_illf = 0
    if a.illf:   # deprecated
        write_illf(base + '.illf', planes, tpl)
        written.append(base + '.illf')
        bad_illf = check_illf(base + '.illf', planes)
        if not a.no_split and len(planes) > 1:
            for p in planes:
                f = '%s_%s.illf' % (base, p.key)
                write_illf(f, [p], tpl)
                bad_illf += check_illf(f, [p])
                written.append(f)
    pngs = [] if a.no_preview else previews(base + '.bmap', base + '_preview')

    edges = sum(len(p.wkind) for p in planes)
    elev = layout.get('elev')
    levels = sorted({v for p in planes for col in p.elev for v in col})
    lines = ['%s (%s): %s' % (layout['key'], layout['name'], result['source']),
             'size: %d x %d squares' % (W, H),
             'doors: %s' % ('walls kept closed' if a.solid_doors else 'left open as gaps'),
             'levels: ' + ', '.join('%s (%d wall edges, %d solid squares)' % (p.name, len(p.wkind), sum(map(sum, p.solid))) for p in planes),
             'wall segments: %d, snapped to the grid: %d, diagonal (made into steps): %d, too short after snapping: %d'
             % (len(layout['walls']), stats['wall_snapped'], stats['wall_diagonal'], stats['wall_dropped']),
             'door/arch gaps: %d, snapped: %d, too short after snapping: %d' % (len(layout['gaps']), stats['gap_snapped'], stats['gap_dropped']),
             'floor rectangles snapped: %d; thick wall pieces off the grid or diagonal: %d; 1 m walls on a grid line made thin: %d; wall edges outside the map: %d'
             % (stats['fill_snapped'], stats['thick_offgrid'], stats['thick_as_thin'], stats['outside']),
             'elevation: %s' % (('levels %s' % levels) if any(levels) else 'none'),
             '.bmap read back: %s' % ('OK, every square, edge, height and solid flag matches' if bad == 0 else '%d MISMATCHES' % bad)]
    if a.illf:
        lines.append('.illf (deprecated) read back through research/illf.py: %s' % ('OK' if bad_illf == 0 else '%d MISMATCHES' % bad_illf))
    lines += [
             'total wall edges: %d' % edges]
    if layout.get('ter'):
        lines.insert(9, 'mountain terrain: %d crag squares (solid rock), %d cloud/void squares (%s)'
                     % (stats['crag'], stats['void'], 'solid' if a.void_solid else 'sky floor, not solid'))
    bymat = {}
    for p in layout['plots']:
        if p.get('mat'):
            bymat.setdefault(p['mat'], []).append(str(p['n'] if p.get('n') is not None else p['name']))
    lines.insert(9, 'materials: ' + ('; '.join('%s -> %s (%d plots: %s)' % (m, mats.get(m, mats['unknown']), len(v), ', '.join(v)) for m, v in sorted(bymat.items())) or 'none'))
    porch = sum(1 for f in layout['fills'] if f['kind'] == 'porch')
    if porch:
        lines.insert(10, 'porches: %d (floor, raised in the .bmap elevation; rails only where marked)' % porch)
    lines += ['note: ' + n for n in layout['notes']]
    lines += ['plots: ' + '; '.join('%s %s%s' % (p['n'] if p.get('n') is not None else '·', p['name'], '' if p['plan'] else ' [no blueprint]') for p in layout['plots'])]
    lines += ['', 'details:'] + stats['log']
    open(base + '_report.txt', 'w').write('\n'.join(lines) + '\n')
    print('\n'.join(lines[:13] + ['note: ' + n for n in layout['notes']]))
    print('wrote', ', '.join(written + pngs + [base + '_report.txt']))
    print()
    return 1 if bad or bad_illf else 0


if __name__ == '__main__':
    main()
