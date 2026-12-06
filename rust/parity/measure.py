#!/usr/bin/env python3
"""Run a benchmark command several times; report median kernel ms, wall ms and peak RSS.

    measure.py <runs> -- <command...>

The command prints one JSON line with "kernel_ms" (the timed loop, excluding
process start-up) and "checksum"; wall time and peak RSS come from os.wait4.
Prints one JSON object with the medians and the (identical) checksum.
"""
import json
import os
import statistics
import subprocess
import sys
import time


def run_once(cmd):
    start = time.perf_counter()
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    out = proc.stdout.read()
    _, status, usage = os.wait4(proc.pid, 0)
    wall_ms = (time.perf_counter() - start) * 1000
    if status != 0:
        sys.exit("benchmark failed: %r" % cmd)
    result = json.loads(out.decode().strip().splitlines()[-1])
    return result, wall_ms, usage.ru_maxrss / 1024.0


def main():
    runs = int(sys.argv[1])
    cmd = sys.argv[sys.argv.index("--") + 1:]
    results = [run_once(cmd) for _ in range(runs)]
    checksums = {r[0]["checksum"] for r in results}
    print(json.dumps({
        "impl": results[0][0].get("impl"),
        "checksum": checksums.pop() if len(checksums) == 1 else sorted(checksums),
        "kernel_ms": round(statistics.median(r[0]["kernel_ms"] for r in results), 3),
        "wall_ms": round(statistics.median(r[1] for r in results), 3),
        "peak_rss_mb": round(max(r[2] for r in results), 2),
        "runs": runs,
    }))


if __name__ == "__main__":
    main()
