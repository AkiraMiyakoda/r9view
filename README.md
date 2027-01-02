# r9view

[![Version](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2FAkiraMiyakoda%2Fr9view%2Fmain%2FCargo.toml&query=package.version&prefix=v&label=version&style=flat-square&color=blue)](Cargo.toml)
[![License](https://img.shields.io/github/license/AkiraMiyakoda/r9view?style=flat-square&color=orange)](LICENSE.md)
[![Build](https://img.shields.io/github/actions/workflow/status/AkiraMiyakoda/r9view/build.yml?branch=main&event=push&label=build&style=flat-square)](https://github.com/AkiraMiyakoda/r9view/actions/workflows/build.yml)
[![Tests](https://img.shields.io/github/actions/workflow/status/AkiraMiyakoda/r9view/tests.yml?branch=main&event=push&label=tests&style=flat-square)](https://github.com/AkiraMiyakoda/r9view/actions/workflows/tests.yml)

r9view is a Linux image viewer for Wayland and X11. Its design goal is **Simple & Fast**.

Browse a folder and press **Ctrl+1** to inspect an image at 100% zoom. At this zoom level, r9view renders images pixel for pixel, regardless of your desktop scaling setting.

For fast zooming, r9view uses the GPU to scale and filter raster images. You can choose from six GPU-accelerated filters and set different filters for enlarging and reducing images.

The interface supports English and Japanese and follows your desktop language by default.

[![r9view displaying a frozen lake with Lanczos3 selected in the Upscale filter menu](assets/screenshots/upscale-filter.webp)](assets/screenshots/upscale-filter.png)

## Build and run

You'll need Rust 1.92 or newer with Cargo, a Wayland or X11 session, and a graphics driver that supports an 8-bit sRGB surface. r9view uses wgpu for rendering and XDG Desktop Portal for file dialogs.

The release build has been verified on Ubuntu 26.04.1 LTS (x86-64). On Ubuntu, install the build dependencies and desktop libraries:

```sh
sudo apt install build-essential pkg-config clang libclang-dev libjpeg-turbo8-dev libavif-dev libheif-dev libheif-plugin-libde265 \
  libfontconfig1-dev libfreetype-dev libwayland-dev libxkbcommon-dev \
  libx11-6 libxcb1 libxcursor1 libxi6 libxrandr2 libxkbcommon-x11-0 \
  libvulkan1 xdg-desktop-portal
```

Use the Vulkan driver and portal backend for your system. For example, many Intel and AMD systems use `mesa-vulkan-drivers`, and `xdg-desktop-portal-gtk` provides a GTK file chooser.

The build requires pkg-config, libclang and the development files for libjpeg-turbo, libavif (1.3 or newer) and libheif (1.21 or newer). JPEG decoding uses the system libjpeg API with 8-bit RGBA support. AVIF decoding requires libavif with dav1d support. On Ubuntu, HEIC and HEIF files encoded with HEVC require the separate `libheif-plugin-libde265` package. The dynamic linker does not list this plugin among the executable dependencies.

From the repository root, build r9view and open the sample photo:

```sh
cargo build --release --locked --bin r9view
./target/release/r9view assets/screenshots/lake-1920.png
```

**Try the filters.** Press **Ctrl+3** to zoom to 300%, then drag the image until you can see the trees along the shoreline. Press **N** to cycle through filters. The status bar shows the zoom level and active filter. Right-click and choose **Upscale filter** to select one directly.

### Build with static JPEG decoding

Set `LIBJPEG_STATIC=1` to link the development package's `libjpeg.a` into
r9view. This avoids requiring the same libjpeg shared library on Ubuntu
and Debian. Ubuntu's `libjpeg-turbo8-dev` includes the archive.

```sh
export LIBJPEG_STATIC=1
cargo build --release --locked --bin r9view
cargo test --locked
```

Unset `LIBJPEG_STATIC` to restore dynamic linking. The static JPEG, AVIF
and HEIF options can be used together. When distributing a static JPEG
build, include the package's copyright notices and this acknowledgment.

This software is based in part on the work of the Independent JPEG Group.

### Build with static AVIF decoding

For distribution builds, replace `libavif-dev` with the following steps.
The script builds dav1d 1.5.3 and libavif 1.3.0 in a private prefix. It
verifies both source archives and installs the license files under
`share/licenses`. Include those files when distributing the executable.

```sh
sudo apt install cmake curl meson ninja-build nasm
prefix="$PWD/target/avif"
tools/build-avif.sh "$prefix"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LIBAVIF_STATIC=1
cargo build --release --locked --bin r9view
cargo test --locked
```

The same shell can also run the optional HEVC build below. Both builds
preserve existing pkg-config search paths. Without these environment
variables, Cargo uses the system libraries.

### Build with an optional HEVC plugin

For distribution builds, use the following steps in place of installing
`libheif-dev` and `libheif-plugin-libde265`. Keep the other build dependencies.

```sh
sudo apt install cmake curl libde265-dev
prefix="$PWD/target/heif"
tools/build-heif.sh "$prefix"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LIBHEIF_STATIC=1
export LIBHEIF_PLUGIN_PATH="$prefix/lib/libheif"
cargo build --release --locked --bin r9view
cargo test --locked
LIBHEIF_PLUGIN_PATH="$(mktemp -d)" cargo test --locked --test formats missing_hevc_plugin -- --ignored
```

The script builds libheif 1.21.2 as a static library. Ship only
`$prefix/lib/libheif/libheif-libde265.so` alongside the executable for HEVC.
Install the plugin in `/usr/lib/r9view/libheif` for Debian packages. For an
AppImage, set `LIBHEIF_PLUGIN_PATH` in the launcher to the absolute path of
that directory inside the mounted AppDir. The build prefix is only for local tests.

Only the plugin links to the system's `libde265.so.0`. Users can install
`libde265-0` on Debian or Ubuntu to view HEVC images. Other formats work
without it. Treat this runtime package as optional when generating package
dependencies. The default Cargo build still uses the system libheif.

### Download Linux packages from CI

Open [Build](https://github.com/AkiraMiyakoda/r9view/actions/workflows/build.yml)
in GitHub Actions and select **Run workflow** to build a branch or tag.
The workflow also runs on pull requests to main, pushes to main and tags
starting with `v`. Each successful run provides separate Linux amd64 and arm64 artifacts, each
containing a Debian package, an AppImage and `SHA256SUMS`. The matching
`linux-source` artifact contains a shared source archive and its own checksum.

Extract the archive and run these commands in the extracted directory.

```sh
sha256sum -c SHA256SUMS
chmod +x ./*.AppImage
```

Use `sudo apt install ./r9view_*.deb` to install the Debian package or
run the AppImage directly. The artifact archive does not preserve executable
permissions.

A release tag must match the package version in Cargo.toml, for example
`v0.4.1` for version `0.4.1`. Tagged Debian packages use the Cargo version
without a Debian revision. Bump the patch version for packaging or dependency fixes.
CI builds append `~ci<run>.<attempt>` and local builds append `~local`.
Both sort below the release with the same Cargo version.

Pushing a matching tag also creates a draft GitHub Release with both sets of packages,
one shared source archive, a combined `SHA256SUMS` and a first-parent changelog since the previous version tag.
Edit the overview and acknowledgements in the draft, review the change
list, and publish manually in GitHub Releases. Reruns refresh draft assets only.
Published releases are skipped. Manual workflow runs only build artifacts.

### Build a local AppImage (x86-64 or ARM64)

Use Ubuntu 22.04 for the oldest supported build environment. Install the
base dependencies above except for the AVIF and HEIF packages. Use Rust
1.92 or newer, then run these commands from the repository root.

```sh
sudo apt install cmake curl meson ninja-build nasm libde265-dev squashfs-tools python3
tools/build-avif.sh "$PWD/target/avif"
tools/build-heif.sh "$PWD/target/heif"
tools/build-appimage.sh
./target/r9view-$(uname -m).AppImage photo.jpg
```

The packaging script checks the AppImage runtime against a pinned SHA-256.
Set `APPIMAGE_RUNTIME` to a matching local runtime to avoid downloading it.
The upstream continuous release can change. Review the new runtime before
updating the checksum.

Both package builders use the system FreeType library (2.11.1 or newer)
instead of compiling a second copy. Regular Cargo builds are unchanged.
The AppImage uses the host's FreeType, Fontconfig, graphics drivers, fonts
and desktop services.
Install `libde265-0` for HEVC images. If FUSE is unavailable, use
`./target/r9view-$(uname -m).AppImage --appimage-extract-and-run photo.jpg`.
For public distribution, also supply the corresponding library sources
and rebuild materials for the statically linked components.

### Build a local Debian package (amd64 or arm64)

Build on Ubuntu 22.04 to target Debian 12 and Ubuntu 22.04 or later.
Use the same base dependencies and private codec builds as for the
AppImage. The Debian builder requires `dpkg-dev` and does not need
`squashfs-tools` or the AppImage runtime.

```sh
sudo apt install dpkg-dev cmake curl meson ninja-build nasm libde265-dev python3
tools/build-avif.sh "$PWD/target/avif"
tools/build-heif.sh "$PWD/target/heif"
tools/build-deb.sh
```

Install the resulting file with `sudo apt install ./target/r9view_0.4.1~local_$(dpkg --print-architecture).deb`,
substituting the filename printed by the script. The package installs
`/usr/bin/r9view`, a desktop launcher and a private HEVC plugin.
APT normally installs the recommended `libde265-0` decoder. If you skip
recommendations, install it separately for HEVC images. Use a working
Vulkan driver and desktop portal backend for your system.

### Install for your user account

To put the executable in Cargo's bin directory and add a desktop launcher, run:

```sh
cargo install --locked --path . --bin r9view
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm644 assets/icon.svg "$data_home/icons/hicolor/scalable/apps/r9view.svg"
install -Dm644 assets/r9view.desktop "$data_home/applications/r9view.desktop"
```

The launcher runs `r9view` by name. Make sure your desktop session includes Cargo's bin directory (usually `~/.cargo/bin`) in its `PATH`.

## Open images

```sh
r9view                         # Start with an empty window
r9view photo.jpg               # Open a file and browse its neighbors
r9view ~/Pictures              # Browse one folder, excluding subfolders
r9view --x11 photo.jpg         # Use X11 or XWayland
r9view --wayland photo.jpg     # Use native Wayland
r9view --new-window photo.jpg  # Open independently even in single-instance mode
```

By default, r9view prefers Wayland when available and otherwise uses X11. You can also drop a file or folder onto the window. Folders use natural filename order by default, so `photo2.jpg` comes before `photo10.jpg`.

Each launch opens a separate window by default. To reuse one viewer, enable **Use a single instance** in **General** (`window.single_instance`) and restart. Use `--new-window` to compare images side by side.

### Default controls

| Action | Input |
| --- | --- |
| Open a file | Ctrl+O |
| Previous / next image | ← / → or wheel up / down |
| Fit the entire image to the window | Ctrl+0 |
| View at 100% (1:1 pixels) | Ctrl+1 |
| Zoom to 200% through 900% | Ctrl+2 through Ctrl+9 |
| Zoom in / out | Ctrl+wheel |
| Pan an oversized image | Left or middle drag |
| Scroll horizontally | Shift+wheel |
| Cycle the active filter | N |
| Pause, resume or replay a finished animation | Space |
| Copy the image | Ctrl+C |
| Show the file in its folder | Ctrl+Shift+O |
| Save a rotated or flipped image | Ctrl+Shift+S |
| Open the menu | Right-click |
| Quit | Esc |

To drag the original file into another application, hold **Ctrl** while dragging with the left mouse button. A plain left drag also works when the image fits in the window.

### Zoom and filters

**100% zoom (Ctrl+1)** maps each image pixel to one pixel in the window buffer. Even at 200% desktop scaling, a 640 × 480 image occupies 640 × 480 buffer pixels. With fractional scaling, the desktop compositor may rescale the window before it reaches the screen.

**Fit** scales the image up or down to fill the available space while preserving its aspect ratio. Choose **Shrink only** from the zoom menu to keep smaller images at their original size.

Both scaling directions default to **Lanczos3**. Other choices are Nearest, Bilinear, Area, Bicubic (Catmull-Rom), and Bicubic (Mitchell). Pressing **N** changes only the filter for the current direction. At 100% or when viewing SVGs, no resampling filter is active.

### Rotate, flip, and export

Right-click and use **Rotate** or **Flip** under **Edit**. Choose **Reset** to undo all orientation changes. Opening another image also clears them. The original file stays unchanged unless you explicitly overwrite it.

**Save As** becomes available when the orientation differs from the original. It exports the entire image, independent of zoom and display filters. PNG and lossless WebP preserve transparency. JPEG fills transparent areas with the configured background color.

Animations export as a single frame and SVGs as raster images at their intrinsic size. Exports omit the original EXIF metadata and ICC profile.

## Supported formats

| Format | What r9view displays |
| --- | --- |
| JPEG, BMP | Still image |
| PNG, WebP, AVIF, JPEG XL | Still images and animations, including APNG |
| GIF | Animation if loop information is present, otherwise the first frame |
| HEIC, HEIF | Primary image or the first frame of a sequence. HEVC-encoded images require libde265 (`libde265-0` on Debian and Ubuntu). |
| TIFF | First page |
| ICO | Largest image by pixel count, preferring higher color depth in a tie |
| SVG | Static rendering using system fonts |

## Configuration

On first launch, r9view creates [config.toml](assets/config.toml) and [keymap.toml](assets/keymap.toml) in `$XDG_CONFIG_HOME/r9view/`, normally `~/.config/r9view/`. Right-click and choose **General…** or **Key Bindings…** to open the settings window. Switch pages in the sidebar. **Reset this page** restores the defaults for the current page. Choose **Apply** to save changes and keep the window open, or **Save** to save and close. **Cancel** discards changes made since the last save.

**Display** previews filters, background color, and the transparency checkerboard while you adjust them. Filters selected from the context menu or with **N** last only for the current session. The settings window shows the saved defaults, so saving an unrelated change preserves those defaults.

In **Key Bindings**, search for an action, click **+**, then press a key combination or turn the mouse wheel. If another action uses the shortcut, you can move it. Click **×** to remove a binding. Saved shortcuts take effect immediately. Restart r9view to apply other settings or changes made directly to the files.

r9view stores window state and the last folder selected in the Open dialog in `$XDG_STATE_HOME/r9view/window.toml`, normally `~/.local/state/r9view/window.toml`.

For example, to enlarge pixel art with sharp edges and use area averaging for smaller previews, update the existing `[view]` section in `config.toml`:

```toml
[view]
upscale_filter = "nearest"
downscale_filter = "area"
```

To add Page Up and Page Down for folder navigation, replace these entries in `keymap.toml`:

```toml
previous_image = ["ArrowLeft", "PageUp", "WheelUp"]
next_image = ["ArrowRight", "PageDown", "WheelDown"]
```

Each array replaces the default bindings for that action. Use `[]` to unbind an action. Assign each input to only one action. If the keymap is invalid, r9view reports the error on stderr and uses the default bindings for that session.

Run `r9view --write-config` to create both files or fill in missing defaults and print their paths without opening a window. This command can reset invalid settings to their defaults. It refuses to overwrite malformed TOML or an invalid keymap.

## Development

Run the checks from the repository root:

```sh
cargo check --locked --all-targets
cargo test --locked
```

The settings tests simulate clicks, key presses, and scrolling in egui without a display server or GPU. They use a temporary directory for saved settings. To run just these tests, use `cargo test --locked --bin r9view window::settings::`.

See [Translating r9view](TRANSLATING.md) to add another language.

## License

r9view is available under the [MIT License](LICENSE.md). The bundled [Tabler Icons](assets/tabler-icons/LICENSE) also use the MIT License. The [sample photograph](assets/screenshots/SOURCE.md) is available under CC0 1.0.

Both Linux packages use static libheif (LGPLv3). The AppImage runtime
also uses libfuse (LGPLv2.1). See [third-party notices and rebuild
instructions](THIRD_PARTY.md) for the license texts and source layout.
