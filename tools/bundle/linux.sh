#!/bin/sh
# Builds axcel's Linux AppImage: a release build of axcel with its desktop
# entry, icons and AppStream metadata, packed into one file that runs on
# most distributions without installing.
#
#   tools/bundle/linux.sh [--no-build]
#
# Writes <target-dir>/dist/axcel-<version>-linux-<arch>.AppImage and prints
# its path last. Needs appimagetool on PATH or named by AXCEL_APPIMAGETOOL
# (https://github.com/AppImage/appimagetool/releases). The AppImage leaves
# the graphics and font libraries to the system, as the tarball does (see
# the README for the packages), and glibc must be at least as new as the
# build machine's.
set -eu

build=1
for arg in "$@"; do
    case "$arg" in
        --no-build) build=0 ;;
        -h | --help)
            sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "linux.sh: unknown argument: $arg" >&2
            exit 2
            ;;
    esac
done

[ "$(uname -s)" = Linux ] || { echo "linux.sh: run this on Linux" >&2; exit 1; }

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

tool=${AXCEL_APPIMAGETOOL:-$(command -v appimagetool || true)}
[ -n "$tool" ] || { echo "linux.sh: appimagetool not found; install it or set AXCEL_APPIMAGETOOL" >&2; exit 1; }

if [ "$build" = 1 ]; then
    cargo build --release --locked -p axcel
fi

target=$(tools/release/target_dir.sh)
binary="$target/release/axcel"
[ -f "$binary" ] || { echo "linux.sh: no release binary at $binary" >&2; exit 1; }

pkgid=$(cargo pkgid -p axcel)
version=${pkgid##*#}
version=${version##*@}
arch=$(uname -m)
id=io.github.rahadulx1.axcel

dist="$target/dist"
appdir="$dist/axcel.AppDir"
rm -rf "$appdir"
mkdir -p "$appdir/usr/bin"
cp "$binary" "$appdir/usr/bin/axcel"
tools/bundle/linux_share.sh "$appdir/usr"
# appimagetool wants the desktop entry and icon at the top as well.
cp "$appdir/usr/share/applications/$id.desktop" "$appdir/"
cp "$appdir/usr/share/icons/hicolor/256x256/apps/$id.png" "$appdir/"
ln -s "$id.png" "$appdir/.DirIcon"
ln -s usr/bin/axcel "$appdir/AppRun"

# Check the metadata where the validators are installed (desktop-file-utils
# and appstream); appimagetool's own AppStream check is skipped for this.
if command -v desktop-file-validate > /dev/null; then
    desktop-file-validate "$appdir/$id.desktop"
fi
if command -v appstreamcli > /dev/null; then
    appstreamcli validate --no-net --explain "$appdir/usr/share/metainfo/$id.metainfo.xml"
fi

out="$dist/axcel-$version-linux-$arch.AppImage"
rm -f "$out"
ARCH=$arch "$tool" --no-appstream "$appdir" "$out"
rm -rf "$appdir"
echo "$out"
