#!/bin/sh
# Build the AVIF decoder and its AV1 backend in a private prefix.
set -eu
prefix=$(realpath -m "${1:?usage: build-avif.sh PREFIX}")
jobs=${JOBS:-4}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

curl -fsSL https://codeload.github.com/videolan/dav1d/tar.gz/refs/tags/1.5.3 -o dav1d.tar.gz
curl -fsSL https://codeload.github.com/AOMediaCodec/libavif/tar.gz/refs/tags/v1.3.0 -o libavif.tar.gz
sha256sum -c - <<'SUMS'
cbe212b02faf8c6eed5b6d55ef8a6e363aaab83f15112e960701a9c3df813686  dav1d.tar.gz
0a545e953cc049bf5bcf4ee467306a2f113a75110edf59e61248873101cd26c1  libavif.tar.gz
SUMS
install -Dm644 dav1d.tar.gz "$prefix/src/dav1d.tar.gz"
install -Dm644 libavif.tar.gz "$prefix/src/libavif.tar.gz"
tar xf dav1d.tar.gz
tar xf libavif.tar.gz

meson setup dav1d-build dav1d-1.5.3 --prefix="$prefix" --libdir=lib \
    --default-library=static --buildtype=release -Denable_tools=false \
    -Denable_tests=false -Denable_docs=false
ninja -C dav1d-build -j "$jobs" install

export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
cmake -S libavif-1.3.0 -B avif-build -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_PREFIX_PATH="$prefix" -DBUILD_SHARED_LIBS=OFF \
    -DAVIF_CODEC_DAV1D=SYSTEM -DAVIF_LIBYUV=OFF -DAVIF_LIBSHARPYUV=OFF
cmake --build avif-build --parallel "$jobs"
cmake --install avif-build
install -Dm644 dav1d-1.5.3/COPYING "$prefix/share/licenses/dav1d/COPYING"
install -Dm644 libavif-1.3.0/LICENSE "$prefix/share/licenses/libavif/LICENSE"
