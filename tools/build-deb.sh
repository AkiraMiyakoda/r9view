#!/bin/sh
# Build a Debian package from the same codecs as the AppImage.
set -eu
cd "$(dirname "$0")/.."
[ "$(dpkg --print-architecture)" = amd64 ] || { echo 'Requires an amd64 builder' >&2; exit 1; }
target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app=$work/package
. ./tools/stage-package.sh

version=$(cargo pkgid --locked | sed 's/.*[@#]//')-${DEB_REVISION:-1~local2}
dpkg --validate-version "$version"
doc=$app/usr/share/doc/r9view
mv "$app/usr/share/licenses" "$doc/licenses"
install -m644 LICENSE.md "$doc/copyright"
printf "\nThird-party notices and licenses are in /usr/share/doc/r9view/licenses/.\n" >> "$doc/copyright"
gzip -n -9 "$doc/README.md"
mkdir -p "$app/DEBIAN" "$work/debian"
printf 'Source: r9view\n' > "$work/debian/control"
# Only the plugin requires libde265. Keep it out of the executable's Depends.
deps=$(cd "$work" && dpkg-shlibdeps -O -e"$app/usr/bin/r9view")
deps=${deps#shlibs:Depends=}
size=$(du -sk "$app/usr" | cut -f1)
cat > "$app/DEBIAN/control" <<CONTROL
Package: r9view
Version: $version
Architecture: amd64
Section: graphics
Priority: optional
Maintainer: r9view <AkiraMiyakoda@users.noreply.github.com>
Homepage: https://github.com/AkiraMiyakoda/r9view
Installed-Size: $size
Depends: $deps, fontconfig, libwayland-client0, libxkbcommon0, libx11-6, libxcb1, libxcursor1, libxi6, libxrandr2, libxkbcommon-x11-0, libvulkan1
Recommends: libde265-0, xdg-desktop-portal
Description: GPU-accelerated image viewer for Wayland and X11
 Browse local images with pixel-accurate zoom and GPU scaling filters.
 Install libde265-0 to decode HEVC images in HEIC and HEIF files.
CONTROL
(cd "$app" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)
out="$target/r9view_${version}_amd64.deb"
dpkg-deb --root-owner-group -Zxz --build "$app" "$out"
sha256sum "$out"
