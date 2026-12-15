#!/usr/bin/env python3
"""Compare decoded SDR Rec.709 movies, with exact CFR timeline validation.

Metrics include decoding, color conversion, and any lossy encoding in the movies.
They are not a comparison of pre-encode interpolation tensors. Requires ffmpeg
and ffprobe; uses only Python's standard library.
"""

import argparse
from array import array
from fractions import Fraction
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


def inspect(path):
    command = [
        'ffprobe', '-v', 'error', '-select_streams', 'v:0',
        '-show_entries',
        'stream=codec_name,width,height,pix_fmt,avg_frame_rate,time_base,'
        'color_range,color_space,color_transfer,color_primaries:'
        'frame=best_effort_timestamp,duration,pkt_duration',
        '-of', 'json', str(path),
    ]
    data = json.loads(subprocess.check_output(command, text=True))
    if len(data.get('streams', [])) != 1 or not data.get('frames'):
        raise ValueError(f'No decoded video frames: {path}')
    stream = data['streams'][0]
    rate = Fraction(stream['avg_frame_rate'])
    time_base = Fraction(stream['time_base'])
    if rate <= 0 or time_base <= 0:
        raise ValueError(f'Invalid frame rate or time base: {path}')
    # These are fixed conversion assumptions, not automatic color management.
    for key in ('color_space', 'color_transfer', 'color_primaries'):
        if stream.get(key, 'unknown') not in ('bt709', 'unknown'):
            raise ValueError(f'{path}: {key} is not Rec.709')
    if stream.get('color_range', 'unknown') not in ('tv', 'unknown'):
        raise ValueError(f'{path}: input is not limited range')
    missing_tags = [key for key in (
        'color_range', 'color_space', 'color_transfer', 'color_primaries'
    ) if stream.get(key, 'unknown') == 'unknown']
    timestamps = []
    duration_checks = 0
    for index, frame in enumerate(data['frames']):
        actual = int(frame['best_effort_timestamp']) * time_base
        expected = Fraction(index, 1) / rate
        if actual != expected:
            raise ValueError(f'{path}: frame {index} timestamp {actual} != {expected}')
        timestamps.append(str(actual))
        duration = frame.get('duration', frame.get('pkt_duration'))
        if duration is not None:
            if int(duration) * time_base != 1 / rate:
                raise ValueError(f'{path}: frame {index} duration is not one frame')
            duration_checks += 1
    return {
        'path': str(path.resolve()), 'file_sha256': sha256_file(path),
        'stream': stream, 'frames': len(data['frames']),
        'timestamps_seconds': timestamps, 'exact_zero_based_cfr': True,
        'frame_durations_checked': duration_checks,
        'assumed_missing_color_tags': missing_tags,
    }


def decoder(path, error_log):
    command = [
        'ffmpeg', '-v', 'error', '-threads', '1', '-noautorotate',
        '-i', str(path), '-map', '0:v:0', '-an', '-sn', '-dn',
        '-vf', 'scale=in_range=tv:out_range=pc:in_color_matrix=bt709,format=rgb48le',
        '-fps_mode', 'passthrough', '-threads', '1',
        '-f', 'rawvideo', '-pix_fmt', 'rgb48le', '-',
    ]
    return subprocess.Popen(command, stdout=subprocess.PIPE, stderr=error_log), command


def read_frame(stream, size):
    chunks = []
    remaining = size
    while remaining:
        chunk = stream.read(remaining)
        if not chunk:
            break
        chunks.append(chunk)
        remaining -= len(chunk)
    result = b''.join(chunks)
    if len(result) != size:
        raise ValueError(f'Truncated decoded frame: {len(result)} of {size} bytes')
    return result


def summary(rows):
    samples = sum(row['samples'] for row in rows)
    if not samples:
        return {'frames': 0, 'samples': 0}
    squared = sum(row['sum_squared_error'] for row in rows)
    return {
        'frames': len(rows), 'samples': samples,
        'different_samples': sum(row['different_samples'] for row in rows),
        'exact_decoded_equality': all(row['different_samples'] == 0 for row in rows),
        'max_abs_16bit': max(row['max_abs_16bit'] for row in rows),
        'mean_abs_16bit': sum(row['sum_abs_error'] for row in rows) / samples,
        'rmse_16bit': math.sqrt(squared / samples),
        'psnr_db': 10 * math.log10(65535 ** 2 * samples / squared) if squared else None,
    }


def compare(left, right, grouping):
    count = left['frames']
    width, height = left['stream']['width'], left['stream']['height']
    frame_size = width * height * 3 * 2
    hashes = [hashlib.sha256(), hashlib.sha256()]
    rows, processes, commands = [], [], []
    with tempfile.TemporaryFile() as left_log, tempfile.TemporaryFile() as right_log:
        try:
            for info, log in zip((left, right), (left_log, right_log)):
                process, command = decoder(info['path'], log)
                processes.append(process)
                commands.append(command)
            for index in range(count):
                data = [read_frame(process.stdout, frame_size) for process in processes]
                for digest, chunk in zip(hashes, data):
                    digest.update(chunk)
                different = absolute = squared = maximum = 0
                if data[0] != data[1]:
                    samples = [array('H', chunk) for chunk in data]
                    if sys.byteorder != 'little':
                        for values in samples:
                            values.byteswap()
                    for a, b in zip(*samples):
                        delta = abs(a - b)
                        different += delta != 0
                        absolute += delta
                        squared += delta * delta
                        maximum = max(maximum, delta)
                kind = 'all' if grouping == 'all' else (
                    'tail' if index >= count - 2 else
                    'original' if index % 2 == 0 else 'midpoint'
                )
                rows.append({
                    'frame': index, 'kind': kind,
                    'timestamp_seconds': left['timestamps_seconds'][index],
                    'samples': width * height * 3, 'different_samples': different,
                    'max_abs_16bit': maximum, 'sum_abs_error': absolute,
                    'sum_squared_error': squared,
                    'decoded_sha256': [hashlib.sha256(chunk).hexdigest() for chunk in data],
                })
            for process, log in zip(processes, (left_log, right_log)):
                if process.stdout.read(1):
                    raise ValueError('Decoder produced more frames than ffprobe reported')
                if process.wait() != 0:
                    log.seek(0)
                    raise RuntimeError(log.read().decode(errors='replace'))
        finally:
            for process in processes:
                if process.poll() is None:
                    process.terminate()
                process.wait()
                process.stdout.close()
    groups = ('all',) if grouping == 'all' else ('original', 'midpoint', 'tail')
    return {
        'decoded_sha256': [digest.hexdigest() for digest in hashes],
        'decode_commands': commands, 'all': summary(rows),
        'groups': {kind: summary([row for row in rows if row['kind'] == kind]) for kind in groups},
        'per_frame': rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('left', type=Path)
    parser.add_argument('right', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--grouping', choices=('midpoint', 'all'), default='midpoint')
    parser.add_argument('--source-fps', type=Fraction, default=Fraction(24))
    parser.add_argument('--source-frames', type=int, default=24)
    args = parser.parse_args()
    if args.output.exists():
        parser.error('Output already exists; choose a new report path')
    if args.source_fps <= 0 or args.source_frames < 2:
        parser.error('Source fps must be positive and source frames must be at least two')
    left, right = inspect(args.left), inspect(args.right)
    for key in ('width', 'height'):
        if left['stream'][key] != right['stream'][key]:
            parser.error(f'Mismatched {key}')
    if left['frames'] != right['frames'] or left['timestamps_seconds'] != right['timestamps_seconds']:
        parser.error('Frame counts or exact timestamps do not match')
    if Fraction(left['stream']['avg_frame_rate']) != Fraction(right['stream']['avg_frame_rate']):
        parser.error('Frame rates do not match')
    if args.grouping == 'midpoint':
        if left['frames'] != 2 * args.source_frames:
            parser.error('Midpoint grouping requires exactly twice the source frame count')
        if Fraction(left['stream']['avg_frame_rate']) != 2 * args.source_fps:
            parser.error('Midpoint grouping requires exactly twice the source fps')
    report = {
        'scope': 'Decoded movie comparison including codec loss; not pre-encode inference parity.',
        'decode_format': 'rgb48le', 'range': 'full RGB; fixed limited-range Rec.709 YUV input',
        'metric_scale': 'Integer RGB components 0..65535; null PSNR means exact equality.',
        'grouping': args.grouping,
        'grouping_note': 'Midpoint groups describe expected timing positions: even indices are source-aligned, odd indices are midpoints, and the last two frames are tail. The original label does not prove that either application copies source pixels.',
        'expected_source_frames': args.source_frames if args.grouping == 'midpoint' else None,
        'expected_source_fps': str(args.source_fps) if args.grouping == 'midpoint' else None,
        'ffmpeg_version': subprocess.check_output(['ffmpeg', '-version'], text=True).splitlines()[0],
        'inputs': [left, right], **compare(left, right, args.grouping),
    }
    with args.output.open('x') as stream:
        json.dump(report, stream, indent=2, allow_nan=False)
        stream.write('\n')
    print(json.dumps({'report': str(args.output), 'all': report['all'], 'groups': report['groups']}, indent=2))


if __name__ == '__main__':
    main()
