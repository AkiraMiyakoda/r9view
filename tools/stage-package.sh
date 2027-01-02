# Shared by the AppImage and Debian builders after setting app, work and target.
arch=$(uname -m)
deb_arch=$(dpkg --print-architecture)
host=$(rustc -vV | sed -n 's/^host: //p')
case "$arch:$deb_arch:$host" in
    x86_64:amd64:x86_64-unknown-linux-gnu|aarch64:arm64:aarch64-unknown-linux-gnu) ;;
    *) echo "Unsupported native builder: $arch $deb_arch $host" >&2; exit 1 ;;
esac

avif=${AVIF_PREFIX:-$target/avif}
heif=${HEIF_PREFIX:-$target/heif}
export PKG_CONFIG_PATH="$avif/lib/pkgconfig:$heif/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LIBJPEG_STATIC=1 LIBAVIF_STATIC=1 LIBHEIF_STATIC=1
# Jammy's FreeType 2.11.1 provides the ABI used by crossfont. Override the
# freetype-sys build script only for packages to avoid its bundled fallback.
pkg-config --print-errors --atleast-version=24.1.18 freetype2
cargo build --release --locked --bin r9view \
    --config "target.$host"'.freetype.rustc-link-lib=["dylib=freetype"]'
bin=$target/release/r9view
readelf -d "$bin" > "$work/dynamic"
if ! grep -Eq 'NEEDED.*\[libfreetype\.so\.6\]' "$work/dynamic"; then
    echo 'Expected a direct dependency on system FreeType' >&2
    exit 1
fi
if grep -E 'NEEDED.*lib(jpeg|avif|dav1d|heif|de265)\.so' "$work/dynamic"; then
    echo 'Unexpected shared codec dependency' >&2
    exit 1
fi

install -Dm755 "$bin" "$app/usr/bin/r9view"
install -Dm644 "$heif/lib/libheif/libheif-libde265.so" "$app/usr/lib/r9view/libheif/libheif-libde265.so"
install -Dm644 assets/icon.svg "$app/usr/share/icons/hicolor/scalable/apps/r9view.svg"
install -Dm644 assets/r9view.desktop "$app/usr/share/applications/r9view.desktop"
licenses=$app/usr/share/licenses
install -Dm644 LICENSE.md "$licenses/r9view/LICENSE.md"
install -Dm644 THIRD_PARTY.md "$licenses/THIRD_PARTY.md"
install -Dm644 assets/tabler-icons/LICENSE "$licenses/tabler-icons/LICENSE"
install -Dm644 README.md "$app/usr/share/doc/r9view/README.md"
cp -R "$avif/share/licenses/." "$heif/share/licenses/." "$licenses/"
install -Dm644 /usr/share/doc/libjpeg-turbo8-dev/copyright "$licenses/libjpeg-turbo/copyright"
cargo metadata --locked --format-version 1 --filter-platform "$host" > "$work/packages.json"
python3 tools/package-licenses.py "$work/packages.json" "$licenses"
