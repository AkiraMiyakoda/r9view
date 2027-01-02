# Third-party notices and rebuilding

r9view is distributed under the MIT license. Its dependencies retain their
own terms. This build uses **libheif under the GNU Lesser General Public
License version 3**. The AppImage runtime also links **libfuse under the
GNU Lesser General Public License version 2.1**. You may modify and relink
these libraries and reverse engineer the combined work to debug such
modifications. The software is provided without warranty.

## Where to find notices

The Debian package installs this directory at
`/usr/share/doc/r9view/licenses`. Run the AppImage with
`--appimage-extract` and open `squashfs-root/usr/share/licenses` to read
its copy. Paths below are relative to those directories.

- `r9view/LICENSE.md` and `tabler-icons/LICENSE` cover r9view and Tabler Icons.
- `libheif/COPYING` includes the LGPLv3 and GPLv3 texts. Both the static
  library and the separate HEVC adapter use libheif code. The host supplies
  the optional libde265 decoder. The packages do not contain libde265.
- `libavif/LICENSE` and `dav1d/COPYING` cover the AVIF and AV1 decoders.
- `libjpeg-turbo/copyright` contains the Ubuntu package notices.
  This software is based in part on the work of the Independent JPEG Group.
- Both packages dynamically link the host's FreeType and Fontconfig.
  The bundled FreeType sources in freetype-sys are not compiled for these
  packages. Their license is included in `rust/freetype-sys-*/FTL.TXT`.
- `rust/packages.txt` lists Cargo packages resolved for Linux, including
  build dependencies. It is an inventory, not a list of linked symbols.
  License texts are in the corresponding versioned subdirectories.
- `rust/epaint_default_fonts-*/` includes the notices for Hack, the emoji
  icon font, Noto Emoji (Copyright 2013 Google Inc. All Rights Reserved.
  SIL Open Font License 1.1), and Ubuntu Light (Copyright 2011 Canonical
  Ltd. Ubuntu Font Licence 1.0).
- AppImage only. See `appimage/LICENSE` for the Type 2 runtime and
  `appimage/libfuse.txt` for LGPLv2.1. The directory includes notices for
  musl, squashfuse, zstd, zlib and mimalloc.

## Rebuild with a modified library

Obtain the matching `r9view-*-source.tar.gz` alongside the binary from the
same build. Check `sha256sum -c SHA256SUMS` in the download directory before
extracting. The archive contains the project, its exact Git revision,
toolchain information, Cargo dependencies in `vendor/`, Cargo configuration
and the native source archives in `sources/`.

Use Ubuntu 22.04 on the matching architecture (amd64 or arm64) with the Rust version
recorded in `TOOLCHAIN-amd64` or `TOOLCHAIN-arm64`, respectively.
Install the system build packages listed in the Build workflow. From the
extracted project root, run the following commands. The AVIF build
downloads its checked sources again. The same archives are in `sources/`.

```sh
tools/build-avif.sh "$PWD/target/avif"
tar xf sources/libheif.tar.gz
# Edit libheif-1.21.2 before building.
LIBHEIF_SOURCE="$PWD/libheif-1.21.2" tools/build-heif.sh "$PWD/target/heif"
tools/build-deb.sh
tools/build-appimage.sh
```

Use a clean target directory for each rebuild. To run the executable
directly, set `LIBHEIF_PLUGIN_PATH="$PWD/target/heif/lib/libheif"` for
`target/release/r9view`.

For the AppImage runtime, extract `sources/runtime.tar.gz` and consult
`scripts/docker/build-with-docker.sh` in the extracted tree. Its
`scripts/common/install-dependencies.sh` applies `patches/libfuse/mount.c.diff`
to libfuse 3.15.0. The original libfuse and squashfuse archives are also
in `sources/`. To change libfuse, edit the patch or adjust the dependency
script to use your modified source. Rebuild the runtime, update the runtime
SHA-256 in your copy of `tools/build-appimage.sh` and set `APPIMAGE_RUNTIME`
to the absolute path of the new runtime before repackaging.

## Release checklist

Publish the matching source archive and checksums next to the binaries for each architecture
with the same access and no extra charge. Keep sources available for as
long as the binaries are offered. An expiring CI artifact alone cannot
serve as the source download for a permanent release. Review changed
dependency licenses, embedded assets and codec patent considerations
before distribution. Package checks do not establish patent clearance.
