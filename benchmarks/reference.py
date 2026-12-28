"""Reference benchmark for removing whole-triangle paint using XZ polygons.

Inputs are trusted, unsigned, unsliced UTF-8 projects with ordinary mesh XML.
zipfile recompresses unchanged entries. Timings include that cost and CRC checks.
"""

import argparse
import json
import os
import re
import tempfile
from pathlib import Path
from xml.parsers import expat
from zipfile import ZipFile

# Consume each complete attribute, including quotes and any embedded '>'.
TAG = re.compile(rb"""<triangle(?:[^>"']|"[^"]*"|'[^']*')*/>""")
ATTR = re.compile(rb"""\s+([^\s=]+)\s*=\s*("[^"]*"|'[^']*')""")


def prepare_polygon(points):
    xs, zs = zip(*points)
    return (min(xs), max(xs), min(zs), max(zs)), points


def contains(polygon, x, z):
    (left, right, bottom, top), points = polygon
    if x < left or x > right or z < bottom or z > top:
        return False
    inside = False
    px, pz = points[-1]
    for qx, qz in points:
        if (qz > z) != (pz > z) and x < (px - qx) * (z - qz) / (pz - qz) + qx:
            inside = not inside
        px, pz = qx, qz
    return inside


def patch(data, brush):
    if (brush["axes"], brush["from"], brush["to"]) != ("xz", "1C", "inherit"):
        raise ValueError("expected an XZ brush from 1C to inherit")
    polygons = [prepare_polygon(p) for p in brush["polygons"]]
    target = str(brush["object"])
    vertices = []
    stack = []
    edits = []
    active = False
    parser = expat.ParserCreate()

    def start(name, attrs):
        nonlocal active
        parent = stack[-1] if stack else None
        stack.append(name)
        if name == "object":
            active = attrs.get("id") == target
        elif active and name == "vertex" and parent == "vertices":
            vertices.append((float(attrs["x"]), float(attrs["z"])))
        elif active and name == "triangle" and parent == "triangles":
            if attrs.get("paint_color") != "1C":
                return
            a, b, c = (vertices[int(attrs[key])] for key in ("v1", "v2", "v3"))
            x = (a[0] + b[0] + c[0]) / 3
            z = (a[1] + b[1] + c[1]) / 3
            if any(contains(p, x, z) for p in polygons):
                tag = TAG.match(data, parser.CurrentByteIndex)
                if not tag:
                    raise ValueError("expected self-closing triangle")
                for attr in ATTR.finditer(data, tag.start() + len(b"<triangle"), tag.end()):
                    if attr[1] == b"paint_color" and attr[0].endswith(b' paint_color="1C"'):
                        edits.append((attr.end() - len(b' paint_color="1C"'), attr.end()))
                        break
                else:
                    raise ValueError("unsupported paint attribute syntax")

    def end(name):
        nonlocal active
        stack.pop()
        if name == "object":
            active = False

    parser.StartElementHandler = start
    parser.EndElementHandler = end
    parser.Parse(data, True)
    if not edits:
        raise ValueError("empty selection")
    result = bytearray()
    previous = 0
    for begin, finish in edits:
        result.extend(memoryview(data)[previous:begin])
        previous = finish
    result.extend(memoryview(data)[previous:])
    return result, len(edits)


def run(source, mask, output):
    if source.resolve() == output.resolve() or mask.resolve() == output.resolve():
        raise ValueError("output must differ from inputs")
    brushes = json.loads(mask.read_bytes())
    pending = {b["member"]: b for b in brushes}
    if not brushes or len(pending) != len(brushes):
        raise ValueError("expected one brush per selected member")
    count = 0
    with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as temp:
        temporary = Path(temp.name)
    try:
        with ZipFile(source) as original, ZipFile(temporary, "w") as result:
            result.comment = original.comment
            for entry in original.infolist():
                data = original.read(entry)
                brush = pending.pop(entry.filename, None)
                if brush:
                    if entry.CRC != brush["expected_crc32"]:
                        raise ValueError("stale mask CRC")
                    data, changes = patch(data, brush)
                    count += changes
                result.writestr(entry, data)
        if pending:
            raise ValueError("missing mask member")
        with temporary.open("rb+") as saved, ZipFile(saved) as check:
            os.fsync(saved.fileno())
            if check.testzip() is not None:
                raise ValueError("output CRC mismatch")
        os.link(temporary, output)
    finally:
        temporary.unlink(missing_ok=True)
    return count


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for arg in ("source", "mask", "output"):
        cli.add_argument(arg, type=Path)
    print(f"{run(**vars(cli.parse_args()))} triangles repainted")
