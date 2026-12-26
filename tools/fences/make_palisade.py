"""Builds the log palisade fence folder from its shadow-free pieces (see unshadow.py).

The logs of the source pictures are not evenly spaced (33 to 37 px apart), so a strip cut
anywhere and repeated, or a joint piece's own arms meeting the strip, put two logs into each
other or leave a sliver of one. Instead:
- the strip is one square (140 px) cut exactly at two necks between logs that lie 140 px apart,
  so its four whole logs repeat touching, as in the picture; it is turned so the middle of a log
  sits on the grid point;
- each joint piece is only its crossing log (moved to its exact middle and scaled to one log's
  width), with its arms made of the strip itself, so they continue it exactly.
The other joints are those turned (the app turns them).
Usage: make_palisade.py CLEAN_DIR OUT_FOLDER"""
import sys, os
import numpy as np
from PIL import Image
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import make_fence as mf

mf.CLEAN, out = sys.argv[1], sys.argv[2]
PX = mf.PX
LOG_X = 158  # the column of the logs in the straight picture
straight = mf.load("96499_SDTF_Log_Wall_8_2x4.png")


def necks_along(a, c, across, vertical, reach=(8, 40)):
    """The necks either side of the log at `c` (pixels from it, negative first): where the
    width of the solid part is narrowest."""
    al = a[..., 3] > 128
    prof = al[:, across - 22:across + 23].sum(1) if vertical else al[across - 22:across + 23, :].sum(0)
    found = []
    for d in (-1, 1):
        best = None
        for k in range(*reach):
            y = c + d * k
            if 0 < y < len(prof) - 1 and prof[y] <= prof[y - 1] and prof[y] <= prof[y + 1] and prof[y] < 0.6 * prof[c]:
                best = d * k
                break
        found.append(best)
    return found


# The strip: from the neck above the second log down one square to a neck 140 px further on.
n0, _ = necks_along(straight, 189, LOG_X, True)
top = 189 + n0
tile = straight[top:top + PX, LOG_X - 40:LOG_X + 40].copy()
# The second log's middle (half way between its necks) goes to the top: the grid point.
a, b = necks_along(straight, 189, LOG_X, True)
mid = 189 + (a + b) / 2
shift = int(round(mid - top))
sv = np.roll(tile, -shift, axis=0)
# Rows of the log on the grid point (its band between necks), as tile rows from the top.
half = PX / 8  # four logs to a square
band = lambda r: min(r, PX - r) < half

mf.save(sv, os.path.join(out, "fence_strip_v_1sq.png"))
# Left to right: the same turned a quarter clockwise (its left side, lit, faces up).
sh = np.rot90(sv, k=-1)
mf.save(sh, os.path.join(out, "fence_strip_1sq.png"))


def over(dst, src):
    """`src` drawn over `dst` (same size, straight alpha)."""
    sa, da = src[..., 3:] / 255, dst[..., 3:] / 255
    oa = sa + da * (1 - sa)
    rgb = (src[..., :3] * sa + dst[..., :3] * da * (1 - sa)) / np.maximum(oa, 1e-6)
    return np.dstack([rgb, oa * 255])


def crossing_log(a, cx, cy):
    """The log at about (cx, cy), moved to its exact middle and scaled to one log's width, on a
    2-square piece; outside a disc around it, empty."""
    v = necks_along(a, cy, cx, True)
    h = necks_along(a, cx, cy, False)
    ccy = cy + (v[0] + v[1]) / 2
    ccx = cx + (h[0] + h[1]) / 2
    r = ((v[1] - v[0]) + (h[1] - h[0])) / 4
    k = half / r
    S = 2 * PX
    yy, xx = np.mgrid[0:S, 0:S].astype(np.float64)
    # Where each pixel of the piece comes from (bilinear).
    sx, sy = ccx + (xx + 0.5 - PX) / k - 0.5, ccy + (yy + 0.5 - PX) / k - 0.5
    x0, y0 = np.floor(sx).astype(int), np.floor(sy).astype(int)
    fx, fy = (sx - x0)[..., None], (sy - y0)[..., None]
    H, W = a.shape[:2]
    p = mf.pm(a)
    def at(y, x):
        ok = (y >= 0) & (y < H) & (x >= 0) & (x < W)
        return np.where(ok[..., None], p[np.clip(y, 0, H - 1), np.clip(x, 0, W - 1)], 0)
    q = (at(y0, x0) * (1 - fx) * (1 - fy) + at(y0, x0 + 1) * fx * (1 - fy)
         + at(y0 + 1, x0) * (1 - fx) * fy + at(y0 + 1, x0 + 1) * fx * fy)
    # Only this log: a disc a little wider than it, fading over a pixel.
    d = np.hypot(xx + 0.5 - PX, yy + 0.5 - PX)
    q *= np.clip(half + 2.5 - d, 0, 1)[..., None]
    return mf.un(q)


def arm_piece(m):
    """The strip's arms of a joint with arms `m`, the grid point at the middle, without the log
    on the grid point."""
    S = 2 * PX
    out_ = np.zeros((S, S, 4))
    c = PX
    # Pixel row (or column) c + t of the piece is row (or column) t of the strip, repeated.
    # Each arm on its own, then drawn over the others (they overlap near the grid point).
    for bit in (1, 2, 4, 8):
        if not m & bit:
            continue
        arm = np.zeros_like(out_)
        for t in range(0, PX) if bit in (2, 4) else range(-PX, 0):
            r = t % PX
            if band(r):
                continue
            if bit in (1, 4):
                arm[c + t, c - 40:c + 40] = sv[r]
            else:
                arm[c - 40:c + 40, c + t] = sh[:, r]
        out_ = over(out_, arm)
    return out_


# (picture, crossing log centre x, y, arms)
for f, cx, cy, m in [
    ("96497_SDTF_Log_Wall_6_4x4.png", 263, 296, 15),   # cross
    ("96500_SDTF_Log_Wall_9_3x4.png", 158, 298, 7),    # N E S
    ("96492_SDTF_Log_Wall_10_3x31.png", 155, 154, 6),  # E S
    ("96495_SDTF_Log_Wall_4_3x3.png", 121, 261, 3),    # N E
    ("96499_SDTF_Log_Wall_8_2x4.png", 158, 155, 4),    # end, going down
    ("96499_SDTF_Log_Wall_8_2x4.png", 158, 402, 1),    # end, going up
]:
    piece = over(arm_piece(m), crossing_log(mf.load(f), cx, cy))
    mf.save(piece, os.path.join(out, mf.name(m)))
print("done", out)
