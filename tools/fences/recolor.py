"""Recolours a fence folder to the palette of a reference texture: in Lab colour, the fence's
colour is matched to the reference's (mean and spread per channel; lightness keeps most
of its own contrast), so
the wood keeps all its detail and only changes colour.
Usage: recolor.py SRC_FOLDER REFERENCE.png OUT_FOLDER"""
import sys, os, glob
import numpy as np
from PIL import Image
from skimage import color

src, ref, out = sys.argv[1:4]
r = color.rgb2lab(np.array(Image.open(ref).convert("RGB")) / 255.0).reshape(-1, 3)
# Statistics of the fence over all its pictures (solid pixels only), so every piece gets the same change.
labs = {}
for f in sorted(glob.glob(os.path.join(src, "*.png"))):
    a = np.array(Image.open(f).convert("RGBA")) / 255.0
    labs[f] = (a, color.rgb2lab(a[..., :3]))
solid = np.concatenate([lab[a[..., 3] > 0.9] for a, lab in labs.values()])
ms, ss = solid.mean(0), solid.std(0)
mr, sr = r.mean(0), r.std(0)
print("fence Lab mean", ms.round(1), "spread", ss.round(1))
print("ref   Lab mean", mr.round(1), "spread", sr.round(1))
os.makedirs(out, exist_ok=True)
for f, (a, lab) in labs.items():
    # Colour (a, b) takes the reference's spread; lightness keeps most of the fence's own contrast,
    # which carries its lighting and shape (the reference is lit flat).
    k = sr / np.maximum(ss, 1e-3)
    k[0] = max(k[0], 0.8)
    new = (lab - ms) * k + mr
    rgb = np.clip(color.lab2rgb(new), 0, 1)
    o = np.dstack([rgb, a[..., 3]])
    Image.fromarray((o * 255).round().astype(np.uint8), "RGBA").save(os.path.join(out, os.path.basename(f)))
print("done", out)
