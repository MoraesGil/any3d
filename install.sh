#!/bin/sh
set -eu
umask 077
unset CDPATH
export LC_ALL=C

fail() {
    printf 'any3d install: %s\n' "$*" >&2
    exit 1
}

exists() {
    [ -e "$1" ] || [ -L "$1" ]
}

fingerprint() {
    case $platform in
        Darwin)
            metadata=$(stat -f '%d:%i:%p:%u:%g' "$1") || return 1
            checksum=$(shasum -a 256 < "$1") || return 1
            ;;
        Linux)
            metadata=$(stat -c '%d:%i:%f:%u:%g' "$1") || return 1
            checksum=$(sha256sum < "$1") || return 1
            ;;
    esac
    printf '%s:%s\n' "$metadata" "${checksum%% *}"
}

[ "$#" -eq 0 ] || fail 'Usage: install.sh'
platform=$(uname -s)
case $platform in
    Darwin|Linux) ;;
    *) fail "Unsupported platform: $platform" ;;
esac

repo=$(cd -P "$(dirname "$0")" && pwd) || fail 'Cannot locate the checkout.'
target_dir=${CARGO_TARGET_DIR:-"$repo/target"}
bin_dir=${ANY3D_BIN_DIR:-"${HOME:?Set HOME or ANY3D_BIN_DIR}/.local/bin"}
case $target_dir in /*) ;; *) target_dir=$PWD/$target_dir ;; esac
case $bin_dir in /*) ;; *) bin_dir=$PWD/$bin_dir ;; esac
while [ "$bin_dir" != / ] && [ "${bin_dir%/}" != "$bin_dir" ]; do
    bin_dir=${bin_dir%/}
done
[ ! -L "$bin_dir" ] || fail "Destination directory is a symbolic link: $bin_dir"
mkdir -p "$bin_dir" || fail "Cannot create destination directory: $bin_dir"
cd -P "$bin_dir" || fail "Cannot enter destination directory: $bin_dir"

binary=./any3d
record=./.any3d-install
lock=./.any3d-install.lock
mkdir "$lock" || fail "Cannot acquire install lock: $PWD/$lock"
trap 'rm -f "$lock/binary" "$lock/record"; rmdir "$lock"' 0
trap 'exit 1' HUP INT TERM

read_record() {
    [ -f "$record" ] && [ ! -L "$record" ] &&
        awk -F : '
            NR == 1 { if ($0 != "any3d-install-v1") exit 1; next }
            $0 !~ /^[0-9]+:[0-9]+:[0-9a-f]+:[0-9]+:[0-9]+:[0-9a-f]+$/ || length($6) != 64 { exit 1 }
            END { if (NR < 2 || NR > 3) exit 1 }
        ' "$record"
}

managed_binary() {
    [ -f "$binary" ] && [ ! -L "$binary" ] || return 1
    current=$(fingerprint "$binary") || return 1
    # A remount can change the v1 device number. Match all other fields.
    grep -Eq "^[0-9]+:${current#*:}$" "$record"
}

current=
if exists "$record"; then
    read_record || fail "Unexpected installation record: $PWD/$record"
    if exists "$binary"; then
        managed_binary || fail "Refusing to replace a modified or unmanaged file: $PWD/$binary"
    fi
elif exists "$binary"; then
    fail "Refusing to replace an existing file: $PWD/$binary"
fi

command -v cargo >/dev/null 2>&1 || fail 'Cargo is required.'
host=$(
    cd "$repo"
    "${RUSTC:-rustc}" -vV | awk '$1 == "host:" { print $2 }'
)
[ -n "$host" ] || fail 'Cannot determine the native Rust target.'
(
    cd "$repo"
    cargo build --release --locked --bin any3d --target "$host" --target-dir "$target_dir"
) || fail 'Cargo build failed.'

install -m 755 "$target_dir/$host/release/any3d" "$lock/binary" ||
    fail 'Cannot stage the compiled binary.'
next=$(fingerprint "$lock/binary") || fail 'Cannot verify the staged binary.'

# Keep the old and staged fingerprints so an interrupted update can be retried.
if [ -n "$current" ]; then
    previous=$current
    managed_binary && [ "$current" = "$previous" ] ||
        fail "The installed file changed during the build: $PWD/$binary"
else
    ! exists "$binary" || fail "A file appeared during the build: $PWD/$binary"
fi
printf 'any3d-install-v1\n%s\n' "$next" > "$lock/record"
if [ -n "$current" ]; then
    printf '%s\n' "$current" >> "$lock/record"
fi
mv -f "$lock/record" "$record" || fail 'Cannot publish the installation record.'
mv -f "$lock/binary" "$binary" || fail 'Cannot publish the binary.'
printf 'Installed %s/any3d\n' "$PWD"
