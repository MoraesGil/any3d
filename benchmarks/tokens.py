"""Measure actual UTF-8 payloads locally. Requires tiktoken and cached o200k_base."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

import tiktoken


def measure(source, binary):
    encoding = tiktoken.get_encoding("o200k_base")
    report = {"encoding": encoding.name, "tiktoken": tiktoken.__version__}

    def run(command, *args):
        subprocess.run([binary, command, *args], check=True, stdout=subprocess.DEVNULL)

    def count(path):
        # Read bytes first to preserve CRLF. Treat potential special tokens as text.
        return len(encoding.encode_ordinary(path.read_bytes().decode("utf-8")))

    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        for key, scope in [("properties", []), ("configs", ["--configs"]),
                           ("project", ["Metadata/project_settings.config"])]:
            raw, pack, decoded = [root / f"{key}.{s}" for s in ("txt", "props", "expanded")]
            run("raw", source, raw, *scope)
            run("pack", source, pack, *scope)
            run("verify", source, pack, *scope)
            run("expand", pack, decoded, *scope)
            if raw.read_bytes() != decoded.read_bytes():
                raise ValueError("Different expanded bytes")
            a, b = count(raw), count(pack)
            report[key] = dict(raw=a, packed=b, saved=a-b)
        selected = root / "query.json"
        run("get", source, selected, "layer_height", "wall_loops", "sparse_infill_density")
        report["three_settings_only"] = count(selected)
    return report


if __name__ == "__main__":
    os.umask(0o077)
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("source", type=Path)
    cli.add_argument("--binary", default="any3d")
    print(json.dumps(measure(**vars(cli.parse_args())), indent=2))
