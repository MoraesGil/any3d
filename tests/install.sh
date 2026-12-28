#!/bin/sh
set -eu
umask 077
unset CDPATH

repo=$(cd -P "$(dirname "$0")/.." && pwd)
scratch=$(mktemp -d "${ANY3D_TEST_TMPDIR:-${TMPDIR:-/tmp}}/any3d-install.XXXXXXXX")
trap 'rm -rf "$scratch"' 0
trap 'exit 1' HUP INT TERM

# Retain the toolchain and dependency cache when testing with a temporary home.
export CARGO_HOME=${CARGO_HOME:-"$HOME/.cargo"}
export RUSTUP_HOME=${RUSTUP_HOME:-"$HOME/.rustup"}
export CARGO_TARGET_DIR="$scratch/cargo-target"
export HOME="$scratch/home"
unset ANY3D_BIN_DIR
mkdir "$HOME"
printf 'profile sentinel\n' > "$HOME/.profile"
cp "$HOME/.profile" "$scratch/profile.before"

install_any3d() { "$repo/install.sh"; }
uninstall_any3d() { "$repo/uninstall.sh"; }
deny() {
    if "$@" > "$scratch/refusal" 2>&1; then
        printf 'Expected refusal from %s\n' "$*" >&2
        exit 1
    fi
    grep -q 'any3d .*:' "$scratch/refusal"
}

# Simulate a remount without changing the binary or its other v1 fields.
change_device() {
    awk -F : 'BEGIN { OFS = FS } NR > 1 { $1 = ($1 == 1 ? 2 : 1) } { print }' \
        "$record" > "$scratch/remounted"
    mv "$scratch/remounted" "$record"
}

cd "$scratch"
binary="$HOME/.local/bin/any3d"
record="$HOME/.local/bin/.any3d-install"
install_any3d
[ -x "$binary" ]
[ ! -L "$binary" ]
"$binary" --help > "$scratch/help"
grep -q '^any3d ' "$scratch/help"
cp "$binary" "$scratch/binary.before"
change_device
install_any3d
cmp "$scratch/binary.before" "$binary"
cmp "$scratch/profile.before" "$HOME/.profile"
change_device
uninstall_any3d
[ ! -e "$binary" ]
[ ! -e "$record" ]
uninstall_any3d

export ANY3D_BIN_DIR='alternate bin'
mkdir "$ANY3D_BIN_DIR"
binary=$ANY3D_BIN_DIR/any3d
record=$ANY3D_BIN_DIR/.any3d-install
sentinel=$scratch/sentinel
printf 'protect existing files\n' > "$sentinel"

cp "$sentinel" "$binary"
deny install_any3d
deny uninstall_any3d
cmp "$sentinel" "$binary"
rm "$binary"
ln -s "$sentinel" "$binary"
deny install_any3d
deny uninstall_any3d
[ -L "$binary" ]
cmp "$sentinel" "$binary"
rm "$binary"
ln -s "$scratch/missing" "$binary"
deny install_any3d
deny uninstall_any3d
[ -L "$binary" ]
[ ! -e "$scratch/missing" ]
rm "$binary"
mkdir "$binary"
deny install_any3d
deny uninstall_any3d
rmdir "$binary"

cp "$sentinel" "$record"
deny install_any3d
deny uninstall_any3d
cmp "$sentinel" "$record"
rm "$record"
ln -s "$sentinel" "$record"
deny install_any3d
deny uninstall_any3d
[ -L "$record" ]
cmp "$sentinel" "$record"
rm "$record"
ln -s "$ANY3D_BIN_DIR" link
deny env ANY3D_BIN_DIR=link/ "$repo/install.sh"
deny env ANY3D_BIN_DIR=link/ "$repo/uninstall.sh"
[ -L link ]
ln -s "$sentinel" "$ANY3D_BIN_DIR/.any3d-install.lock"
deny install_any3d
deny uninstall_any3d
[ -L "$ANY3D_BIN_DIR/.any3d-install.lock" ]
rm "$ANY3D_BIN_DIR/.any3d-install.lock"

install_any3d
change_device
cp "$record" "$scratch/valid"
# Reject a malformed device, a different owner, or a different group.
for field in 1 4 5; do
    awk -F : -v field="$field" 'BEGIN { OFS = FS }
        NR > 1 { $field = (field == 1 ? "bad" : $field + 1) } { print }
    ' "$scratch/valid" > "$record"
    deny install_any3d
    deny uninstall_any3d
done
cp "$scratch/valid" "$record"
chmod 644 "$binary"
deny install_any3d
deny uninstall_any3d
chmod 755 "$binary"
printf 'modified\n' >> "$binary"
cp "$binary" "$scratch/modified"
deny install_any3d
deny uninstall_any3d
cmp "$scratch/modified" "$binary"

# Preserve ownership metadata while replacing the binary with a byte-identical copy.
rm "$binary"
install_any3d
mv "$binary" "$scratch/original"
cp -p "$scratch/original" "$binary"
deny install_any3d
deny uninstall_any3d
cmp "$scratch/original" "$binary"
mv -f "$scratch/original" "$binary"
uninstall_any3d
[ ! -e "$binary" ]
[ ! -e "$record" ]
[ -d "$ANY3D_BIN_DIR" ]
[ ! -e "$ANY3D_BIN_DIR/.any3d-install.lock" ]
printf 'Installer tests passed.\n'
