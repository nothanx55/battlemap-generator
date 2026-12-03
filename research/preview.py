"""Rough preview of an .illf map: paints terrain textures per cell and pastes icons.
Usage: python preview.py MAP.illf LIBRARY_ROOT OUT.png [px_per_square]"""
import sys, os
from PIL import Image
import illf

def index_files(root, sub):
    out = {}
    for d, _, fs in os.walk(os.path.join(root, sub)):
        for f in fs:
            out.setdefault(os.path.splitext(f)[0].lower(), os.path.join(d, f))
    return out

def main(path, root, out, ps=16, builtin_dir='', hash_index=None):
    """hash_index: optional file of 'hexfingerprint<TAB>path' lines, to find renamed icons."""
    m = illf.read(path)
    terr = index_files(root, 'terrain'); icons = index_files(root, 'icons')
    W, H = len(m['grid']), len(m['grid'][0])
    img = Image.new('RGB', (W * ps, H * ps))
    cache = {}
    def tex(t):
        if t not in cache:
            nb = m['builtin_count']
            if t < nb:
                p = os.path.join(builtin_dir, illf.BUILTIN[t] + '.tga')
            else:
                e = m['terrains'][t - nb]
                p = terr.get(os.path.splitext(e['path'].replace('\\', '/').split('/')[-1])[0].lower())
            cache[t] = Image.open(p).convert('RGB') if p else None
        return cache[t]
    for x in range(W):
        for y in range(H):
            t = m['grid'][x][y]['t']
            if t == 0xFFFF: continue
            tx = tex(t)
            if tx is None:
                img.paste((120, 120, 120) if (x + y) % 2 else (90, 90, 90), (x * ps, y * ps, x * ps + ps, y * ps + ps)); continue
            n = max(1, tx.width // 64)  # one texture spans n squares
            sx, sy = (x % n) * tx.width // n, (y % n) * tx.height // n
            img.paste(tx.crop((sx, sy, sx + tx.width // n, sy + tx.height // n)).resize((ps, ps)), (x * ps, y * ps))
    # edge walls: slot 0 = west edge of the cell, slot 1 = north edge (being verified)
    th = max(2, ps // 4)
    for x in range(W):
        for y in range(H):
            e = m['grid'][x][y]['edges']
            for k, box in ((0, (x * ps - th // 2, y * ps, x * ps + th // 2, y * ps + ps)),
                           (1, (x * ps, y * ps - th // 2, x * ps + ps, y * ps + th // 2))):
                if e[k] == 0xFFFF: continue
                tx = tex(e[k])
                c = tx.resize((1, 1)).getpixel((0, 0)) if tx else (255, 0, 255)
                img.paste(c, box)
    by_hash = {}
    if hash_index:
        for line in open(hash_index):
            h, fp = line.rstrip('\n').split('\t', 1)
            by_hash.setdefault(int(h, 16), fp)
    miss = 0
    for ic in m['icons']:
        if not ic['name']: continue  # empty slot
        p = by_hash.get(ic['hash']) or icons.get(ic['name'].lower())
        if not p: miss += 1; continue
        im = Image.open(p).convert('RGBA')
        s = ic['scale_raw'] / 65536 * ps / 64
        im = im.resize((max(1, int(im.width * s)), max(1, int(im.height * s)))).rotate(-ic['angle'], expand=True)
        img.paste(im, (int(ic['x'] * ps - im.width / 2), int(ic['y'] * ps - im.height / 2)), im)
    img.save(out)
    print('missing icons', miss, 'of', len(m['icons']))

if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2], sys.argv[3], *(int(a) for a in sys.argv[4:]))
