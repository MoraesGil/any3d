# Measuring the cost of a 3MF question

The CLI never calls an AI model. Token counts describe the UTF-8 text one could send to a model. Prompt framing, chat history, responses, caching and billing are outside this measurement.

## Token counts

Use an Orca-style project that has `Metadata/project_settings.config` with the three keys in the example. Install `tiktoken==0.14.0` in a separate Python environment. Cache `o200k_base` before going offline. Run from the checkout with the release binary on `PATH`.

```sh
python3 -m venv .temp/metrics
.temp/metrics/bin/python -m pip install tiktoken==0.14.0
.temp/metrics/bin/python -c 'import tiktoken; tiktoken.get_encoding("o200k_base")'
.temp/metrics/bin/python benchmarks/tokens.py project.3mf
```

The [counter](tokens.py) runs `raw`, `pack`, `verify` and `expand` for each scope. It checks byte equality, preserves line endings and uses `encode_ordinary` on the complete text. A final `get` measures three keys separately.

Our five-plate input had 30 text members and 28 excluded images. Its meshes contained 1,189,497 vertices, 2,378,774 triangles and 432,754 annotated faces.

| Measured text | Direct | Markdown¹ | any3d | Difference vs direct |
| --- | ---: | ---: | ---: | ---: |
| Project settings | 13,508 | 13,516 | 8,412 | 5,096 |
| All six `.config` files | 46,398 | 46,459 | 23,926 | 22,472 |
| All properties | 5,619,695 | 5,620,222 | 61,647 | 5,558,048 |

¹ Separate local run with Microsoft MarkItDown 0.1.10. We exposed the package as ZIP and raised the limits to 64 MiB per member and 224 MiB total. This column measures the corresponding Markdown representation. The counter in this directory only compares the two any3d views.

The three-key answer was 23 tokens. The raw text including geometry was 84,302,870 tokens. Neither is a like-for-like baseline for the property pack. Packing is reversible within the property view. Raw mesh coordinates and triangle vertex indices remain in the source model.

## Applying a 2D mask

The [timer](time_repaint.py) alternates two implementations, with one warm-up and five measured processes per implementation. It times process startup, input reading, selection, editing, ZIP writing and built-in verification. After each run it compares face counts, member order, member names and SHA-256 digests of every uncompressed member outside the timer.

The [independent Python reference](reference.py) uses Expat and `zipfile`. It recompresses every member. Rust copies the compressed data of untouched members. The comparison includes this difference in work. Both paths use the same precomputed XZ polygons, source CRCs and `1C` → `inherit` change. Neither path times designing the artwork, running a complete creative workflow, opening a slicer or printing.

| End-to-end edit in seconds | 1 | 2 | 3 | 4 | 5 | Median |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Python 3.13.12 | 5.827757 | 5.758764 | 5.758573 | 5.774530 | 5.755702 | 5.758764 |
| any3d 0.1.0 | 0.982708 | 0.934973 | 0.928463 | 0.940871 | 0.940012 | 0.940012 |

On an Apple M2 Ultra running macOS 26.6.2, the ratio of medians was **6.13×**. The target project and brush stay private. The original and edited projects differ in two mesh members. Both implementations produced matching results across all 58 members. The first wing changed 61,426 faces and the second changed 58,750.

| Original mesh colors | Edited mesh colors |
| --- | --- |
| ![Two blue and orange wings](../assets/before.png) | ![Orange flames along both wings](../assets/after.png) |

### Try the method on a synthetic fixture

This quick check needs `jq` and Python 3.9+. Use a fresh directory for each run. The tiny tetrahedron exercises the comparison and has a different runtime profile from the five-plate model.

```sh
repo="$PWD"
work=$(mktemp -d)
cd "$work"
any3d create "$repo/examples/tetrahedron.stl" tetra.3mf
any3d meshes tetra.3mf before.json
jq '[.meshes[0] | {member, object, expected_crc32,
  axes: "xz", from: "inherit", to: "1C",
  polygons: [[[2,-1],[4,-1],[4,1],[2,1]]]}]' before.json > blue.json
any3d paint tetra.3mf blue.json blue.3mf
any3d meshes blue.3mf current.json
jq --slurpfile c current.json '.[0] |=
  (.expected_crc32=$c[0].meshes[0].expected_crc32 |
   .from="1C" | .to="inherit")' blue.json > restore.json
python3 "$repo/benchmarks/time_repaint.py" blue.3mf restore.json
cd "$repo"
```

Use the Python reference only with trusted, unsigned, unsliced fixtures. It handles the specific paint syntax used in this comparison. For your own runs, keep private paths and model data out of public issue reports.
