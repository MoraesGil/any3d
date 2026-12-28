#!/bin/sh
set -eu
umask 077
unset CDPATH

here=$(cd -P "$(dirname "$0")" && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/any3d-demo.XXXXXXXX")
trap 'rm -rf "$work"' 0
trap 'exit 1' HUP INT TERM
cd "$work"

any3d inspect "$here/tetrahedron.stl" mesh.json
jq -e '.triangles == 4 and .open_edges == 0' mesh.json >/dev/null
any3d create "$here/tetrahedron.stl" tetra.3mf
any3d meshes tetra.3mf catalog.json
jq '[.meshes[0] | {member, object, expected_crc32,
  axes: "xz", from: "inherit", to: "4",
  polygons: [[[2,-1],[4,-1],[4,1],[2,1]]]}]' catalog.json >mask.json
any3d paint tetra.3mf mask.json painted.3mf
any3d meshes painted.3mf after.json
jq -e '.meshes[0] | .paint_color["4"] == 1 and .paint_color.inherit == 3' after.json >/dev/null
any3d geometry painted.3mf local.json --member 3D/3dmodel.model --object 1
jq -e '.meshes[0] | (.vertices | length) == 4 and (.triangles | length) == 4 and
  ([.triangle_attributes[].paint_color] == ["4"])' local.json >/dev/null
any3d verify-geometry tetra.3mf painted.3mf
any3d pack painted.3mf painted.props
any3d verify painted.3mf painted.props
any3d raw painted.3mf direct.txt
any3d expand painted.props expanded.txt
cmp direct.txt expanded.txt
printf '%s\n' 'Verified one edited face, unchanged geometry, and identical property text after expansion.'
