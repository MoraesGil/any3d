<p align="center">
  <img src="assets/icon.png" width="138" alt="any3d layered mesh icon">
</p>

<h1 align="center">any3d</h1>

<p align="center"><strong>Count the triangles locally. Give your AI the numbers it needs.</strong></p>
<p align="center">A local Rust CLI for inspecting 3MF and STL, packing properties and painting selected faces.</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#read-less">Read less</a> ·
  <a href="#read-local-geometry">Geometry</a> ·
  <a href="#repaint-a-model">Repaint</a> ·
  <a href="#measurements">Measurements</a> ·
  <a href="#compatibility">Compatibility</a>
</p>

![A rotating triangle mesh illustrates two ways to count paint attributes. Raw triangle XML takes 50,009,531 tokens. A local catalog of 48 meshes takes 5,773.](assets/triangle-tokens.gif)

*The mesh is an illustration. The numbers come from a real 3MF. Both paths counted 420,396 triangles with a paint attribute. We measured the text locally with `o200k_base`.*

## Why I built this

Before changing a print's colors, I wanted to know how much of the model already had paint. The project stored 2,378,774 triangles. Asking an AI to read every triangle tag would put more than 50 million tokens of XML in its input.

`any3d meshes` reads the geometry locally and writes one summary per mesh. The complete JSON catalog took **5,773 tokens** on that project, **99.988% fewer** than the triangle tags. Both approaches answer the same counting question. The catalog omits the position of each painted face.

Need only the number? Use `jq` to total the counts before sharing anything.

```sh
any3d meshes project.3mf counts.json
jq '[.meshes[] | .triangles - .paint_color.inherit] | add // 0' counts.json
```

On this project the answer was `420396`. The number and its trailing newline took **3 tokens**. [See the benchmark and its limits](benchmarks/README.md#counting-triangles-with-paint).

## Install

Use a current stable Rust toolchain with Cargo on macOS or Linux. The install script builds the locked dependencies and installs the executable for your user.

```sh
git clone https://github.com/MoraesGil/any3d.git
cd any3d
./install.sh
export PATH="$HOME/.local/bin:$PATH"
any3d --version
```

The `export` line applies to the current shell. The scripts leave your shell configuration alone. Set `ANY3D_BIN_DIR` to use another directory. Use that same directory for updates and removal.

| Operation | Command from the checkout |
| --- | --- |
| Try a complete STL → 3MF → paint → verify example | `./examples/demo.sh` (requires `jq`) |
| Update | `git pull --ff-only` then `./install.sh` |
| Uninstall | `./uninstall.sh` |

The scripts check an ownership record before replacing or removing a binary. They refuse unmanaged files, modified binaries and symbolic links at the destination. Uninstall keeps your projects and source checkout.

## Read less

Choose **one** command for the question. Output paths must be new. Use a private directory on a filesystem that supports hard links.

```sh
# Three saved global values from an Orca or Bambu project
any3d get project.3mf settings.json layer_height wall_loops sparse_infill_density

# Mesh IDs, local bounds, face counts, paint counts and source CRCs
any3d meshes project.3mf meshes.json

# Names of the files inside the archive
any3d list project.3mf

# One member, all .config members, or the full property view
any3d pack project.3mf objects.props Metadata/model_settings.config
any3d pack project.3mf profiles.props --configs
any3d pack project.3mf all.props
```

`get` reads saved values from `Metadata/project_settings.config`. It also accepts a `.props` file containing that member. Check object overrides, inheritance and the slicer when you need an effective print setting. Local bounds precede assembly and build transforms.

### What survives a property round trip?

`pack` keeps the ordered text members, project settings, transforms, object references and extra vertex or triangle attributes. It tracks the indices of painted and unpainted faces. Repeated lines, repeated settings and mesh attribute runs share short encodings.

The property view omits ordinary vertex coordinates, triangle connectivity and PNG/JPEG images. Unrecognized mesh markup stays verbatim where possible. An unknown binary attachment can stop a full read. Use a member selector to read a supported part. **Keep the original 3MF.** A `.props` file cannot rebuild the printable package.

```sh
any3d verify project.3mf all.props
any3d raw project.3mf direct.txt
any3d expand all.props expanded.txt
cmp direct.txt expanded.txt
```

`verify` also checks member names, order and boundaries. Give it the same selector used for a partial pack.

## Read local geometry

Use `meshes` for counts and bounds. When planning a precise edit, request the coordinates and indices for the specific mesh you need. Keep this output on disk. A full geometry export can be much larger than a catalog.

```sh
any3d meshes project.3mf catalog.json

# Choose a mesh row from the catalog. This example uses the first one.
member=$(jq -r '.meshes[0].member' catalog.json)
object=$(jq -r '.meshes[0].object' catalog.json)
crc=$(jq -r '.meshes[0].expected_crc32' catalog.json)

any3d geometry project.3mf part.json --member "$member" --object "$object" --expected-crc32 "$crc"

# Resolve the first face to its three local positions.
jq '.meshes[0] | .vertices as $v | .triangles[0] | map($v[.])' part.json
```

The member path plus object ID identifies a stored mesh. Use `--member` alone for all meshes in one model file. Use `--object` alone only for an unambiguous ID. The optional decimal CRC32 checks the selected member against the catalog. A stale CRC, ambiguous ID or missing mesh fails without publishing a partial file.

To read **all** stored meshes explicitly, run `any3d geometry project.3mf all.json`. The top-level object contains `space: "local"` and a `meshes` array.

| Mesh field | Meaning |
| --- | --- |
| `member`, `object`, `expected_crc32`, `unit` | Original model path, object ID, member CRC and local unit |
| `vertices[i]` | Local numeric coordinates in X, Y, Z order |
| `triangles[i]` | Zero-based vertex indices in original v1, v2, v3 order |
| `vertex_attributes`, `triangle_attributes` | Sparse maps keyed by the original zero-based index. Extra attributes retain qualified names and XML-decoded values, including paint and support codes. |

The exporter preserves decimal digits. Use a decimal-aware JSON reader if your application requires that precision. It reads each stored mesh once. A component assembly or build instance can position the mesh elsewhere. Read the component hierarchy, build transforms and relevant overrides separately before computing world or plate coordinates.

### Check a paint edit

```sh
any3d verify-geometry original.3mf painted.3mf
```

The command compares local units, every coordinate and the ordered triangle indices for each mesh identity, even if the archive entries were reordered. Limit the comparison with `--member` and `--object` as above. It returns exit code 0 for a match and a nonzero code for differences or invalid inputs. It ignores paint, other metadata, component transforms and build placement. Check those separately.

**A property match alone cannot establish a geometry match.** In this test a vertex moved 2 mm inside the same bounding box. Both projects have four faces. The saved properties match and the local coordinates differ.

| Property check | Local geometry check |
| --- | --- |
| ![The two tetrahedra have identical properties](assets/geometry-before.png) | ![The vertex comparison detects a two millimeter shift](assets/geometry-after.png) |

## Create a 3MF from STL

```sh
any3d inspect examples/tetrahedron.stl mesh.json
any3d create examples/tetrahedron.stl shape.3mf
any3d meshes shape.3mf catalog.json
```

`inspect` reports ASCII or binary encoding, bounds, triangle counts, degeneracies and edge checks. `create` imports one STL unit as one millimeter. It writes a core 3MF mesh with indexed vertices and a build item. STL names, facet normals, color attributes and slicer profiles are omitted.

Creation requires closed, consistently oriented edges, no degenerate triangles and positive total signed volume. These checks cannot rule out all self-intersections or certify printability.

## Repaint a model

A brush selects whole triangles by their centroid in a local `xy`, `xz` or `yz` projection. It only edits faces matching the requested source paint. Start with the catalog generated above.

```sh
jq '[.meshes[0] | {member, object, expected_crc32,
  axes: "xz", from: "inherit", to: "4",
  polygons: [[[2,-1],[4,-1],[4,1],[2,1]]]}]' catalog.json > mask.json

any3d paint shape.3mf mask.json painted.3mf
any3d meshes painted.3mf result.json
```

This example changes one of four triangle attributes. The visible color depends on the project's filament mapping. The [runnable example](examples/demo.sh) checks the counts and the property round trip.

- Copy the member, object ID and CRC32 from the current catalog. Refresh the mask when the member changes. The CRC is a stale-edit check.
- Supply one brush per selected model member. Polygons form a union. A projection can reach both sides of a surface and all instances of that mesh.
- Use `inherit` for an absent paint attribute or a literal whole-face code from `4`, `8`, `0C` and `1C`. Complex split-face encodings remain untouched.
- Use an unsigned, unsliced project with standard `3D/*.model` paths, unprefixed mesh tags and self-closing vertex and triangle records. Paint edits follow the common double-quoted `paint_color` syntax.
- Write to a new file. Reopen it, inspect both sides and slice again. Embedded thumbnails can still show the old paint.

## Measurements

### Keeping the individual face attributes

When you need to locate painted faces, use `pack` to keep their indices and attributes. This is a separate task from counting them.

One local project contained 48 meshes, 2,378,774 triangles and 432,754 faces with extra attributes. Each row compares **the same property scope** using `o200k_base`.

| Text supplied to a model | Direct | Packed | Tokens saved |
| --- | ---: | ---: | ---: |
| Global project settings | 13,508 | 8,412 | 5,096 |
| Six configuration files | 46,398 | 23,926 | 22,472 |
| Complete property view | 5,619,695 | 61,647 | **5,558,048 (98.90%)** |

The three-setting query returned **23 tokens** for a smaller scope. Local extraction uses **zero model calls**. These counts cover the text payload only. Different tokenizers, files and settings yield different counts.

### Same mask, same output

| Timed operation | Median of five runs |
| --- | ---: |
| Direct Python XML and ZIP edit | 5.759 s |
| `any3d paint` in release mode | **0.940 s** |

Applying the prepared mask took **83.68% less time** on this machine. Every run produced the same 58 uncompressed members in the same order. Drawing the mask, choosing colors, rendering and slicing were outside the timer. [See the measurements and run the benchmarks](benchmarks/README.md).

## Compatibility

| Tested with | Observed result |
| --- | --- |
| OrcaSlicer 2.5.2 | Verified 9 text members in a native export. Reopened a generated 3MF and retained 6 painted cube faces on re-export. |
| Bambu Studio 02.09.02.62 | Verified 10 text members in a native export. Re-exported the generated tetrahedron and cube with 1 and 6 marked faces respectively. |
| Snapmaker Orca 2.4.3 | Sliced all five plates of the repainted project via the native CLI. |
| STL | Read ASCII and binary fixtures, checked topology and created core 3MF files. |

The Bambu CLI also exited with code 139 when reopening its own exported cube project, both unchanged and repainted. The successful Bambu paint checks used core 3MF inputs. A preserved paint attribute alone cannot establish a visible filament color. Slicer checks do not certify printer settings or physical output.

## Privacy and limits

The executable works locally without an account, model, network connection or slicer installation. Building may download Rust dependencies. Project settings and member names can contain private information. Review outputs before sharing them.

Use trusted inputs and isolate unfamiliar files. The reader limits ZIP file size to 512 MiB, directory reads to 8 MiB and entries to 16,384. Selected data and output have additional limits. These limits are separate from peak memory use. Outputs use owner-only permissions on Unix. See [how to run checks and report problems](CONTRIBUTING.md).

---

If this saved you a trip through a large XML file, [follow me on LinkedIn](https://www.linkedin.com/in/moraesgil/) for more experiments in 3D printing and local automation.
