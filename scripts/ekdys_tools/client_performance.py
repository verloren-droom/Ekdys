"""Local macOS presentation measurements, separate from business latency gates."""
import json
import math
import os
from pathlib import Path
import platform
import select
import statistics
import subprocess
import time

from .processes import run_process_group


def distribution(values):
    ordered = sorted(values)
    if not ordered:
        raise RuntimeError('No timing samples collected')
    return {'count': len(ordered), 'min': ordered[0],
            'median': statistics.median(ordered),
            'p95': ordered[math.ceil(len(ordered) * .95) - 1],
            'p99': ordered[math.ceil(len(ordered) * .99) - 1], 'max': ordered[-1]}


def measure(bundle, evidence):
    started = time.time_ns()
    launches = []
    workload = None
    for index in range(5):
        command = [str(bundle / 'Contents/MacOS/Ekdys')]
        if index < 4:
            command.append('--startup-only')
        log = evidence / f'performance-{started}-{index}.log'
        launch_start = time.monotonic()

        def capture(child):
            ready_ms = None
            result = None
            pending = b''
            total = 0
            deadline = launch_start + 90
            with log.open('wb') as output:
                while True:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        raise TimeoutError('GUI performance run exceeded 90 seconds')
                    available, _, _ = select.select([child.stdout], [], [], min(remaining, 1))
                    if not available:
                        continue
                    data = os.read(child.stdout.fileno(), 65536)
                    if not data:
                        break
                    total += len(data)
                    if total > 4 * 1024**2:
                        raise RuntimeError('GUI measurement output exceeded 4 MiB')
                    output.write(data)
                    pending += data
                    while b'\n' in pending:
                        line, pending = pending.split(b'\n', 1)
                        if line == b'EKDYS_PERF_READY':
                            if ready_ms is not None:
                                raise RuntimeError('Duplicate first-frame marker')
                            ready_ms = (time.monotonic() - launch_start) * 1000
                        if line.startswith(b'EKDYS_PERF_RESULT '):
                            if result is not None:
                                raise RuntimeError('Duplicate performance result')
                            result = json.loads(line.split(b' ', 1)[1])
                child.wait(timeout=max(0.001, deadline - time.monotonic()))
            if pending or ready_ms is None:
                raise RuntimeError('Missing or truncated GUI measurement')
            return ready_ms, result

        (ready_ms, result), code, outlived = run_process_group(command, capture,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0)
        launches.append({'command': command, 'start_to_first_raster_marker_ms': ready_ms,
                         'exit_code': code, 'descendants_outlived_owner': outlived, 'log': log.name})
        (evidence / f'performance-launches-{started}.json').write_text(json.dumps(launches, indent=2) + '\n')
        if code or outlived or (index == 4 and (result is None or not result.get('passed'))):
            raise RuntimeError(f'GUI performance workload failed; see {log}')
        if result is not None:
            workload = result
    if not workload or not workload['frames']:
        raise RuntimeError('No native frame timings collected')
    raw = evidence / f'performance-raw-{started}.json'
    raw.write_text(json.dumps(workload, indent=2) + '\n')
    frame_budget_us = 1_000_000 / 60
    refresh = workload['refresh_rate_hz']
    if not isinstance(refresh, (int, float)) or not math.isfinite(refresh) or not 1 <= refresh <= 1000:
        raise RuntimeError('Invalid display refresh rate')
    display_budget_us = 1_000_000 / refresh
    phases = {}
    for phase in workload['phases']:
        frames = [frame for frame in workload['frames']
                  if phase['start_us'] <= frame['build_start_us'] <= phase['end_us']]
        if not frames:
            phases[phase['name']] = {'frames': 0}
            continue
        phases[phase['name']] = {'frames': len(frames),
            'build_ms': distribution([frame['build_us'] / 1000 for frame in frames]),
            'raster_ms': distribution([frame['raster_us'] / 1000 for frame in frames]),
            'total_ms': distribution([frame['total_us'] / 1000 for frame in frames]),
            'build_or_raster_over_60hz_budget': sum(
                max(frame['build_us'], frame['raster_us']) > frame_budget_us for frame in frames),
            'build_or_raster_over_display_budget': sum(
                max(frame['build_us'], frame['raster_us']) > display_budget_us for frame in frames)}
    report = {'platform': platform.platform(), 'architecture': platform.machine(),
        'scope': 'macOS local Release presentation; synthetic stress uses shared widgets',
        'startup_samples': launches,
        'startup_ms': distribution([launch['start_to_first_raster_marker_ms'] for launch in launches]),
        'input_to_frame_submit_ms': distribution([item['input_to_frame_submit_us'] / 1000 for item in workload['inputs']]),
        'all_frames_total_ms': distribution([frame['total_us'] / 1000 for frame in workload['frames']]),
        'slowest_frames': sorted(workload['frames'], key=lambda frame: frame['total_us'], reverse=True)[:10],
        'phases': phases, 'memory': workload['memory'], 'raw': raw.name,
        'display_refresh_hz': workload['refresh_rate_hz'], 'reference_frame_budget_ms': frame_budget_us / 1000,
        'display_frame_budget_ms': display_budget_us / 1000,
        'synthetic_rows': workload['synthetic_rows'], 'row_build_calls': workload['row_build_calls'],
        'shortcut_models': workload['shortcut_models'],
        'limitations': ['Five process launches do not establish cold-cache or tail startup qualification',
            'No warmup, initial sample exclusion or slow-sample filtering',
            'Input timing ends at framework frame submission, not physical display presentation',
            'FrameTiming build/raster CPU intervals do not measure OS input or physical touch latency',
            'Synthetic large lists do not establish plugin runtime or real business-data performance',
            'No mobile, low-end, GPU memory, sustained soak or non-GUI performance qualification']}
    path = evidence / f'performance-summary-{started}.json'
    path.write_text(json.dumps(report, indent=2) + '\n')
    (evidence / 'performance-latest.json').write_text(json.dumps({'summary': path.name, 'raw': raw.name}, indent=2) + '\n')
    print(json.dumps({'report': str(path), 'startup_ms': report['startup_ms'],
        'input_to_frame_submit_ms': report['input_to_frame_submit_ms'], 'phases': phases, 'memory': report['memory']}, ensure_ascii=False), flush=True)
