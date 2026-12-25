#!/usr/bin/env python3
"""Turn a district battlemap page (plots + blueprints) into wall-only maps you can edit:
a Floorplan Generator map (.illf) and a Battlemap Generator map (.bmap).

    python tools/district_export/export_district.py SRC_DIR PAGE OUT_DIR [options]

  SRC_DIR   folder holding the page's JS data (see extract_layout.js)
  PAGE      gs (Great Square build) or the page's data file name: d2, d3, d4, ras, ca, rv, sp
  OUT_DIR   where the .illf, .bmap, per-level files, previews and a report go. A page with one
            map writes PAGE.*; a page with several writes PAGE_<map>.* (e.g. ca_surface, ca_under).

Elevation (rv, sp) and solid crag squares (sp) go into the .bmap; the .illf has walls and floors.

Only walls are exported: building outer walls, interior room walls, yard walls and the town
walls / palisades. Doors, windows, furniture and labels are left out. Every wall is put on a
square edge; anything off the grid is snapped and counted in the report.

Options:
  --template FILE   a map saved by Floorplan Generator (best: a new, empty map). Its header,
                    plane setting, built-in terrain count and trailing settings are copied, so
                    the written file matches what your copy of the program writes. Strongly
                    recommended: see README "Uncertain parts of the format".
  --solid-doors     keep walls closed where the blueprint has a door or archway (default: leave
                    a gap there, so you can see where to put the door icons).
  --no-split        do not also write one .illf per level.
  --texture floor.KIND=NAME or wall.KIND=NAME
                    use another built-in texture for a kind (see FLOORS / WALLS below), e.g.
                    --texture wall.inner=mapstonewall3. Repeatable.
  --no-preview      skip the round-trip preview pictures.
  --void-solid      make the mountain maps' cloud/void squares solid too (default: sky floor).
"""
import argparse, json, math, os, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
RESEARCH = os.path.join(HERE, '..', '..', 'research')
sys.path.insert(0, RESEARCH)
import illf  # noqa: E402  (the repository's reader: also the source of the built-in terrain order)

W = H = 100
EPS = 1e-6

# Built-in Floorplan Generator textures used, by what they stand for. Built-ins need no entry in
# the file's terrain table and exist in every install. Swap them in the program with R (replace
# terrain), or here with --texture floor.KIND=NAME / wall.KIND=NAME.
FLOORS = {
    'street': 'mapcobble', 'paper': 'mapearth', 'interior': 'mapwoodfloor', 'vault': 'mapstone',
    'yard': 'mapearth', 'garden': 'mapgrass2', 'water': 'mapwater', 'field': 'mapgrass',
    'forest': 'mapgrassdark', 'slope': 'mapdeadgrass2', 'outside': 'mapdarkgrey',
    'grass': 'mapgrass', 'rock': 'mapgranite', 'ash': 'mapash', 'ruin': 'mapbwdebris', 'cave': 'mapcave',
    # mountain terrain codes (Solomonar's Peak `ter` rows)
    'meadow': 'mapgrass2', 'pine': 'mapgrassdark', 'scree': 'mapstone2', 'snow': 'mapsnow', 'ice': 'mapfrozen',
    'hail': 'mapmudsnow', 'path': 'mapearth', 'crag': 'mapcliff', 'void': 'mapsky',
}
WALLS = {
    'outer': 'mapstonewall3', 'outline': 'mapstonewall3', 'inner': 'mapwoodwall',
    'yard': 'mapstonewall4', 'town': 'mapstonewall4', 'fence': 'mapwoodwall',
}
# When two walls share an edge, the first kind in this list decides its texture.
WALL_PRIORITY = ['town', 'outer', 'outline', 'yard', 'fence', 'inner']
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


def build(layout, solid_doors, floors, walls, void_solid=False):
    stats = {k: 0 for k in ('wall_snapped', 'wall_dropped', 'wall_diagonal', 'gap_snapped', 'gap_dropped',
                            'gap_diagonal', 'fill_snapped', 'thick_offgrid', 'outside', 'crag', 'void', 'thick_as_thin')}
    stats['log'] = []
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
            p.floor[i][j] = walls[t['kind']]
            p.solid[i][j] = p.painted[i][j] = True
    for f in plots:
        paint(planes[f['level']], f, floors, stats)
    for t in thin:
        for (ax, ay), (bx, by) in zip(t['pts'], t['pts'][1:]):
            for e in segment_edges({'x1': ax, 'y1': ay, 'x2': bx, 'y2': by, 'src': t['src']}, stats, 'wall'):
                planes[t['level']].set_wall(e, t['kind'], walls[t['kind']])
    for s in layout['walls']:
        p = planes[s['level']]
        for e in segment_edges(s, stats, 'wall'):
            if not p.set_wall(e, s['kind'], walls[s['kind']]):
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
                t = idx[p.floor[fx][fy]]
                west = p.wv[x][y] if y < H else None
                north = p.wh[x][y] if x < W else None
                out += struct.pack('<6H', t, idx[west] if west else NONE, idx[north] if north else NONE, NONE, NONE, 0)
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
    name = lambda v: None if v == 0xFFFF else illf.BUILTIN[v] if v < nb else m['terrains'][v - nb]['name']
    bad = 0
    for mp, p in zip(m['planes'], planes):
        assert (mp['width'], mp['height'], mp['name']) == (W, H, p.name)
        g = mp['grid']
        for x in range(W + 1):
            for y in range(H + 1):
                c = g[x][y]
                if x < W and y < H and name(c['t']) != p.floor[x][y]:
                    bad += 1
                if y < H and name(c['edges'][0]) != p.wv[x][y]:
                    bad += 1
                if x < W and name(c['edges'][1]) != p.wh[x][y]:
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
            palette.append({'path': 'Floorplan Generator built-in/%s.tga' % n})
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
           'mapcliff': (60, 55, 50), 'mapsky': (175, 195, 220)}


def previews(path, out_prefix, nplanes, ps=10):
    """Render every plane of the written file through the repository's preview.py, with flat
    placeholder textures standing in for Floorplan Generator's built-in ones."""
    from PIL import Image
    import preview
    import shutil, tempfile
    tex = tempfile.mkdtemp(prefix='illf_placeholder_textures_')
    os.makedirs(os.path.join(tex, 'data'), exist_ok=True)
    for sub in ('terrain', 'icons'):
        os.makedirs(os.path.join(tex, sub), exist_ok=True)
    for n in set(illf.BUILTIN):
        Image.new('RGB', (64, 64), COLOURS.get(n, (255, 0, 255))).save(os.path.join(tex, 'data', n + '.tga'))
    real = illf.read
    files = []
    try:
        for k in range(nplanes):
            def one_plane(p, k=k):
                m = real(p)
                m['grid'] = m['planes'][k]['grid']
                return m
            illf.read = one_plane
            png = '%s_%d.png' % (out_prefix, k)
            preview.main(path, tex, png, ps, os.path.join(tex, 'data'))
            files.append(png)
    finally:
        illf.read = real
        shutil.rmtree(tex, ignore_errors=True)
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
    ap.add_argument('--texture', action='append', default=[], metavar='floor.KIND=NAME')
    a = ap.parse_args()
    floors, walls = dict(FLOORS), dict(WALLS)
    for kv in a.texture:
        k, v = kv.split('=', 1)
        group, _, kind = k.partition('.')
        table = {'floor': floors, 'wall': walls}.get(group)
        if table is None or kind not in table:
            sys.exit('unknown kind %r: use floor.%s or wall.%s' % (k, '|'.join(floors), '|'.join(walls)))
        if v not in illf.BUILTIN:
            sys.exit('%s is not a Floorplan Generator built-in texture' % v)
        table[kind] = v
    os.makedirs(a.out, exist_ok=True)
    result = json.loads(subprocess.run(['node', os.path.join(HERE, 'extract_layout.js'), a.src, a.page],
                                       check=True, capture_output=True, text=True).stdout)
    tpl = parse_template(a.template) if a.template else DEFAULT_TEMPLATE
    failed = 0
    for layout in result['maps']:
        failed += export_map(a, result, layout, tpl, floors, walls)
    if failed:
        sys.exit(1)


def export_map(a, result, layout, tpl, floors, walls):
    global W, H
    W, H = layout['width'], layout['height']
    planes, stats = build(layout, a.solid_doors, floors, walls, a.void_solid)
    base = os.path.join(a.out, layout['key'])
    written = []
    write_illf(base + '.illf', planes, tpl)
    written.append(base + '.illf')
    bad = check_illf(base + '.illf', planes)
    if not a.no_split and len(planes) > 1:
        for p in planes:
            f = '%s_%s.illf' % (base, p.key)
            write_illf(f, [p], tpl)
            bad += check_illf(f, [p])
            written.append(f)
    write_bmap(base + '.bmap', planes)
    written.append(base + '.bmap')
    pngs = [] if a.no_preview else previews(base + '.illf', base + '_preview', len(planes))

    edges = sum(len(p.wkind) for p in planes)
    elev = layout.get('elev')
    levels = sorted({v for p in planes for col in p.elev for v in col})
    lines = ['%s (%s): %s' % (layout['key'], layout['name'], result['source']),
             'size: %d x %d squares' % (W, H),
             'template: %s' % (a.template or 'NONE (placeholder header: see README)'),
             'doors: %s' % ('walls kept closed' if a.solid_doors else 'left open as gaps'),
             'levels: ' + ', '.join('%s (%d wall edges, %d solid squares)' % (p.name, len(p.wkind), sum(map(sum, p.solid))) for p in planes),
             'wall segments: %d, snapped to the grid: %d, diagonal (made into steps): %d, too short after snapping: %d'
             % (len(layout['walls']), stats['wall_snapped'], stats['wall_diagonal'], stats['wall_dropped']),
             'door/arch gaps: %d, snapped: %d, too short after snapping: %d' % (len(layout['gaps']), stats['gap_snapped'], stats['gap_dropped']),
             'floor rectangles snapped: %d; thick wall pieces off the grid or diagonal: %d; 1 m walls on a grid line made thin: %d; wall edges outside the map: %d'
             % (stats['fill_snapped'], stats['thick_offgrid'], stats['thick_as_thin'], stats['outside']),
             'elevation: %s' % (('levels %s written to the .bmap only (Floorplan Generator ties height to terrain-table entries, which this writer does not make)' % levels) if elev else 'none'),
             'round trip through research/illf.py: %s' % ('OK, every square and edge matches' if bad == 0 else '%d MISMATCHES' % bad),
             'total wall edges: %d' % edges]
    if layout.get('ter'):
        lines.insert(9, 'mountain terrain: %d crag squares (solid rock), %d cloud/void squares (%s)'
                     % (stats['crag'], stats['void'], 'solid' if a.void_solid else 'sky floor, not solid'))
    lines += ['note: ' + n for n in layout['notes']]
    lines += ['plots: ' + '; '.join('%s %s%s' % (p['n'] if p.get('n') is not None else '·', p['name'], '' if p['plan'] else ' [no blueprint]') for p in layout['plots'])]
    lines += ['', 'details:'] + stats['log']
    open(base + '_report.txt', 'w').write('\n'.join(lines) + '\n')
    print('\n'.join(lines[:12] + ['note: ' + n for n in layout['notes']]))
    print('wrote', ', '.join(written + pngs + [base + '_report.txt']))
    print()
    return 1 if bad else 0


if __name__ == '__main__':
    main()
