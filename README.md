<p align="center">
  <img src="assets/icon.png" width="138" alt="any3d layered mesh icon">
</p>

<h1 align="center">any3d</h1>

<p align="center"><strong>Ask a 3MF for one setting. Keep two million triangles out of your prompt.</strong></p>
<p align="center">A local Rust CLI for inspecting 3MF and STL, packing properties and painting selected faces.</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#read-less">Read less</a> ·
  <a href="#repaint-a-model">Repaint</a> ·
  <a href="#measurements">Measurements</a> ·
  <a href="#compatibility">Compatibility</a>
</p>

![A blue wing turns slowly. A mask highlights selected triangles in mint, then reveals an orange flame pattern while the original stays visible.](assets/repaint.gif)

*Rendered from the input and output meshes. The mint overlay shows the selection. Across both wings, 120,176 faces changed color and zero vertices moved.*

## Why I built this

A print project can contain a few lines that answer your question, thousands of settings and millions of triangle records. I wanted to check layer height, wall count and infill without copying a complete project into an AI conversation.

On one five-plate project, three saved settings took **23 tokens**. A different question, “Which faces have paint?”, needed the face indices too. Storing consecutive faces with the same attributes as runs brought the complete property text down from **5,619,695 to 61,647 tokens**. Expanding those runs reproduced the original property view byte for byte.

That distinction drives every command. Start with the smallest answer. Keep the model on disk for the operations that need geometry.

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
