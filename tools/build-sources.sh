#!/bin/bash
# Run from the exact checked-out revision used by both package builders.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root="$work/r9view"
mkdir -p "$root/.cargo" "$root/sources"
git archive HEAD | tar -x -C "$root"
git rev-parse HEAD > "$root/REVISION"
diff -qr target/inputs-amd64/codecs target/inputs-arm64/codecs
for arch in amd64 arm64; do
    record="target/inputs-$arch/TOOLCHAIN"
    test -s "$record"
    cp "$record" "$root/TOOLCHAIN-$arch"
done
cp target/inputs-amd64/codecs/{dav1d,libavif,libheif}.tar.gz "$root/sources/"
if command -v rustup >/dev/null; then
    RUSTUP_TOOLCHAIN=$(rustup show active-toolchain | cut -d" " -f1)
    export RUSTUP_TOOLCHAIN
fi
(
    cd "$root"
    cargo vendor --locked --versioned-dirs vendor > "$work/config.toml"
    mv "$work/config.toml" .cargo/config.toml
    cargo metadata --offline --locked --format-version 1 > /dev/null
    cd sources
    curl -fsSL --retry 3 https://codeload.github.com/AppImage/type2-runtime/tar.gz/fedfad51acc2860b2916a1eef32ba4a500ff31ef -o runtime.tar.gz
    curl -fsSL --retry 3 https://github.com/libfuse/libfuse/releases/download/fuse-3.15.0/fuse-3.15.0.tar.xz -o fuse-3.15.0.tar.xz
    curl -fsSL --retry 3 https://codeload.github.com/vasi/squashfuse/tar.gz/refs/tags/0.5.2 -o 0.5.2.tar.gz
    sha256sum -c - <<'SUMS'
e27ea3c837e9c660e1a9a2993b673ae93bbb53077330efba8654031e302d4e8e  runtime.tar.gz
70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0  fuse-3.15.0.tar.xz
db0238c5981dabbd80ee09ae15387f390091668ca060a7bc38047912491443d3  0.5.2.tar.gz
SUMS
)
tar -C "$work" -czf target/r9view-source.tar.gz r9view
