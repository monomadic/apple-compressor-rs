"""Summarize repeated FRC outputs: MAE of each out_N.rgb48 in DIR against their per-pixel median.
usage: python frc_repeat_outliers.py DIR [first.rgb48 second.rgb48]   (needs numpy)
Outliers are runs with MAE > 100 (16-bit units); with the source pair, also reports MAE against a 50/50 blend."""
import sys, glob, re, json, numpy as np
d = sys.argv[1]
files = sorted(glob.glob(f"{d}/out_*.rgb48"), key=lambda p: int(re.findall(r"out_(\d+)", p)[0]))
arrs = [np.fromfile(f, dtype="<u2").astype(np.float32) for f in files]
stack = np.stack(arrs); ref = np.median(stack, axis=0)
blend = (np.fromfile(sys.argv[2], "<u2").astype(np.float32) + np.fromfile(sys.argv[3], "<u2").astype(np.float32)) / 2 if len(sys.argv) > 3 else None
maes = [float(np.abs(a - ref).mean()) for a in arrs]
out = {"runs": len(arrs), "distinct": len({a.tobytes() for a in arrs}),
       "mae_vs_median": [round(m, 3) for m in maes],
       "max_small": round(max([m for m in maes if m < 100] or [0]), 3),
       "outliers": [(int(re.findall(r"out_(\d+)", f)[0]), round(m, 1)) for f, m in zip(files, maes) if m > 100]}
if blend is not None:
    out["median_mae_vs_blend"] = round(float(np.abs(ref - blend).mean()), 2)
    out["outlier_mae_vs_blend"] = [round(float(np.abs(a - blend).mean()), 1) for a, m in zip(arrs, maes) if m > 100]
print(json.dumps(out))
