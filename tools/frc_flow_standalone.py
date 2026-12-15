#!/usr/bin/env python3
"""Bidirectional optical flow from FRC's copied Espresso graphs, without FRC.framework.

The networks run either on the Neural Engine through tools/espresso_run (private Espresso API) or in
tools/espresso_numpy.py on the CPU. The glue between networks is a NumPy re-implementation of what
FRC was observed to feed them (macOS 26.5, 640x360, usage 9); see the 2026-12-16 evidence report.

Usage: frc_flow_standalone.py FIRST.rgb48 SECOND.rgb48 WIDTH HEIGHT OUT.f16 --models DIR
         [--backend espresso|numpy] [--runner PATH] [--work DIR]
OUT holds forward then backward flow, each as float16 x plane then y plane at half resolution,
in half-resolution pixel units (the layout tools/frc_interpolate.m writes with FRC_FLOW_OUT).
"""
import argparse, os, subprocess, sys, tempfile, pathlib
import numpy as np
sys.path.insert(0, str(pathlib.Path(__file__).parent)); import espresso_numpy as en

ap = argparse.ArgumentParser(); ap.add_argument('first'); ap.add_argument('second'); ap.add_argument('width', type=int); ap.add_argument('height', type=int)
ap.add_argument('out'); ap.add_argument('--models', required=True); ap.add_argument('--backend', default='espresso'); ap.add_argument('--runner')
ap.add_argument('--work'); a = ap.parse_args()
W, H = a.width, a.height; cfg = f'landscape{W}x{H}'; work = a.work or tempfile.mkdtemp(); os.makedirs(work, exist_ok=True)
NET = lambda n: os.path.join(a.models, 'NetworksOrig', n + '.espresso.net')

def run_net(name, inputs, outputs):
    """inputs: {blob: array (c,h,w)}; outputs: {blob: (c,h,w)} -> {blob: array}."""
    if a.backend == 'numpy':
        t = en.run(NET(name), cfg, inputs); return {b: t[b] for b in outputs}
    args = [a.runner, NET(name), cfg]; res = {}
    for b, x in inputs.items():
        p = os.path.join(work, f'{name}_{b}.in'); c, h, w = x.shape
        if c == 2 and b == '1': x.transpose(1, 2, 0).astype('<f2').tofile(p); args.append(f'in:{b}={p}:{w}x{h}:2C0h')   # flow inputs are interleaved
        else: x.astype('<f2').tofile(p); args.append(f'in:{b}={p}:{w}x{c * h}:L00h')
    for b, (c, h, w) in outputs.items():
        p = os.path.join(work, f'{name}_{b}.out'); fmt = '2C0h' if c == 2 else 'L00h'
        args.append(f'out:{b}={p}:{w}x{h if c == 2 else c * h}:{fmt}')
    subprocess.run(args, check=True, capture_output=True)
    for b, (c, h, w) in outputs.items():
        d = np.fromfile(os.path.join(work, f'{name}_{b}.out'), '<f2').astype(np.float32)
        res[b] = d.reshape(h, w, 2).transpose(2, 0, 1) if c == 2 else d.reshape(c, h, w)
    return res

from frc_glue import normalize, backward_warp, upsample_flow, correlation

def load(p):
    x = np.fromfile(p, '<u2').astype(np.float32).reshape(H, W, 3).transpose(2, 0, 1) / 65535
    return normalize(x).astype(np.float16).astype(np.float32)

f16 = lambda x: x.astype(np.float16).astype(np.float32)
imgs = [load(a.first), load(a.second)]
levels = {}
for i in range(2):
    sizes = {}
    hh, ww = H, W
    for l in range(1, 6): hh, ww = (hh + 1) // 2, (ww + 1) // 2; sizes[l] = (hh, ww)
    ch = {1: 16, 2: 32, 3: 64, 4: 96, 5: 128}
    levels[i] = run_net('optical_flow_feature_extractor_pyrlite', {'input_image': imgs[i]},
                        {f'level_{l}_feature': (ch[l], *sizes[l]) for l in range(1, 6)})
flows = []
for first, second in ((0, 1), (1, 0)):
    flow = None
    for l in range(5, 0, -1):
        fa = levels[first][f'level_{l}_feature']; fb = levels[second][f'level_{l}_feature']; c, h, w = fa.shape
        up = np.zeros((2, h, w), np.float32) if flow is None else f16(upsample_flow(flow, h, w))
        corr = f16(correlation(fa, backward_warp(fb, up)))
        name = f'optical_flow_estimation_pyrlite_stage{l}'
        if l >= 3: out = run_net(name, {'0': fa, '2': corr, '1': up}, {'86': (2, h, w)})['86']
        else: out = run_net(name, {'0': np.concatenate([fa, corr, up])}, {'83': (2, h, w)})['83']
        flow = out
    flows.append(flow)
np.stack(flows).astype('<f2').tofile(a.out)
print(f'wrote {a.out}: 2 x 2 x {flows[0].shape[1]} x {flows[0].shape[2]} float16', file=sys.stderr)
