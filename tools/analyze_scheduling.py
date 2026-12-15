#!/usr/bin/env python3
"""Test coarse frame alignment with sampled RGB and neighboring-frame mixtures.

Linear mixtures are not optical-flow predictions. Fitted weights are diagnostic
and must not be reported as observed runtime interpolation phases.
"""

import argparse
from array import array
import json
import math
from pathlib import Path
import subprocess
import sys

from compare_movies import inspect


def read_samples(path, count, width, height):
    command = [
        'ffmpeg', '-v', 'error', '-threads', '1', '-noautorotate',
        '-i', str(path), '-map', '0:v:0', '-an',
        '-vf', 'scale=in_range=tv:out_range=pc:in_color_matrix=bt709,format=rgb48le',
        '-frames:v', str(count), '-fps_mode', 'passthrough', '-threads', '1',
        '-f', 'rawvideo', '-pix_fmt', 'rgb48le', '-',
    ]
    data = subprocess.check_output(command)
    size = width * height * 3 * 2
    if len(data) != size * count:
        raise ValueError(f'Unexpected decoded frame count: {path}')
    frames = []
    for index in range(count):
        values = array('H', data[index * size:(index + 1) * size])
        if sys.byteorder != 'little':
            values.byteswap()
        frames.append(values[::17])
    return frames


def mse(a, b):
    return sum((x - y) ** 2 for x, y in zip(a, b)) / len(a)


def linear_fit(target, first, second):
    delta = [b - a for a, b in zip(first, second)]
    denominator = sum(d * d for d in delta)
    weight = max(0, min(1, sum(
        (x - a) * d for x, a, d in zip(target, first, delta)
    ) / denominator)) if denominator else 0
    error = sum((x - (a + weight * d)) ** 2 for x, a, d in zip(
        target, first, delta
    )) / len(target)
    return {
        'weight_next': weight, 'mse_16bit': error,
        'psnr_db': 10 * math.log10(65535 ** 2 / error) if error else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compressor', type=Path, required=True)
    parser.add_argument('--source', type=Path, required=True)
    parser.add_argument('--identity', type=Path, required=True)
    parser.add_argument('--vt', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists():
        parser.error('Output already exists')
    inputs = {name: inspect(path) for name, path in (
        ('compressor', args.compressor), ('input', args.source),
        ('compressor_identity', args.identity), ('vt_2x', args.vt)
    )}
    width = inputs['input']['stream']['width']
    height = inputs['input']['stream']['height']
    for name, info in inputs.items():
        expected_rate = '48/1' if name in ('compressor', 'vt_2x') else '24/1'
        if info['stream']['avg_frame_rate'] != expected_rate:
            parser.error(f'{name} must have frame rate {expected_rate}')
        if (info['stream']['width'], info['stream']['height']) != (width, height):
            parser.error('Input resolutions must match')
    targets = read_samples(args.compressor, 6, width, height)
    references = [
        ('input', read_samples(args.source, 5, width, height), 24),
        ('compressor_identity', read_samples(args.identity, 5, width, height), 24),
        ('vt_2x', read_samples(args.vt, 10, width, height), 48),
    ]
    rows = []
    for index, target in enumerate(targets):
        row = {'compressor_frame': index, 'movie_timestamp': f'{index}/48',
               'nearest_source_tests': [], 'linear_blend_fits': []}
        for label, frames, fps in references:
            candidates = [
                {'frame': j, 'source_position': j * 24 / fps, 'mse_16bit': mse(target, frame)}
                for j, frame in enumerate(frames)
            ]
            row['nearest_source_tests'].append({
                'reference': label, 'candidates': candidates,
                'best_frame': min(candidates, key=lambda entry: entry['mse_16bit'])['frame'],
            })
            for j in range(len(frames) - 1):
                if abs(j * 24 / fps - index / 2) <= 1:
                    fit = linear_fit(target, frames[j], frames[j + 1])
                    row['linear_blend_fits'].append({
                        'reference': label, 'frame_pair': [j, j + 1],
                        'estimated_source_position': (j + fit['weight_next']) * 24 / fps,
                        **fit,
                    })
        rows.append(row)
    report = {
        'scope': 'Diagnostic sampled RGB16 comparisons of first six frames; linear mixtures are not optical-flow predictions and fitted phases do not prove runtime interpolation parameters.',
        'decode': 'Same fixed limited Rec.709 to RGB48 conversion as compare_movies.py',
        'sampling': f'Every seventeenth interleaved RGB component; {len(targets[0])} components per {width}x{height} frame',
        'inputs': inputs, 'rows': rows,
    }
    with args.output.open('x') as stream:
        json.dump(report, stream, indent=2, allow_nan=False)
        stream.write('\n')
    print(args.output)


if __name__ == '__main__':
    main()
