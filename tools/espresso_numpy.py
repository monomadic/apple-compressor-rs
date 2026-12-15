#!/usr/bin/env python3
"""Minimal NumPy interpreter for FRC's plain-f16 Espresso graphs (convolution, activation, concat,
elementwise, deconvolution) used to check whether the .espresso.weights layout and layer semantics
have been decoded correctly. Not an Apple implementation; float32 accumulation on the CPU.

Usage: espresso_numpy.py NET.espresso.net CONFIG in:BLOB=FILE:WxH:FMT ... out:BLOB=FILE:WxH:FMT ...
FMT L00h: float16 planes stacked vertically (H = channels * height); 2C0h: interleaved float16 pairs.
These match the pixel buffers captured from FRC by espresso_capture.c.
For each out: binding the reference file is compared with the NumPy result.
"""
import sys, json, re, ctypes, struct, pathlib
import numpy as np

def decode_graph(path):
    lib = ctypes.CDLL('/usr/lib/libcompression.dylib'); f = lib.compression_decode_buffer
    f.restype = ctypes.c_size_t; f.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_int]
    b = open(path, 'rb').read(); n = int.from_bytes(b[12:20], 'big'); out = ctypes.create_string_buffer(n); src = ctypes.create_string_buffer(b[28:])
    assert b[:4] == b'pbze' and f(out, n, src, len(b) - 28, None, 0x801) == n
    return json.loads(re.sub(r',(?=\s*[}\]])', '', out.raw[:n].decode()))

def read_weights(path):
    """Observed layout: u64 entry count N, then N (u64 blob id, u64 byte size) pairs, then the blobs
    back to back in table order."""
    b = open(path, 'rb').read(); n = struct.unpack_from('<Q', b, 0)[0]; off = 8 + 16 * n; blobs = {}
    for i in range(n):
        bid, size = struct.unpack_from('<QQ', b, 8 + 16 * i); blobs[bid] = b[off:off + size]; off += size
    if off != len(b): raise ValueError(f'weights layout mismatch: consumed {off} of {len(b)} bytes')
    return blobs

def conv(x, w, b, stride, pad, groups):
    c, h, wd = x.shape; k_out, k_in, ky, kx = w.shape
    xp = np.pad(x, ((0, 0), (pad[0], pad[1]), (pad[2], pad[3])))
    oh = (h + pad[0] + pad[1] - ky) // stride[0] + 1; ow = (wd + pad[2] + pad[3] - kx) // stride[1] + 1
    out = np.zeros((k_out, oh, ow), np.float32); gi = c // groups; go = k_out // groups
    for g in range(groups):
        xs = xp[g * gi:(g + 1) * gi]
        cols = np.stack([xs[:, dy:dy + stride[0] * oh:stride[0], dx:dx + stride[1] * ow:stride[1]] for dy in range(ky) for dx in range(kx)], 1)  # gi, ky*kx, oh, ow
        out[g * go:(g + 1) * go] = np.einsum('oik,ikhw->ohw', w[g * go:(g + 1) * go].reshape(go, gi, ky * kx), cols, optimize=True)
    return out + (b[:, None, None] if b is not None else 0)

def run(net_path, cfg, inputs):
    g = decode_graph(net_path); blobs = read_weights(pathlib.Path(net_path).with_name(g['storage']))
    f16 = lambda i: np.frombuffer(blobs[i], '<f2').astype(np.float32); f32 = lambda i: np.frombuffer(blobs[i], '<f4')
    t = dict(inputs)
    for l in g['layers']:
        x = [t[n] for n in l['bottom'].split(',')]; typ = l['type']
        if typ in ('convolution', 'deconvolution'):
            cin, cout, ky, kx, grp = l['K'], l['C'], l['Ny'], l['Nx'], l.get('n_groups', 1)
            w = f16(l['blob_weights_f16']); b = f32(l['blob_biases']) if l.get('has_biases') else None
            if b is not None and b.size != cout: b = np.frombuffer(blobs[l['blob_biases']], '<f2').astype(np.float32)
            s = (l.get('stride_y', 1), l.get('stride_x', 1))
            if typ == 'convolution':
                y = conv(x[0], w.reshape(cout, cin // grp, ky, kx), b, s, (l['pad_t'], l['pad_b'], l['pad_l'], l['pad_r']), grp)
            else:  # depthwise 2x2 stride-2 transposed convolution (the only form in these graphs)
                assert grp == cin == cout and (ky, kx) == s; w = w.reshape(cout, ky, kx); c, h, wd = x[0].shape
                y = (x[0][:, :, None, :, None] * w[:, None, :, None, :]).reshape(c, h * ky, wd * kx)
                if b is not None: y = y + b[:, None, None]
        elif typ == 'activation':
            if l['mode'] == 2: y = np.where(x[0] > 0, x[0], x[0] * l['alpha'])            # leaky ReLU
            elif l['mode'] == 4: a = f32(l['weights']['params_prelu']) if len(blobs[l['weights']['params_prelu']]) == 4 * x[0].shape[0] else f16(l['weights']['params_prelu']); y = np.where(x[0] > 0, x[0], x[0] * a[:, None, None])  # PReLU
            elif l['mode'] == 0: y = np.maximum(x[0], 0)
            else: raise NotImplementedError(f"activation mode {l['mode']}")
        elif typ == 'concat': y = np.concatenate(x, 0)
        elif typ == 'elementwise':
            assert l['operation'] == 0 and len(x) == 2; y = x[0] + x[1]
        else: raise NotImplementedError(typ)
        t[l['top']] = y.astype(np.float16).astype(np.float32)  # round each layer output to f16 as stored blobs are
    return t

def load_blob(file, w, h, fmt):
    a = np.fromfile(file, '<f2').astype(np.float32)
    if fmt == '2C0h': return a.reshape(h, w, 2).transpose(2, 0, 1)   # interleaved (x, y) pairs
    return a.reshape(h, w)                                            # L00h: planes stacked vertically

if __name__ == '__main__':
    net, cfg, specs = sys.argv[1], sys.argv[2], sys.argv[3:]; ins = {}; outs = []
    ishape = decode_graph(net)['configurations'][cfg]['input_shapes']
    for s in specs:
        kind, rest = s.split(':', 1); blob, rest = rest.split('=', 1); file, dims, fmt = rest.rsplit(':', 2); w, h = map(int, dims.split('x'))
        a = load_blob(file, w, h, fmt)
        if kind == 'out': outs.append((blob, a, fmt)); continue
        ins[blob] = a if a.ndim == 3 else a.reshape(-1, ishape[blob]['h'], w)
    for blob, shp in ishape.items():   # FRC leaves the coarsest stage's flow input unbound; assume zeros
        if blob not in ins: ins[blob] = np.zeros((shp['k'], shp['h'], shp['w']), np.float32); print(f'note: input {blob} unbound, using zeros', file=sys.stderr)
    t = run(net, cfg, ins); res = []
    for blob, ref, fmt in outs:
        y = t[blob]; ref = ref if ref.ndim == 3 else ref.reshape(y.shape[0], -1, ref.shape[1])
        d = np.abs(y - ref)
        res.append({'blob': blob, 'shape': list(y.shape), 'max_abs_diff': float(d.max()), 'mean_abs_diff': float(d.mean()),
                    'ref_abs_max': float(np.abs(ref).max()), 'max_diff_relative_to_range': float(d.max() / max(np.abs(ref).max(), 1e-6))})
    print(json.dumps(res))
