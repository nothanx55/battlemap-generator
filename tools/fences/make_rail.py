"""Builds a railing fence folder (strip + joint pieces) from one shadow-free, top-down 1x7
rail piece that has a post every ~2.3 squares.
Usage: make_rail.py RAIL_1x7.png OUT_FOLDER

The strip is 2 squares of plain rail with one post in its middle. Every joint piece (corners,
T-joints, cross, ends) is built the same way: plain rail arms with a post on top, so they all
share one light direction."""
import sys, os
import numpy as np
from PIL import Image

PX = 140
SRC, OUT = sys.argv[1], sys.argv[2]
a = np.array(Image.open(SRC).convert("RGBA")).astype(np.float64)

def pm(p): return np.dstack([p[..., :3] * p[..., 3:] / 255, p[..., 3:]])
def un(p):
    al = p[..., 3:]
    return np.dstack([np.where(al > 0, p[..., :3] * 255 / np.maximum(al, 1e-6), 0), al])
def over(top, bottom):  # premultiplied
    return top + bottom * (1 - top[..., 3:] / 255)
def save(p, name):
    os.makedirs(OUT, exist_ok=True)
    Image.fromarray(un(p).round().clip(0, 255).astype(np.uint8), "RGBA").save(os.path.join(OUT, name))

al = a[..., 3] > 200
# The posts: rows where the rail is wide.
w = al.sum(1)
wide = np.nonzero(w > np.median(w[50:-50]) + 4)[0]
posts = np.split(wide, np.nonzero(np.diff(wide) > 1)[0] + 1)
post_rows = [p.mean() for p in posts]
cols = np.nonzero(al[int(post_rows[1])])[0]
cx = (cols[0] + cols[-1]) / 2
print("posts at rows", [round(r, 1) for r in post_rows], "centre column", cx)

# Rail from one post to the next, squeezed along its length to 2 squares: the strip's seam then
# sits under a post, and the rail keeps its natural narrowing next to the posts.
P = pm(a)
L = 2 * PX
seg = P[int(round(post_rows[0])):int(round(post_rows[1]))]
body = np.dstack([np.array(Image.fromarray(seg[..., k].astype(np.float32)).resize((seg.shape[1], L), Image.LANCZOS)) for k in range(4)]).astype(np.float64)
body = np.clip(body, 0, 255)
body[..., :3] = np.minimum(body[..., :3], body[..., 3:])

# The post: its core cut from the middle post, with a soft edge, plus a fresh dark glow.
pr = post_rows[1]
# Post radius: half the post's widest solid width (its whole ball, not only the rows that
# stand out from the rail).
R = max((a[int(round(pr)) + d, :, 3] > 128).sum() for d in range(-2, 3)) / 2
def post_layer(size, ox, oy):
    """Premultiplied post centred at (ox, oy) of a size x size piece."""
    yy, xx = np.mgrid[0:size, 0:size].astype(np.float64)
    d = np.hypot(xx - ox, yy - oy)
    core = np.clip((R + 1.0 - d) / 1.5, 0, 1)[..., None]
    # Read the source smoothly (between pixels too), so the post never gets jagged.
    fy, fx = yy - oy + pr, xx - ox + cx
    y0, x0 = np.floor(fy).astype(int), np.floor(fx).astype(int)
    ty, tx = (fy - y0)[..., None], (fx - x0)[..., None]
    def at(y, x):
        return P[np.clip(y, 0, a.shape[0] - 1), np.clip(x, 0, a.shape[1] - 1)]
    src = (at(y0, x0) * (1 - ty) * (1 - tx) + at(y0, x0 + 1) * (1 - ty) * tx
           + at(y0 + 1, x0) * ty * (1 - tx) + at(y0 + 1, x0 + 1) * ty * tx) * core
    glow = (0.55 * np.exp(-np.maximum(d - R, 0) ** 2 / (2 * 2.2 ** 2)) * (d > R - 1))[..., None]
    shade = np.dstack([np.zeros((size, size, 3)), 255 * glow[..., 0]])
    return over(src, shade)

# Strip (vertical): the rail with the post at both ends (half of it at each).
sv = body.copy()
size = max(L, a.shape[1])
for oy in (0.0, float(L)):
    sv = over(post_layer(size + 40, cx, oy + 20)[20:20 + L, :a.shape[1]], sv)
# Trim to the rail's width plus its glow, centred on the rail.
half = 24
c = int(round(cx))
sv = sv[:, c - half:c + half]
save(sv, "fence_strip_v_2sq.png")
# Horizontal: turned clockwise, so the lit left side faces up.
sh = np.rot90(sv, k=-1)
save(sh, "fence_strip_2sq.png")

# Joint pieces, 2 squares across, centred on the joint.
S = 2 * PX
rail_v = body[:, c - half:c + half]  # L == S tall
rail_h = np.rot90(rail_v, k=-1)
for m in range(1, 16):
    if m in (5, 10):
        continue
    out = np.zeros((S, S, 4))
    h = S // 2
    # Each arm is the half of the rail that leaves a post (rail_v starts at a post at its top).
    if m & 4: out[h:, h - half:h + half] = rail_v[:h]
    if m & 1: out[:h, h - half:h + half] = over(out[:h, h - half:h + half], rail_v[h:])
    if m & 2: out[h - half:h + half, h:] = over(out[h - half:h + half, h:], rail_h[:, :h])
    if m & 8: out[h - half:h + half, :h] = over(out[h - half:h + half, :h], rail_h[:, h:])
    # The rails' middle is pixel h (from the source's middle pixel cx): the post goes there.
    out = over(post_layer(S, h, h), out)
    save(out, "fence_" + "".join(ch for ch, b in zip("NESW", (1, 2, 4, 8)) if m & b) + ".png")
print("done", OUT)
