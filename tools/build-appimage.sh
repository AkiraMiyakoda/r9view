#!/bin/sh
# Assemble a local x86-64 Type 2 AppImage from the private codec prefixes.
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -m)" = x86_64 ] || { echo 'Requires an x86-64 builder' >&2; exit 1; }
target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
avif=${AVIF_PREFIX:-$target/avif}
heif=${HEIF_PREFIX:-$target/heif}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app=$work/AppDir
export PKG_CONFIG_PATH="$avif/lib/pkgconfig:$heif/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LIBJPEG_STATIC=1 LIBAVIF_STATIC=1 LIBHEIF_STATIC=1
cargo build --release --locked --bin r9view
bin=$target/release/r9view
readelf -d "$bin" > "$work/dynamic"
if grep -E 'NEEDED.*lib(jpeg|avif|dav1d|heif|de265)\.so' "$work/dynamic"; then
    echo 'Unexpected shared codec dependency' >&2
    exit 1
fi

install -Dm755 "$bin" "$app/usr/bin/r9view"
install -Dm644 "$heif/lib/libheif/libheif-libde265.so" "$app/usr/lib/r9view/libheif/libheif-libde265.so"
install -Dm644 assets/icon.svg "$app/usr/share/icons/hicolor/scalable/apps/r9view.svg"
install -Dm644 assets/r9view.desktop "$app/usr/share/applications/r9view.desktop"
ln -s usr/share/applications/r9view.desktop "$app/r9view.desktop"
ln -s usr/share/icons/hicolor/scalable/apps/r9view.svg "$app/r9view.svg"
ln -s r9view.svg "$app/.DirIcon"
cat > "$app/AppRun" <<'LAUNCH'
#!/bin/sh
set -eu
dir=$(dirname "$(readlink -f "$0")")
export LIBHEIF_PLUGIN_PATH="$dir/usr/lib/r9view/libheif"
exec "$dir/usr/bin/r9view" "$@"
LAUNCH
chmod 755 "$app/AppRun"

licenses=$app/usr/share/licenses
install -Dm644 LICENSE.md "$licenses/r9view/LICENSE.md"
install -Dm644 README.md "$app/usr/share/doc/r9view/README.md"
cp -R "$avif/share/licenses/." "$heif/share/licenses/." "$licenses/"
install -Dm644 /usr/share/doc/libjpeg-turbo8-dev/copyright "$licenses/libjpeg-turbo/copyright"
cargo metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu > "$work/packages.json"
python3 tools/appimage-licenses.py "$work/packages.json" "$licenses"

runtime=${APPIMAGE_RUNTIME:-$work/runtime}
if [ -z "${APPIMAGE_RUNTIME:-}" ]; then
    curl -fsSL --retry 3 https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64 -o "$runtime"
fi
echo "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46  $runtime" | sha256sum -c -
mksquashfs "$app" "$work/app.squashfs" -noappend -all-root -no-progress -comp zstd -Xcompression-level 16 -b 1M -processors "${JOBS:-4}"
out="$target/r9view-x86_64.AppImage"
cat "$runtime" "$work/app.squashfs" > "$out"
chmod 755 "$out"
sha256sum "$out"
