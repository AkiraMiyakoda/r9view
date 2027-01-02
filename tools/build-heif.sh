#!/bin/sh
# Build the distribution's static libheif and optional HEVC plugin.
set -eu
prefix=$(realpath -m "${1:?usage: build-heif.sh PREFIX}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
if [ -n "${LIBHEIF_SOURCE:-}" ]; then
    cp -R "$LIBHEIF_SOURCE" libheif-1.21.2
else
    curl -fsSL https://codeload.github.com/strukturag/libheif/tar.gz/refs/tags/v1.21.2 -o source.tar.gz
    echo '79996de959d28ca82ef070c382304683f5cdaf04cbe2953a74587160a3710a36  source.tar.gz' | sha256sum -c -
    install -Dm644 source.tar.gz "$prefix/src/libheif.tar.gz"
    tar xf source.tar.gz
fi
cmake -S libheif-1.21.2 -B build -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
    -DBUILD_SHARED_LIBS=OFF -DCMAKE_POSITION_INDEPENDENT_CODE=ON \
    -DPLUGIN_DIRECTORY=/usr/lib/r9view/libheif -DPLUGIN_INSTALL_DIRECTORY=lib/libheif \
    -DENABLE_PLUGIN_LOADING=ON -DWITH_LIBDE265=ON -DWITH_LIBDE265_PLUGIN=ON \
    -DWITH_X265=OFF -DWITH_X264=OFF -DWITH_OpenH264_DECODER=OFF \
    -DWITH_AOM_DECODER=OFF -DWITH_AOM_ENCODER=OFF -DWITH_LIBSHARPYUV=OFF \
    -DWITH_EXAMPLES=OFF -DWITH_GDK_PIXBUF=OFF -DBUILD_TESTING=OFF
cmake --build build --target heif-libde265 --parallel "${JOBS:-4}"
cmake --install build
install -Dm644 libheif-1.21.2/COPYING "$prefix/share/licenses/libheif/COPYING"
