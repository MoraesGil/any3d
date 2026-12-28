#!/bin/sh
set -eu
umask 077
unset CDPATH
export LC_ALL=C

fail() {
    printf 'any3d uninstall: %s\n' "$*" >&2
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

[ "$#" -eq 0 ] || fail 'Usage: uninstall.sh'
platform=$(uname -s)
case $platform in
    Darwin|Linux) ;;
    *) fail "Unsupported platform: $platform" ;;
esac

bin_dir=${ANY3D_BIN_DIR:-"${HOME:?Set HOME or ANY3D_BIN_DIR}/.local/bin"}
case $bin_dir in /*) ;; *) bin_dir=$PWD/$bin_dir ;; esac
while [ "$bin_dir" != / ] && [ "${bin_dir%/}" != "$bin_dir" ]; do
    bin_dir=${bin_dir%/}
done
[ ! -L "$bin_dir" ] || fail "Destination directory is a symbolic link: $bin_dir"
if ! exists "$bin_dir"; then
    printf 'any3d is not installed in %s\n' "$bin_dir"
    exit 0
fi
cd -P "$bin_dir" || fail "Cannot enter destination directory: $bin_dir"

binary=./any3d
record=./.any3d-install
lock=./.any3d-install.lock
mkdir "$lock" || fail "Cannot acquire install lock: $PWD/$lock"
trap 'rmdir "$lock"' 0
trap 'exit 1' HUP INT TERM

if ! exists "$record"; then
    ! exists "$binary" || fail "Refusing to remove an unmanaged file: $PWD/$binary"
    printf 'any3d is not installed in %s\n' "$PWD"
    exit 0
fi
[ -f "$record" ] && [ ! -L "$record" ] &&
    awk -F : '
        NR == 1 { if ($0 != "any3d-install-v1") exit 1; next }
        $0 !~ /^[0-9]+:[0-9]+:[0-9a-f]+:[0-9]+:[0-9]+:[0-9a-f]+$/ || length($6) != 64 { exit 1 }
        END { if (NR < 2 || NR > 3) exit 1 }
    ' "$record" || fail "Unexpected installation record: $PWD/$record"
if exists "$binary"; then
    # A remount can change the v1 device number. Match all other fields.
    [ -f "$binary" ] && [ ! -L "$binary" ] &&
        current=$(fingerprint "$binary") && grep -Eq "^[0-9]+:${current#*:}$" "$record" ||
        fail "Refusing to remove a modified or unmanaged file: $PWD/$binary"
    rm "$binary" || fail "Cannot remove $PWD/$binary"
fi
rm "$record" || fail "Cannot remove $PWD/$record"
printf 'Uninstalled %s/any3d\n' "$PWD"
