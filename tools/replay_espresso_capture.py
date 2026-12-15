#!/usr/bin/env python3
"""Replay every network execution recorded by espresso_capture.c through espresso_run, then
compare the standalone outputs with the outputs FRC produced in-process.

Usage: replay_espresso_capture.py CAPTURE_DIR ESPRESSO_RUN MODEL_ROOT OUT_DIR [--engine N] [--json report.json]
MODEL_ROOT contains Networks/ and NetworksOrig/ (e.g. ~/.local/share/models/apple-compressor/frc).
Bound blobs that some layer produces are compared as outputs (this includes intermediate
feature levels); blobs no layer produces are graph inputs and are fed from the capture.
"""
import argparse, json, os, re, struct, subprocess, ctypes, math, pathlib, collections
ap = argparse.ArgumentParser(); ap.add_argument("capture"); ap.add_argument("runner"); ap.add_argument("models"); ap.add_argument("out")
ap.add_argument("--engine", default="10007"); ap.add_argument("--json"); a = ap.parse_args()
os.makedirs(a.out, exist_ok=True)
lib = ctypes.CDLL('/usr/lib/libcompression.dylib'); dec = lib.compression_decode_buffer
dec.restype = ctypes.c_size_t; dec.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_int]
def graph(path):
    b = open(path, 'rb').read(); n = int.from_bytes(b[12:20], 'big'); out = ctypes.create_string_buffer(n); src = ctypes.create_string_buffer(b[28:])
    if dec(out, n, src, len(b) - 28, None, 0x801) != n: raise ValueError(path)
    return json.loads(re.sub(r',(?=\s*[}\]])', '', out.raw[:n].decode()))
def outputs_of(path):
    g = graph(path); prod = set()
    for l in g['layers']: prod |= set(l['top'].split(','))
    return prod
def halves(p):
    d = open(p, 'rb').read(); return struct.unpack(f'<{len(d)//2}e', d)
recs = collections.defaultdict(list); nets = {}
for line in open(os.path.join(a.capture, 'log.jsonl')):
    d = json.loads(line)
    if 'add_network' in d: nets[pathlib.Path(d['add_network']['path']).name[:-len('.espresso.net')]] = d['add_network']['path']
    if 'seq' in d: recs[d['seq']].append(d)
report = []
for seq in sorted(recs):
    r = recs[seq]; name = r[0]['net']; src = pathlib.Path(nets[name]); local = pathlib.Path(a.models) / src.parent.name / src.name
    outs = outputs_of(local); args = [a.runner, '--engine', a.engine, str(local), r[0]['configuration']]; cmp = []
    for b in r:
        dims = f"{b['width']}x{b['height']}:{b['format']}"; cap = os.path.join(a.capture, b['file'])
        if b['blob'] in outs:
            mine = os.path.join(a.out, b['file']); args.append(f"out:{b['blob']}={mine}:{dims}"); cmp.append((b['blob'], cap, mine))
        else: args.append(f"in:{b['blob']}={cap}:{dims}")
    p = subprocess.run(args, capture_output=True, text=True)
    row = {'seq': seq, 'net': name, 'model_path': str(local), 'configuration': r[0]['configuration'], 'returncode': p.returncode,
           'execute_ms': [float(x) for x in re.findall(r'execute_sync rc=0 ([0-9.]+) ms', p.stderr)]}
    if p.returncode: row['stderr'] = p.stderr[-500:]
    for blob, cap, mine in cmp:
        x = halves(cap); y = halves(mine) if os.path.exists(mine) else ()
        diffs = [abs(u - v) for u, v in zip(x, y) if not (math.isnan(u) and math.isnan(v))]
        row.setdefault('outputs', []).append({'blob': blob, 'elements': len(x), 'bit_identical': open(cap, 'rb').read() == (open(mine, 'rb').read() if y else b''),
            'max_abs_diff': max(diffs) if diffs else None, 'mean_abs_diff': sum(diffs) / len(diffs) if diffs else None,
            'reference_abs_max': max(abs(v) for v in x)})
    report.append(row); print(json.dumps(row))
if a.json: json.dump(report, open(a.json, 'w'), indent=1)
