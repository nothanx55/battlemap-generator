"""Removes a baked-in black drop shadow from top-down asset PNGs while keeping the object's own
edge pixels, then adds an even soft dark glow. Usage: unshadow.py SRC_DIR OUT_DIR

Each pixel is taken as the object (colour C, coverage a) laid over a black shadow of strength s:
    A = a + s (1 - a),   colour = C a / A.
s is known where only shadow shows (pure black, see-through pixels) and is carried smoothly into
the object's edge from there, so  a = (A - s) / (1 - s)  and  C = colour * A / a."""
import sys, os
import numpy as np
from PIL import Image
from scipy import ndimage

def params(name):
    # Glow (sigma in px, strength) at 140 px per square, as on the lit side of the originals.
    if "Log_Wall" in name:
        return (3.0, 0.55)
    return (2.2, 0.54) if ("Stick" in name or "Wood Fence" in name) else (4.5, 0.56)

def clean(path, glow_on=True):
    a = np.array(Image.open(path).convert("RGBA")).astype(np.float64)
    rgb, A = a[..., :3], a[..., 3] / 255.0
    lum = rgb.max(-1)
    shadow_only = ((lum <= 2) & (A < 0.99)) | (A == 0)
    # Shadow strength: known on shadow-only pixels, spread into the rest (normalised blur, then
    # the nearest known value where the blur does not reach).
    known = shadow_only.astype(np.float64)
    s = np.zeros_like(A)
    for sigma in (1.5, 3.0, 6.0):
        num = ndimage.gaussian_filter(A * known, sigma)
        den = ndimage.gaussian_filter(known, sigma)
        est = np.where(den > 1e-3, num / np.maximum(den, 1e-9), np.nan)
        s = np.where((s == 0) & ~np.isnan(est), est, s)
    s = np.where(shadow_only, A, s)
    s = np.clip(np.nan_to_num(s), 0, 0.95)
    cov = np.where(A >= 0.99, 1.0, np.clip((A - s) / (1 - s), 0, 1))
    cov = np.where(shadow_only, 0.0, cov)
    col = np.where(cov[..., None] > 1e-3, rgb * (A / np.maximum(cov, 1e-3))[..., None], 0)
    col = np.clip(col, 0, 255)
    if glow_on:
        sigma, strength = params(os.path.basename(path))
        glow = np.clip(ndimage.gaussian_filter(cov, sigma) * strength, 0, 1)
    else:
        glow = np.zeros_like(cov)
    out_a = cov + glow * (1 - cov)
    out_rgb = np.where(out_a[..., None] > 0, col * cov[..., None] / np.maximum(out_a, 1e-6)[..., None], 0)
    return np.dstack([out_rgb, out_a * 255]).round().clip(0, 255).astype(np.uint8)

src, dst = sys.argv[1], sys.argv[2]
for f in sorted(os.listdir(src)):
    if f.lower().endswith(".png"):
        Image.fromarray(clean(os.path.join(src, f)), "RGBA").save(os.path.join(dst, f))
