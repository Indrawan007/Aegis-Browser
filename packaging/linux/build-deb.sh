#!/usr/bin/env bash
# Build the aegis-browser .deb from release binaries.
#
# Usage: packaging/linux/build-deb.sh [amd64|arm64]
# Env:   TARGET_DIR  where the binaries are (default: target/release)
#        OUT_DIR     where the .deb goes (default: dist)
#        DEB_VERSION version override (default: workspace version)
#
# Needs dpkg-deb (dpkg), readelf and strip (binutils). dpkg-shlibdeps
# (dpkg-dev) is used when present to compute Depends; otherwise a small
# soname-to-package table is used, and an unknown soname fails the build
# so the table cannot silently go stale. Libraries the windowing stack
# loads at run time with dlopen (GL, EGL, Wayland) are invisible to both,
# so they are always declared.
set -euo pipefail

cd "$(dirname "$0")/../.."

ARCH="${1:-}"
if [ -z "$ARCH" ]; then
    ARCH="$(dpkg --print-architecture 2>/dev/null || uname -m)"
fi
case "$ARCH" in
    x86_64) ARCH=amd64 ;;
    aarch64) ARCH=arm64 ;;
    amd64|arm64) ;;
    *)
        echo "build-deb: unknown architecture '$ARCH'" >&2
        exit 1
        ;;
esac

TARGET_DIR="${TARGET_DIR:-target/release}"
OUT_DIR="${OUT_DIR:-dist}"
PKG=aegis-browser
VERSION="${DEB_VERSION:-$(sed -n '/^\[workspace.package\]/,/^\[/p' Cargo.toml \
    | sed -n 's/^version = "\([^"]*\)"/\1/p' | head -n 1)}"
if [ -z "$VERSION" ]; then
    echo "build-deb: cannot read the workspace version from Cargo.toml" >&2
    exit 1
fi

for bin in aegis-desktop aegis-snapshot; do
    if [ ! -x "$TARGET_DIR/$bin" ]; then
        echo "build-deb: $TARGET_DIR/$bin is missing; build the release binaries first" >&2
        echo "  cargo build --release -p aegis-desktop -p aegis-snapshot" >&2
        exit 1
    fi
done
command -v dpkg-deb >/dev/null || { echo "build-deb: dpkg-deb not found (install 'dpkg')" >&2; exit 1; }

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
ROOT="$STAGE/${PKG}_${VERSION}_${ARCH}"
mkdir -p "$ROOT/DEBIAN" \
         "$ROOT/usr/bin" \
         "$ROOT/usr/share/applications" \
         "$ROOT/usr/share/icons/hicolor/scalable/apps" \
         "$ROOT/usr/share/doc/$PKG"

install -m 0755 "$TARGET_DIR/aegis-desktop" "$ROOT/usr/bin/aegis-browser"
install -m 0755 "$TARGET_DIR/aegis-snapshot" "$ROOT/usr/bin/aegis-snapshot"
if command -v strip >/dev/null; then
    strip "$ROOT/usr/bin/aegis-browser" "$ROOT/usr/bin/aegis-snapshot"
fi

install -m 0644 packaging/linux/aegis-desktop.desktop \
    "$ROOT/usr/share/applications/aegis-desktop.desktop"
install -m 0644 packaging/linux/aegis-browser.svg \
    "$ROOT/usr/share/icons/hicolor/scalable/apps/aegis-browser.svg"
install -m 0644 packaging/linux/copyright \
    "$ROOT/usr/share/doc/$PKG/copyright"
{
    echo "$PKG ($VERSION) unstable; urgency=low"
    echo
    echo "  * Paket Debian pertama."
    echo
    echo " -- Aegis Browser Contributors  $(date -R)"
} | gzip -n -9 > "$ROOT/usr/share/doc/$PKG/changelog.gz"

# --- Depends ---------------------------------------------------------------

declare -A DEPS=()
add_dep() {
    local item="${1// }"
    [ -n "$item" ] || return 0
    DEPS["${item%%(*}"]="$1"
}
add_deps() {
    local item
    local IFS=','
    for item in $1; do
        add_dep "$(echo "$item" | sed 's/^ *//;s/ *$//')"
    done
}

# Fallback table for when dpkg-shlibdeps is unavailable: soname -> package.
soname_package() {
    case "$1" in
        libc.so.6|libm.so.6|libpthread.so.0|libdl.so.2|librt.so.1|ld-linux-x86-64.so.2|ld-linux-aarch64.so.1) echo "libc6 (>= 2.34)" ;;
        libgcc_s.so.1) echo "libgcc-s1" ;;
        libstdc++.so.6) echo "libstdc++6" ;;
        libGL.so.1) echo "libgl1" ;;
        libEGL.so.1) echo "libegl1" ;;
        libX11.so.6) echo "libx11-6" ;;
        libXext.so.6) echo "libxext6" ;;
        libXcursor.so.1) echo "libxcursor1" ;;
        libXrandr.so.2) echo "libxrandr2" ;;
        libXi.so.6) echo "libxi6" ;;
        libxcb.so.1) echo "libxcb1" ;;
        libxcb-xfixes.so.0) echo "libxcb-xfixes0" ;;
        libxcb-randr.so.0) echo "libxcb-randr0" ;;
        libxkbcommon.so.0) echo "libxkbcommon0" ;;
        libxkbcommon-x11.so.0) echo "libxkbcommon-x11-0" ;;
        libwayland-client.so.0) echo "libwayland-client0" ;;
        libwayland-cursor.so.0) echo "libwayland-cursor0" ;;
        libwayland-egl.so.1) echo "libwayland-egl1" ;;
        libdecor-0.so.0) echo "libdecor-0-0" ;;
        libfontconfig.so.1) echo "libfontconfig1" ;;
        libdbus-1.so.3) echo "libdbus-1-3" ;;
        *)
            echo "build-deb: no package known for soname '$1'; add it to packaging/linux/build-deb.sh" >&2
            return 1
            ;;
    esac
}

if command -v dpkg-shlibdeps >/dev/null; then
    for bin in aegis-browser aegis-snapshot; do
        add_deps "$(dpkg-shlibdeps -O -e"$ROOT/usr/bin/$bin" 2>/dev/null \
            | sed 's/^shlibs:Depends=//')"
    done
else
    command -v readelf >/dev/null || { echo "build-deb: install 'binutils' or 'dpkg-dev'" >&2; exit 1; }
    for bin in aegis-browser aegis-snapshot; do
        for soname in $(readelf -d "$ROOT/usr/bin/$bin" \
                | sed -n 's/.*(NEEDED).*\[\(.*\)\].*/\1/p'); do
            dep="$(soname_package "$soname")"
            add_dep "$dep"
        done
    done
fi

# Loaded with dlopen at run time, so neither path above can see them:
# GL and EGL (the glow renderer), the Wayland client and cursor libraries
# (winit loads them itself), xkbcommon with its X11 glue (the X11 keyboard
# map; without it the X11 backend panics at startup), and libdecor for
# client-side window decorations on Wayland.
add_dep "libgl1"
add_dep "libegl1"
add_dep "libwayland-client0"
add_dep "libwayland-cursor0"
add_dep "libxkbcommon0"
add_dep "libxkbcommon-x11-0"
add_dep "libdecor-0-0"

DEPENDS=""
for pkg in $(printf '%s\n' "${!DEPS[@]}" | sort); do
    DEPENDS="${DEPENDS:+$DEPENDS, }${DEPS[$pkg]}"
done

INSTALLED_SIZE="$(du -sk --exclude=DEBIAN "$ROOT" | cut -f 1)"

{
    echo "Package: $PKG"
    echo "Version: $VERSION"
    echo "Section: web"
    echo "Priority: optional"
    echo "Architecture: $ARCH"
    echo "Maintainer: Indrawan007 <https://github.com/Indrawan007/Aegis-Browser>"
    echo "Homepage: https://github.com/Indrawan007/Aegis-Browser"
    echo "Depends: $DEPENDS"
    echo "Installed-Size: $INSTALLED_SIZE"
    echo "Description: Browser eksperimental dengan sandbox per halaman"
    echo " Aegis adalah browser web eksperimental: setiap halaman berjalan di"
    echo " proses terpisah dalam sandbox Linux (seccomp, tanpa akses file),"
    echo " digambar oleh pipeline HTML/CSS/layout/renderer sendiri."
    echo " ."
    echo " Paket ini berisi jendela browser (tab, bilah alamat, riwayat,"
    echo " jendela privat) dan program snapshot untuk merender halaman"
    echo " menjadi PNG. Belum diaudit; jangan dipakai untuk akun penting."
} > "$ROOT/DEBIAN/control"

mkdir -p "$OUT_DIR"
OUT="$OUT_DIR/${PKG}_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$ROOT" "$OUT" >/dev/null
echo "$OUT"
sha256sum "$OUT"
