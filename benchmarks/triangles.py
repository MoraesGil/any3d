"""Count paint attributes and measure two input representations of the same meshes.

Use trusted projects with simple, self-closing <triangle .../> tags only.
The XML payload includes each such tag in archive order, separated by LF.
No model is contacted. Cache the tokenizer before running offline.
"""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from xml.parsers import expat
from zipfile import ZipFile

import tiktoken


TAG = re.compile(rb"""<triangle(?=[\s/])(?:[^>"']|"[^"]*"|'[^']*')*/>""")
LIMIT = 512 * 1024 * 1024


def direct_view(source):
    data = bytearray()
    total = marked = 0

    def start(name, attrs):
        nonlocal total, marked
        if name != "triangle":
            return
        tag = TAG.match(xml, parser.CurrentByteIndex)
        if not tag:
            raise ValueError("Expected self-closing triangle tags")
        if total:
            data.append(10)
        data.extend(tag.group())
        total += 1
        marked += "paint_color" in attrs

    def reject_dtd(*args):
        raise ValueError("Unsupported DTD")

    remaining = LIMIT
    with ZipFile(source) as archive:
        for entry in archive.infolist():
            if not entry.filename.lower().endswith(".model"):
                continue
            remaining -= entry.file_size
            if remaining < 0:
                raise ValueError("Model XML exceeds benchmark limit")
            xml = archive.read(entry)
            parser = expat.ParserCreate()
            parser.StartElementHandler = start
            parser.StartDoctypeDeclHandler = reject_dtd
            parser.Parse(xml, True)
    return (total, marked), data.decode("utf-8")


def measure(source, binary):
    with tempfile.TemporaryDirectory() as directory:
        output = Path(directory) / "meshes.json"
        subprocess.run([binary, "meshes", source, output], check=True)
        catalog = output.read_bytes().decode("utf-8")
    meshes = json.loads(catalog)["meshes"]
    total = sum(row["triangles"] for row in meshes)
    marked = total - sum(row["paint_color"]["inherit"] for row in meshes)
    observed, tags = direct_view(source)
    if not total or observed != (total, marked):
        raise ValueError("Empty input or inconsistent triangle counts")
    encoding = tiktoken.get_encoding("o200k_base")
    raw = len(encoding.encode_ordinary(tags))
    packed = len(encoding.encode_ordinary(catalog))
    return dict(encoding=encoding.name, tiktoken=tiktoken.__version__,
                meshes=len(meshes), triangles=total, with_paint_color=marked,
                triangle_xml_tokens=raw, meshes_json_tokens=packed,
                number_with_lf_tokens=len(encoding.encode_ordinary(f"{marked}\n")),
                saved=raw - packed, percent_saved=100 * (raw - packed) / raw)


if __name__ == "__main__":
    os.umask(0o077)
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("source", type=Path)
    cli.add_argument("--binary", default="any3d")
    print(json.dumps(measure(**vars(cli.parse_args())), indent=2))
