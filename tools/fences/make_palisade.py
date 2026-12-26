"""Builds the log palisade fence folder from its shadow-free pieces (see unshadow.py): a strip
of one square (four logs, a log on every grid point) and joint pieces cut around the crossing
log of the cross, T and corner pieces, and the ends of the straight piece. The other joints are
those turned (the app turns them).
Usage: make_palisade.py CLEAN_DIR OUT_FOLDER"""
import sys, os
import numpy as np
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import make_fence as mf

mf.CLEAN, out = sys.argv[1], sys.argv[2]
PX = mf.PX
straight = mf.load("96499_SDTF_Log_Wall_8_2x4.png")
# Top to bottom: from the centre of the second log (row 189) one square on, on the logs' column
# (158), with the strip's seam cut through the neck between two logs.
sv = mf.strip_v(straight, 189, PX, 30, 158 - 40, 158 + 40)
mf.save(sv, os.path.join(out, "fence_strip_v_1sq.png"))
# Left to right: the same turned a quarter clockwise (its left side, lit, faces up).
mf.save(np.rot90(sv, k=-1), os.path.join(out, "fence_strip_1sq.png"))

S = 2 * PX
# (picture, crossing log centre x, y, arms)
for f, cx, cy, m in [
    ("96497_SDTF_Log_Wall_6_4x4.png", 263, 296, 15),   # cross
    ("96500_SDTF_Log_Wall_9_3x4.png", 158, 298, 7),    # N E S
    ("96492_SDTF_Log_Wall_10_3x31.png", 155, 154, 6),  # E S
    ("96495_SDTF_Log_Wall_4_3x3.png", 121, 261, 3),    # N E
    ("96499_SDTF_Log_Wall_8_2x4.png", 158, 155, 4),    # end, going down
    ("96499_SDTF_Log_Wall_8_2x4.png", 158, 402, 1),    # end, going up
]:
    mf.save(mf.crop_centered(mf.load(f), cx, cy, S), os.path.join(out, mf.name(m)))
print("done", out)
