"""Builds fence folders (strip + joint pieces) from shadow-free asset pieces.
Usage: make_fence.py CLEAN_DIR OUT_DIR"""
import sys, os
import numpy as np
from PIL import Image

PX = 140  # pixels per square of these packs
CLEAN, OUT = (sys.argv[1], sys.argv[2]) if __name__ == "__main__" else ("", "")

def load(name):
    return np.array(Image.open(os.path.join(CLEAN, name)).convert("RGBA")).astype(np.float64)

def save(a, path):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    Image.fromarray(a.round().clip(0, 255).astype(np.uint8), "RGBA").save(path)

def pm(p): return np.dstack([p[..., :3] * p[..., 3:] / 255, p[..., 3:]])
def un(p):
    al = p[..., 3:]
    return np.dstack([np.where(al > 0, p[..., :3] * 255 / np.maximum(al, 1e-6), 0), al])

def strip_h(a, x0, length, fade, y0, y1):
    """Seamless horizontal strip: `length` px from x0. Its start is replaced by what follows its
    end (so the end runs on into the start), up to a cut line through the first `fade` px that
    runs where the two differ least (gaps between sticks, mostly): no see-through blending."""
    a = a[y0:y1]
    body = a[:, x0:x0 + length].copy()
    nxt = a[:, x0 + length:x0 + length + fade]
    cost = np.abs(pm(body[:, :fade]) - pm(nxt)).sum(2)
    # Prefer a cut away from the very ends of the overlap.
    cost += np.abs(np.linspace(-1, 1, fade))[None, :] ** 4 * cost.mean() * 4
    h = cost.shape[0]
    acc = cost.copy()
    back = np.zeros(cost.shape, dtype=int)
    for r in range(1, h):
        for k in range(fade):
            lo, hi = max(k - 1, 0), min(k + 2, fade)
            j = lo + int(np.argmin(acc[r - 1, lo:hi]))
            acc[r, k] += acc[r - 1, j]
            back[r, k] = j
    cut = np.zeros(h, dtype=int)
    cut[-1] = int(np.argmin(acc[-1]))
    for r in range(h - 1, 0, -1):
        cut[r - 1] = back[r, cut[r]]
    for r in range(h):
        c = cut[r]
        body[r, :c] = nxt[r, :c]
        # One pixel half and half, so the cut is not jagged.
        body[r, c] = un(((pm(nxt[r:r + 1, c:c + 1]) + pm(body[r:r + 1, c:c + 1])) / 2))[0, 0]
    return body

def strip_v(a, y0, length, fade, x0, x1):
    return strip_h(a.transpose(1, 0, 2), y0, length, fade, x0, x1).transpose(1, 0, 2)

def crop_centered(a, cx, cy, size):
    """size x size px around (cx, cy), padded with transparency."""
    out = np.zeros((size, size, 4))
    h, w = a.shape[:2]
    x0, y0 = int(round(cx - size / 2)), int(round(cy - size / 2))
    sx0, sy0 = max(x0, 0), max(y0, 0)
    sx1, sy1 = min(x0 + size, w), min(y0 + size, h)
    out[sy0 - y0:sy1 - y0, sx0 - x0:sx1 - x0] = a[sy0:sy1, sx0:sx1]
    return out

def joint_center(a):
    al = a[..., 3] / 255
    al = np.where(al > 0.5, al, 0)
    cols, rows = al.sum(0), al.sum(1)
    def centre(prof):
        idx = np.nonzero(prof > 0.6 * prof.max())[0]
        return float((idx * prof[idx]).sum() / prof[idx].sum())
    return centre(cols), centre(rows)

def arms(a, cx, cy, reach=(0.3, 0.55)):
    al = a[..., 3] / 255
    h, w = al.shape
    m = 0
    band = int(0.1 * PX)
    for bit, (dx, dy) in ((1, (0, -1)), (2, (1, 0)), (4, (0, 1)), (8, (-1, 0))):
        vals = []
        for d in np.linspace(reach[0], reach[1], 7) * PX:
            x, y = int(cx + dx * d), int(cy + dy * d)
            if 0 <= x < w and 0 <= y < h:
                ys = slice(max(y - band, 0), y + band + 1) if dx else slice(y, y + 1)
                xs = slice(max(x - band, 0), x + band + 1) if dy else slice(x, x + 1)
                vals.append(al[ys, xs].max())
        if vals and np.mean(vals) > 0.4:
            m |= bit
    return m

def name(mask):
    return "fence_" + "".join(c for c, b in zip("NESW", (1, 2, 4, 8)) if mask & b) + ".png"

def joints(files, folder, done, reach=(0.3, 0.55)):
    for f in files:
        a = load(f)
        cx, cy = joint_center(a)
        m = arms(a, cx, cy, reach)
        if m == 0 or name(m) in done or m in (5, 10):
            print("  skip", f, m)
            continue
        done.add(name(m))
        save(crop_centered(a, cx, cy, 2 * PX), os.path.join(folder, name(m)))
        print("  ", f, "->", name(m), "centre", round(cx), round(cy))

def ends(a, folder, done, vertical):
    al = a[..., 3] > 128
    if vertical:
        cx = 70
        ys = np.nonzero(al.any(1))[0]
        for m, cy in ((4, ys[0] + 12), (1, ys[-1] - 12)):
            save(crop_centered(a, cx, cy, 2 * PX), os.path.join(folder, name(m))); done.add(name(m))
    else:
        cy = 70
        xs = np.nonzero(al.any(0))[0]
        for m, cx in ((2, xs[0] + 12), (8, xs[-1] - 12)):
            save(crop_centered(a, cx, cy, 2 * PX), os.path.join(folder, name(m))); done.add(name(m))

def compose_missing(folder):
    """Makes missing joint pieces (T-joints, cross, ends) from the four corners: each quarter of
    the piece comes from the corner whose shape is right there (a valley between two arms, the
    straight side of one arm, or the hip of the outer corner)."""
    N, E, S, W = 1, 2, 4, 8
    opp = {N: S, S: N, E: W, W: E}
    def path(m): return os.path.join(folder, name(m))
    corners = {m: np.array(Image.open(path(m)).convert("RGBA")).astype(np.float64) for m in (N | E, E | S, S | W, W | N) if os.path.exists(path(m))}
    if len(corners) < 4:
        return
    size = next(iter(corners.values())).shape[0]
    h = size // 2
    # Quarters: (rows, cols, the two directions it lies between)
    quarters = [(slice(0, h), slice(0, h), N, W), (slice(0, h), slice(h, size), N, E),
                (slice(h, size), slice(h, size), S, E), (slice(h, size), slice(0, h), S, W)]
    for m in range(1, 16):
        if m in (5, 10) or os.path.exists(path(m)):
            continue
        out = np.zeros((size, size, 4))
        for rows, cols, a, b in quarters:
            src = (a if m & a else opp[a]) | (b if m & b else opp[b])
            out[rows, cols] = corners[src][rows, cols]
        save(out, path(m))
        print("   made", name(m))

if __name__ == "__main__":
    # Wicker fence
    wick = os.path.join(OUT, "Wicker fence")
    save(strip_h(load("174021-VTSAS Stick Fence 14 4x1.png"), 120, 2 * PX, 80, 20, 120), os.path.join(wick, "fence_strip_2sq.png"))
    save(strip_v(load("174028-VTSAS Stick Fence 20 1x4.png"), 110, 2 * PX, 80, 20, 120), os.path.join(wick, "fence_strip_v_2sq.png"))
    done = set()
    print("Wicker fence")
    joints([f"1740{n}-VTSAS Stick Fence {k} 2x2.png" for n, k in ((27, 2), (29, 3), (30, 4), (31, 5), (32, 6), (33, 7), (34, 8), (35, 9), (17, 10), (18, 11))], wick, done)
    ends(load("174021-VTSAS Stick Fence 14 4x1.png"), wick, done, False)
    ends(load("174028-VTSAS Stick Fence 20 1x4.png"), wick, done, True)

    # Roofed wooden fence
    roof = os.path.join(OUT, "Roofed wooden fence")
    save(strip_h(load("68348-Wood Wall 5 5x3.png"), 40, 4 * PX, 80, 120, 300), os.path.join(roof, "fence_strip_4sq.png"))
    save(strip_v(load("68349-Wood Wall 6 3x5.png"), 40, 4 * PX, 80, 120, 300), os.path.join(roof, "fence_strip_v_4sq.png"))
    print("Roofed wooden fence")
    joints([f"6834{n}-Wood Wall {k} 3x3.png" for n, k in ((4, 1), (5, 2), (6, 3), (7, 4))], roof, set(), reach=(0.75, 0.95))
    compose_missing(roof)
