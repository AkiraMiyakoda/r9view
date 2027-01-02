#!/bin/sh
# Assemble a native Type 2 AppImage from the private codec prefixes.
set -eu
cd "$(dirname "$0")/.."
target=$(realpath -m "${CARGO_TARGET_DIR:-target}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app=$work/AppDir
. ./tools/stage-package.sh
cp -R licenses/appimage "$licenses/appimage"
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

case "$arch" in
    x86_64) digest=617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46 ;;
    aarch64) digest=9a72a744d221576c9347ec074243acc5c3c7568896b12714e0e82e9f0bf47900 ;;
esac
runtime=${APPIMAGE_RUNTIME:-$work/runtime}
if [ -z "${APPIMAGE_RUNTIME:-}" ]; then
    curl -fsSL --retry 3 https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-$arch -o "$runtime"
fi
echo "$digest  $runtime" | sha256sum -c -
mksquashfs "$app" "$work/app.squashfs" -noappend -all-root -no-progress -comp zstd -Xcompression-level 16 -b 1M -processors "${JOBS:-4}"
out="$target/r9view-$arch.AppImage"
cat "$runtime" "$work/app.squashfs" > "$out"
chmod 755 "$out"
sha256sum "$out"
