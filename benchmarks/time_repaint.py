"""Time two implementations of the same XZ mask. Use a trusted local project."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time
from zipfile import ZipFile


def manifest(path):
    with ZipFile(path) as archive:
        return [(item.filename, hashlib.sha256(archive.read(item)).digest())
                for item in archive.infolist()]


def compare(source, mask, binary):
    reference = Path(__file__).with_name("reference.py")
    commands = {"reference": [sys.executable, "-I", str(reference)],
                "any3d": [binary, "paint"]}
    times = {name: [] for name in commands}
    expected = None
    with tempfile.TemporaryDirectory() as directory:
        for pair in range(6):
            for name in (reversed(commands) if pair % 2 else commands):
                out = Path(directory) / f"{name}.3mf"
                args = commands[name] + [source, mask, out]
                start = time.perf_counter_ns()
                run = subprocess.run(args, check=True, capture_output=True)
                elapsed = (time.perf_counter_ns() - start) / 1e9
                count = int(run.stdout.split()[0])
                result = (count, manifest(out))
                if expected is None:
                    expected = result
                if result != expected or count <= 0:
                    raise ValueError("Different edits or ZIP member contents")
                out.unlink()
                if pair:
                    times[name].append(elapsed)
    medians = {k: statistics.median(v) for k, v in times.items()}
    ratio = medians["reference"] / medians["any3d"]
    return dict(triangles=expected[0], members=len(expected[1]), seconds=times,
                median=medians, speedup=ratio, percent_less_time=100 * (1 - 1 / ratio))


if __name__ == "__main__":
    os.umask(0o077)
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("source", type=Path)
    cli.add_argument("mask", type=Path)
    cli.add_argument("--binary", default="any3d")
    print(json.dumps(compare(**vars(cli.parse_args())), indent=2))
