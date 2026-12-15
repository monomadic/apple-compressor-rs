"""NumPy re-implementation of the operations FRC performs between its optical-flow networks, as
decoded from captured tensors (macOS 26.5, FRC 1.0 build 242). Not Apple code."""
import numpy as np

def normalize(rgb):
    """rgb: (3,h,w) in [0,1]. FRC 'self normalization': one mean and one population std per frame."""
    return (rgb - rgb.mean()) / rgb.std()

def bilinear_zero(img, ys, xs):
    """Bilinear sampling; each tap outside the image contributes zero."""
    c, h, w = img.shape; y0 = np.floor(ys).astype(int); x0 = np.floor(xs).astype(int); fy = ys - y0; fx = xs - x0
    tap = lambda yy, xx: img[:, np.clip(yy, 0, h - 1), np.clip(xx, 0, w - 1)] * ((yy >= 0) & (yy < h) & (xx >= 0) & (xx < w))
    return tap(y0, x0) * (1 - fy) * (1 - fx) + tap(y0, x0 + 1) * (1 - fy) * fx + tap(y0 + 1, x0) * fy * (1 - fx) + tap(y0 + 1, x0 + 1) * fy * fx

def backward_warp(img, flow):
    """Sample img at (x + flow_x, y + flow_y); flow in pixels of this level."""
    h, w = img.shape[1:]; yy, xx = np.meshgrid(np.arange(h), np.arange(w), indexing='ij')
    return bilinear_zero(img, yy + flow[1], xx + flow[0])

def upsample_flow(f, h, w):
    """2x bilinear with half-pixel centres and edge clamp, flow values doubled. Output size (h, w)
    may be odd (e.g. 23 rows from 12)."""
    c, hi, wi = f.shape; yy, xx = np.meshgrid(np.arange(h), np.arange(w), indexing='ij')
    ys = np.clip((yy + 0.5) / 2 - 0.5, 0, None); xs = np.clip((xx + 0.5) / 2 - 0.5, 0, None)
    y0 = np.floor(ys).astype(int); x0 = np.floor(xs).astype(int); fy = ys - y0; fx = xs - x0
    g = lambda yy, xx: f[:, np.clip(yy, 0, hi - 1), np.clip(xx, 0, wi - 1)]
    return 2 * (g(y0, x0) * (1 - fy) * (1 - fx) + g(y0, x0 + 1) * (1 - fy) * fx + g(y0 + 1, x0) * fy * (1 - fx) + g(y0 + 1, x0 + 1) * fy * fx)

def correlation(f1, f2, r=4):
    """81-channel cost volume, channel = (dy + 4) * 9 + (dx + 4), mean over feature channels, zero padding."""
    c, h, w = f1.shape; p = np.pad(f2, ((0, 0), (r, r), (r, r)))
    return np.stack([(f1 * p[:, r + dy:r + dy + h, r + dx:r + dx + w]).sum(0) for dy in range(-r, r + 1) for dx in range(-r, r + 1)]) / c
