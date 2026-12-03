"""Draw one scheme room with its markers (research aid).
Usage: python doer_preview.py SCHEME.doer ROOM_INDEX LIBRARY_ROOT BUILTIN_DIR HASH_INDEX OUT.png"""
import sys, os
from PIL import Image, ImageDraw
import doer, illf, preview

def main(path, idx, root, builtin_dir, hash_index, out, ps=48):
    d = doer.read(path); rm = d['rooms'][int(idx)]
    terr = preview.index_files(root, 'terrain'); nb = d['builtin_count']
    by_hash = {}
    for line in open(hash_index):
        h, fp = line.rstrip('\n').split('\t', 1); by_hash.setdefault(int(h, 16), fp)
    def tex(t):
        if t < nb: p = os.path.join(builtin_dir, illf.BUILTIN[t] + '.tga')
        else:
            e = d['terrains'][t - nb]
            p = terr.get(os.path.splitext(e['path'].replace('\\', '/').split('/')[-1])[0].lower())
        return Image.open(p).convert('RGB').resize((ps, ps)) if p and os.path.exists(p) else None
    W, H = rm['width'], rm['height']
    img = Image.new('RGB', (W * ps, H * ps))
    cells = {(x, y): rm['background'] for x in range(W) for y in range(H)}
    for x, y, t in rm['squares']: cells[(x, y)] = t
    cache = {}
    for (x, y), t in cells.items():
        if t not in cache: cache[t] = tex(t)
        if cache[t]: img.paste(cache[t], (x * ps, y * ps))
    dr = ImageDraw.Draw(img)
    for x, y, a, b, c, e in rm['edges']:
        if a != 0xFFFF: dr.rectangle((x * ps - 3, y * ps, x * ps + 3, y * ps + ps), fill=(230, 230, 230))
        if b != 0xFFFF: dr.rectangle((x * ps, y * ps - 3, x * ps + ps, y * ps + 3), fill=(230, 230, 230))
    for ic in rm['icons']:
        p = by_hash.get(ic['hash'])
        if not p: continue
        im = Image.open(p).convert('RGBA'); s = ic['scale'] * ps / 64
        im = im.resize((max(1, int(im.width * s)), max(1, int(im.height * s)))).rotate(-ic['angle'], expand=True)
        img.paste(im, (int(ic['x'] * ps - im.width / 2), int(ic['y'] * ps - im.height / 2)), im)
    names = {10001: 'K', 10002: 'x', 10003: 'S', 10004: '?', 10024: 'H', 20000: '#'}
    for x, y, slot, code, val in rm['specials']:
        lab = names.get(code, str(code)) + ('' if code == 10002 else str(val))
        col = {10002: (255, 60, 60), 10001: (255, 255, 0), 10004: (0, 255, 255)}.get(code, (255, 0, 255))
        dr.text((x * ps + 3 + (slot % 4) * 10, y * ps + 3), lab, fill=col, stroke_width=2, stroke_fill=(0, 0, 0))
    img.save(out); print(rm['name'], W, H)

if __name__ == '__main__':
    main(*sys.argv[1:7])
