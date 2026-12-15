#!/usr/bin/env python3
"""Write the compact JSON evidence for the 2026-12-16 direct-Espresso experiment from a local run
directory (captures, frames, replay reports). Large tensors and media stay in the run directory.

Usage: summarize_espresso_direct.py RUN_DIR EVIDENCE_DIR
RUN_DIR holds capture/ (espresso_capture.c output + frc_flows.f16 + frc_output.rgb48), frames/,
replay_ane.json, replay_e0.json, replay_e5.json and repeatability.json.
"""
import sys, json, hashlib, pathlib, collections
import numpy as np
sys.path.insert(0, str(pathlib.Path(__file__).parent)); import frc_glue as g
run, out = map(pathlib.Path, sys.argv[1:3]); cap = run / 'capture'; fr = run / 'frames'
sha = lambda p: hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
F = lambda n: np.fromfile(cap / f'{n}.bin', '<f2').astype(np.float32)
pl = lambda n, c, h, w: F(n).reshape(c, h, w); il = lambda n, h, w: F(n).reshape(h, w, 2).transpose(2, 0, 1)
rgb = lambda p: np.fromfile(p, '<u2').astype(np.float64).reshape(360, 640, 3)
dump = lambda name, obj: (out / name).write_text(json.dumps(obj, indent=1) + '\n')

# 1. Espresso calls FRC made (from the interposer log), without local file names
log = [json.loads(l) for l in open(cap / 'log.jsonl')]
execs = collections.OrderedDict()
for d in log:
    if 'seq' in d: execs.setdefault(d['seq'], {'seq': d['seq'], 'via': d['via'], 'net': d['net'], 'configuration': d['configuration'], 'bindings': []})['bindings'].append({k: d[k] for k in ('blob', 'width', 'height', 'format')})
dump('frc-espresso-calls.json', {
    'source': 'tools/espresso_capture.c interposed into tools/frc_interpolate.m (split-batch API, 640x360, timeScale 0.5)',
    'create_context_calls': [d['create_context'] for d in log if 'create_context' in d],
    'add_network_calls': [d['add_network'] for d in log if 'add_network' in d],
    'executions': list(execs.values()),
    'format_notes': {'L00h': 'kCVPixelFormatType_OneComponent16Half; C channels stacked vertically (height = C x plane height)',
                     '2C0h': 'kCVPixelFormatType_TwoComponent16Half; interleaved (x, y) flow'}})

# 2. Replays through espresso_run
def replay(p):
    rows = json.load(open(p)); res = []
    for r in rows:
        res.append({'seq': r['seq'], 'net': r['net'], 'model': '/'.join(pathlib.Path(r['model_path']).parts[-2:]), 'returncode': r['returncode'],
                    'execute_ms': r['execute_ms'], 'stderr_tail': r.get('stderr', '').strip().splitlines()[-1:] ,
                    'outputs': [{k: o[k] for k in ('blob', 'elements', 'bit_identical', 'max_abs_diff')} for o in r.get('outputs', [])]})
    return res
dump('replay-ane.json', {'engine': 10007, 'model_root': '~/.local/share/models/apple-compressor/frc', 'executions': replay(run / 'replay_ane.json')})
dump('engine-probe.json', {'note': 'Same replay with other engine numbers. rc -6 is espresso_network_bind_direct_cvpixelbuffer failing; rc -2 is espresso_plan_add_network failing for GridNet, which ships no .espresso.weights.',
                           'engine_0': replay(run / 'replay_e0.json'), 'engine_5': replay(run / 'replay_e5.json'),
                           'gridnet_hwx_variant_test': {'method': 'Copy GridNet .net/.shape plus exactly one H*.espresso.hwx (+precompilation_info) into an empty directory; run espresso_run on the captured inputs.',
                                                        'result': {'none': 'plan_build rc=-1', 'H13': 'plan_build rc=-1', 'H14': 'plan_build rc=-1', 'H15': 'plan_build rc=-1', 'H16': 'executes; output bit-identical to FRC', 'H17': 'plan_build rc=-1', 'H18': 'plan_build rc=-1'}}})

# 3. Glue decoding checks
L = {1: (16, 180, 320), 2: (32, 90, 160), 3: (64, 45, 80), 4: (96, 23, 40), 5: (128, 12, 20)}
feat = {(f, l): pl(f'00{f}_optical_flow_feature_extractor_pyrlite_level_{l}_feature', *L[l]) for f in (0, 1) for l in L}
src = [rgb(fr / f'src{i}.rgb48').transpose(2, 0, 1) / 65535 for i in (5, 6)]
inp = [pl(f'00{i}_optical_flow_feature_extractor_pyrlite_input_image', 3, 360, 640) for i in (0, 1)]
mx = lambda a, b: float(np.abs(a - b).max())
checks = {}
checks['normalization'] = [{'frame': i, 'max_abs_diff': mx(g.normalize(src[i]), inp[i]), 'mean': float(src[i].mean()), 'std': float(src[i].std())} for i in (0, 1)]
c5 = pl('002_optical_flow_estimation_pyrlite_stage5_2', 81, 12, 20)
checks['level5_correlation'] = {'max_abs_diff': mx(g.correlation(feat[(0, 5)], feat[(1, 5)]), c5), 'reference_abs_max': float(np.abs(c5).max())}
for (sa, la, sb, lb, ha, wa, hb, wb, oa, ib) in (('002', 5, '004', 4, 12, 20, 23, 40, '86', '1'), ('004', 4, '006', 3, 23, 40, 45, 80, '86', '1')):
    o = il(f'{sa}_optical_flow_estimation_pyrlite_stage{la}_{oa}', ha, wa); i = il(f'{sb}_optical_flow_estimation_pyrlite_stage{lb}_{ib}', hb, wb)
    checks[f'flow_upsample_{la}_to_{lb}'] = {'max_abs_diff': mx(g.upsample_flow(o, hb, wb), i), 'reference_abs_max': float(np.abs(i).max())}
i4 = il('004_optical_flow_estimation_pyrlite_stage4_1', 23, 40); c4 = pl('004_optical_flow_estimation_pyrlite_stage4_2', 81, 23, 40)
k = g.correlation(feat[(0, 4)], g.backward_warp(feat[(1, 4)], i4))
checks['level4_warped_correlation'] = {'max_abs_diff': mx(k, c4), 'max_abs_diff_interior_5px': float(np.abs(k - c4)[:, 5:-5, 5:-5].max()), 'reference_abs_max': float(np.abs(c4).max())}
x2 = pl('008_optical_flow_estimation_pyrlite_stage2_0', 115, 90, 160); u = g.upsample_flow(il('006_optical_flow_estimation_pyrlite_stage3_86', 45, 80), 90, 160)
checks['level2_packed_input'] = {'layout': 'feature(32) | correlation(81) | upsampled flow(2), planar', 'feature_max_abs_diff': mx(x2[:32], feat[(0, 2)]),
                                 'correlation_max_abs_diff': mx(x2[32:113], g.correlation(feat[(0, 2)], g.backward_warp(feat[(1, 2)], u))), 'flow_max_abs_diff': mx(x2[113:], u)}
ff = np.fromfile(cap / 'frc_flows.f16', '<f2').astype(np.float32).reshape(2, 2, 180, 320)
checks['final_flow_equals_stage1_output'] = {'forward_max_abs_diff': mx(il('010_optical_flow_estimation_pyrlite_stage1_83', 180, 320), ff[0]),
                                            'backward_max_abs_diff': mx(il('011_optical_flow_estimation_pyrlite_stage1_83', 180, 320), ff[1])}
o = pl('012_synthesis_net_GridNet_pyrlite_190', 3, 360, 640); fin = rgb(cap / 'frc_output.rgb48').transpose(2, 0, 1) / 65535
A = np.vstack([o.ravel(), np.ones(o.size)]).T; (a, b), *_ = np.linalg.lstsq(A, fin.ravel(), rcond=None)
checks['gridnet_output_vs_final_frame'] = {'least_squares_fit': f'final = {a:.4f} * out + {b:.4f}', 'mean_abs_residual_0_to_1': float(np.abs(A @ [a, b] - fin.ravel()).mean()),
    'interpretation': 'GridNet output is approximately the normalized midpoint image; FRC filtering/blending and denormalization follow (not decoded).'}
gin = [pl(f'012_synthesis_net_GridNet_pyrlite_{i}', 3, *s) for i, s in zip(range(6), [(360, 640)] * 2 + [(180, 320)] * 2 + [(90, 160)] * 2)]
checks['gridnet_inputs'] = [{'blob': str(i), 'shape': list(x.shape), 'min': float(x.min()), 'max': float(x.max()), 'exact_zero_fraction': float((x == 0).mean())} for i, x in enumerate(gin)]
dump('glue-decoding.json', {'description': 'Checks of tools/frc_glue.py against tensors FRC passed to its networks (forward pass unless noted).', 'checks': checks})

# 4. Standalone flow vs FRC
ref = ff; res = {}
for be in ('espresso', 'numpy'):
    x = np.fromfile(fr / f'flow_standalone_{be}.f16', '<f2').astype(np.float32).reshape(2, 2, 180, 320); res[be] = {}
    for d, name in enumerate(('forward', 'backward')):
        epe = np.sqrt(((x[d] - ref[d]) ** 2).sum(0))
        res[be][name] = {'endpoint_error_mean_px': float(epe.mean()), 'endpoint_error_max_px': float(epe.max()), 'reference_flow_magnitude_max_px': float(np.sqrt((ref[d] ** 2).sum(0)).max())}
dump('flow-standalone.json', {'description': 'tools/frc_flow_standalone.py (no FRC.framework) versus FRC flow for the same frames. Flow at 320x180, in 320x180 pixel units.', 'backends': res})

# 5. Comparisons with Compressor
def metric(a, b):
    d = rgb(a) - rgb(b); mse = (d ** 2).mean(); return {'mae_16bit': float(np.abs(d).mean()), 'psnr_db': float(10 * np.log10(65535 ** 2 / mse)) if mse else None, 'max_abs': int(np.abs(d).max())}
rows = [('Compressor run 2 frame 11', 'cmp11_run2'), ('FRC split-batch, raw RGBAHalf output', 'fb_1'), ('FRC split-batch after ProRes 422 HQ round trip', 'fb_1_rt'),
        ('FRCFrameInterpolator after ProRes round trip', 'fi_1_rt'), ('GridNet output, denormalized only, after ProRes round trip', 'gridnet_denorm_rt'), ('50/50 blend of source frames after ProRes round trip', 'blend_rt')]
dump('compressor-comparison.json', {
    'reference': 'research/local/2026-12-15-midpoint/compressor-2x-run1.mov.mov, output frame 11 (expected midpoint between source frames 5 and 6), decoded by FFmpeg to rgb48le',
    'inputs': 'source frames 5 and 6 of research/local/2026-12-15-midpoint/input.mov, decoded by FFmpeg to rgb48le, then converted to 64RGBAHalf',
    'round_trip': 'ffmpeg scale=out_color_matrix=bt709:out_range=tv, prores_ks profile 3, yuv422p10le, decoded back to rgb48le',
    'midpoint': {label: metric(fr / 'cmp11.rgb48', fr / f'{n}.rgb48') for label, n in rows},
    'source_aligned_control': {'Compressor frame 10 vs decoded source frame 5': metric(fr / 'cmp10.rgb48', fr / 'src5.rgb48'),
                               'Compressor frame 10 vs source frame 5 after ProRes round trip': metric(fr / 'cmp10.rgb48', fr / 'src5_rt.rgb48')},
    'hashes': {n: sha(fr / f'{n}.rgb48') for n in ('src5', 'src6', 'cmp10', 'cmp11', 'fb_1')}})
rep = json.load(open(run / 'repeatability.json'))
for v in rep.values(): v.pop('max_abs_small_variation', None)
dump('repeatability.json', {'description': '20 runs of tools/frc_interpolate.m per API on the same frame pair; MAE (16-bit units) against the first reference run of that API.', 'results': rep})
print('wrote', sorted(p.name for p in out.iterdir()))
