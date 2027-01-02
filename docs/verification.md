# Verification

[Specification index](README.md) · [Build prerequisites](../README.md) · [Test fixtures](../tests/fixtures)

## Automated checks

GitHub Actions runs six checks across three workflows ([release build](../.github/workflows/build.yml), [tests](../.github/workflows/tests.yml), [Clippy and audit](../.github/workflows/ci.yml)) on pull requests targeting `main` and pushes to `main`. You can also start each workflow manually from the Actions tab. The build, Clippy and test jobs read the minimum Rust version from `Cargo.toml`. The release builds run on native amd64 and arm64 Ubuntu 22.04 runners. A separate job checks that both builds used identical codec sources and packages one source archive with both toolchain records. Clippy and tests run on Ubuntu 26.04. The audit job checks `Cargo.lock` against the current RustSec database. Both Clippy and the audit fail on warnings. Tests marked `#[ignore]` remain separate from the standard test run.

Run from the repository root with [the minimum supported Rust version](../Cargo.toml), currently 1.92.0.

```sh
cargo +1.92.0 build --locked --release --bin r9view
cargo +1.92.0 check --locked --all-targets
cargo +1.92.0 clippy --locked --all-targets -- -D warnings
cargo +1.92.0 test --locked
```

With `cargo-audit` installed, run `cargo audit --deny warnings` against the checked-in lockfile. The [Cargo manifest](../Cargo.toml) pins `i18n-config` to an [upstream revision](https://github.com/kellpossible/cargo-i18n/tree/2a16fbd4b35968f350966330770d600c17e4c7a8/i18n-config) that uses `toml` and still supports the published translation macros. A clean build needs access to that Git repository. Remove the patch when compatible crates.io releases use `toml`, then recheck the catalogs and audit results.

| Behavior | Where to check |
| --- | --- |
| Natural sorting, position of unlisted names, boundary conditions | [Folder tests](../src/app/folder.rs) |
| Still image selection, frame sequences, loop counts and SVG references | [Format fixtures](../tests/formats.rs) |
| Neighbor selection, promotion, cancellation, worker reuse and cache eviction | [Plan tests](../src/app/prefetch.rs), [pool tests](../src/media/decoder/pool.rs) and [decoder tests](../src/media/decoder.rs) |
| Playback deadlines and pause state | [Animation tests](../src/media/animation.rs) |
| Zoom calculations and scrollbar geometry | [View tests](../src/render/view.rs) and [scroll tests](../src/ui/scroll.rs) |
| Export naming, output pixels and replacement checks | [Save tests](../src/media/save.rs) |
| Configuration completion, persistence and key collisions | [CLI tests](../tests/config.rs), [file tests](../src/config/file.rs) and [keymap tests](../src/config/keymap.rs) |
| Settings controls, draft changes and shortcut capture | [Settings UI tests](../src/window/settings/ui_tests.rs) and [shortcut capture tests](../src/window/settings/keys.rs) |

The ignored tests require a wgpu adapter, Japanese font support, a private D-Bus session and a libheif build without a built-in HEVC decoder. Point the plugin path at an empty directory for this run.

```sh
LIBHEIF_PLUGIN_PATH="$(mktemp -d)" dbus-run-session -- cargo +1.92.0 test --locked -- --ignored
```

### Directory scan scheduling

Run `cargo test --locked --bin r9view app::folder::`. [Channel-driven tests](../src/app/folder/concurrent.rs) compare thread IDs across serial reads, cancellation, errors and job-local panic recovery. They start with zero threads, require one worker until cancellation stalls, hold two reads through 100 replacements and independently resolve a directory drop. Only the last waiting request can start. A gated notification verifies reuse even while the previous callback returns. Spawn and mailbox failures, source changes with real candidate decodes, queued navigation, enumeration checkpoints and shutdown with idle and active workers run without a Desktop runtime. The [save regression](../src/app/folder.rs) holds a posted result across two saves. On exit, disconnect both mailboxes and include both handles in the shared 500 ms read deadline.

### Display failure injection

Run `cargo test --locked --lib panic_`. The submitting test attaches a one-shot fault to the next display. Bounded channels verify a single terminal event, retained pixels, recovery at a new SVG size and reuse of the same worker. Cases include snapshot restore, stale input, parked and in-flight promotion, unselected speculation, cancellation and a panicking callback. The process panic hook remains installed, so injected panics can appear in logs.

## Offscreen rendering

The [GPU verifier](../src/bin/verify-gpu.rs) renders into textures and reads the pixels back. It writes diagnostic images under `results/`, replacing previous captures of the same name. Create this directory before running the verifier.

```sh
mkdir -p results
cargo +1.92.0 run --locked --bin verify-gpu
cargo +1.92.0 run --locked --bin compare -- tests/fixtures/position.png results/position-buffer.png 144 44
```

- For actual size, the full frame must match the reference, including margins and clipped edges. At 800 × 600 the 512 × 512 position fixture starts at (144, 44). The [comparison tool](../src/bin/compare.rs) must report 262,144 compared pixels and zero mismatches.
- Reducing the black and white checker fixture to 256 × 256 with Area must produce a uniform gray within one code value of 188 in every channel.
- The verifier also exercises [filter references](../src/bin/verify-gpu/reference.rs), transparency, orientation, animation, SVG, transitions and UI overlays. Record the adapter and backend when investigating a difference. A software adapter can run these checks.

## Interactive acceptance scenarios

Use a temporary folder with disposable files and a separate configuration and state directory. For example, after building the viewer, run the following in a fresh shell. Keep that shell for subsequent launches.

```sh
cargo +1.92.0 build --locked --bin r9view
work=$(mktemp -d) || exit 1
export XDG_CONFIG_HOME="$work/config" XDG_STATE_HOME="$work/state"
mkdir "$work/images"
cp tests/fixtures/position.png "$work/images/photo2.png"
cp tests/fixtures/checker.png "$work/images/photo10.png"
cp tests/fixtures/position.png "$work/images/photo.bin"
printf 'invalid image' > "$work/images/photo3.png"
target/debug/r9view --write-config
target/debug/r9view "$work/images"
```

| Scenario | Steps | Expected observation |
| --- | --- | --- |
| [Bounded prefetch](media.md#prefetch-and-history) | Navigate through animated neighbors with both counts at 100, then zero. Inspect image-decode threads and file descriptors. | At most five normal workers plus one draining-overlap slot. Zero neighbors permits two plus one. Eviction releases retained files. |
| [Promotion and exit](media.md#decode-cancellation) | Select a large image during its speculative decode, immediately advance to a small one and then repeat while quitting. | The unchanged large image starts decoding only once. The latest selection wins. All read workers share one 500 ms exit grace period. |
| [Rapid transitions](rendering.md#edits-and-transitions) | With a 250 ms transition, step through contrasting images at 100 ms intervals. Pause, then step once. Repeat with both fade modes and with a held arrow key. | The first move animates. Rapid steps show individual images without accumulating blends. After the pause, the next single step animates again. |
| [Rapid navigation](viewer.md#opening-and-replacing-images) | Disable the image cache. Place two large JPEGs between two small images. Starting on the first file, press Right three times during decoding. Then press Left and immediately Right. | The last file appears. For navigation lasting more than 100 ms, the bar shows the latest requested position and filename while the title stays with the displayed file. Fast loads skip the loading label. Superseded decodes that reached a checkpoint log `cancelled` without a failure toast. Reversing to the last file keeps its view. |
| [Directory navigation](viewer.md#directory-snapshot) | With defaults, press Right twice, then Left. Wait for each navigation to finish before pressing the next key. | Start at `photo2.png` (1 of 3). Skip the corrupt entry to `photo10.png` (3 of 3), stop there, then return to the first file. |
| [Content detection](media.md#format-selection) | Open `photo.bin` directly. Open a copy named `photo.jpg` next. | Both decode as PNG and warn about the suffix. Only the JPEG-named copy receives a list position after scanning. |
| [Zoom and scroll](rendering.md#scrolling) | Choose a size larger than the viewport. Pan, then Ctrl+wheel over a recognizable point away from the edges. | The point stays under the pointer within rounding and scroll limits. Fit restores the entire picture. |
| [Animation](media.md#playback-clock) | Open `tests/fixtures/bounce.gif`. Press Space, wait and press Space again. | Motion stops, the animation indicator remains and playback resumes from the held frame. |
| [Uncached replay](media.md#file-backed-playback) | Set `memory.animation_cache_mib = 0` and `view.autoplay = false`, restart and open a disposable copy of `tests/fixtures/decode/cycle.gif`. Delete the copy, then press Space. After it stops, press Space again. | Each run starts at the first frame, plays two passes and holds the last frame. Restore defaults after testing. |
| [Edits and output](desktop.md#copy-drag-and-export) | Rotate a non-square transparent image, zoom in, copy, Ctrl+drag to a file manager and save as PNG. | Paste and PNG show the entire rotated frame with alpha. The drag offers the original file. Save As leaves the source selected and the rotation active. |
| [Preview and persistence](configuration.md#editing-settings) | Apply a white background, preview black and export the rotated image as JPEG. Cancel settings. | Fully transparent regions away from edges export as white. The viewer returns to the applied background. |
| [Shortcut activation](configuration.md#shortcut-reference) | In an empty window, remove all Open bindings, apply, then restore the defaults on the Key Bindings page and save. | The open hint loses its shortcut and Ctrl+O stops working. Restoring defaults reactivates both immediately. |
| [Concurrent changes](configuration.md#loading-and-writing) | With a preference edit pending, change a different effective preference in `config.toml` externally and apply the draft. | Saving is blocked. The editor retains the draft and the external change survives. |
| [Window restoration](configuration.md#window-state) | Resize a normal window, maximize, close, relaunch and unmaximize. | With restoration enabled, the viewer starts maximized and restores the prior normal size within the monitor bounds. |

Repeat chooser, clipboard, drop, outgoing drag and context menu checks with `--wayland` and `--x11` on supported desktops. Confirm that chooser cancellation leaves the image unchanged and a directory drop opens its first readable candidate. Check [backend differences](desktop.md#backend-differences) when interpreting placement and clipboard ownership. Offscreen pixel comparisons do not exercise the desktop portal, compositor or receiving application.

## Shared pool measurements

Linux release build, base 89c1399 and shared pool 71fbb7d. Use six distinct frames at 25 fps, two warmups and seven timed runs per input. Submit, await notification, extract the snapshot and time restore through the Loaded channel. Advance the clock to frame two and time request_next through Next. Times below are medians in milliseconds, base → retained. These exclude presentation and GPU work. RSS is the first parked process delta in MiB in a fresh run. It includes allocator and codec threads. Estimates include both frames and the revised scratch charge.

| Format | Size | Loaded | Third | RSS / estimate MiB |
|---|---|---:|---:|---:|
| GIF | 640×360 | .216 → .069 | 3.58 → 1.24 | 4.8 / 8.5 |
| APNG | 640×360 | .209 → .129 | 7.51 → 2.32 | 5.8 / 9.4 |
| WebP | 640×360 | .239 → .133 | 6.15 → 2.07 | 6.0 / 10.3 |
| AVIF | 640×360 | .231 → .156 | 4.07 → .42 | 6.8 / 16.3 |
| JPEG XL | 640×360 | .090 → .027 | 29.99 → 10.55 | 16.4 / 21.7 |
| GIF | 1920×1080 | .281 → .265 | 39.72 → 9.53 | 27.5 / 44.0 |
| APNG | 1920×1080 | .299 → .206 | 53.14 → 14.38 | 32.0 / 52.8 |
| WebP | 1920×1080 | .327 → .207 | 50.46 → 15.10 | 36.9 / 59.6 |
| AVIF | 1920×1080 | .281 → .269 | 29.06 → 4.20 | 32.7 / 114.9 |
| JPEG XL | 1920×1080 | .185 → .157 | 140.98 → 47.60 | 75.0 / 162.7 |

In separate instrumented runs (three per 640×360 format), count open_input, stream construction including restart, and iterator yields through frame three. Counts per selection fell from 2/2/5 to 1/1/3. Previously a speculative worker and a new display thread participated. One retained worker handled both stages. See retained_streams_advance_on_their_original_worker for the thread and pixel checks. All ten parked samples recorded zero process CPU ticks over 500 ms. The JPEG XL case added 25 threads including native threads. Small JPEG XL and WebP samples informed the extra scratch allowance. RSS deltas vary with allocator reuse.

In a separate release harness, prefill N animation leases, release one per step while available and replace the current GIF handle 500 times per N, retrying on worker wake. Sample image-decode entries in /proc/self/task after each selection. Peaks for N = 0 through 4 were 3, 3, 4, 5 and 6. Pool stop through final join took 45–223 microseconds across these five local runs. These are scheduling measurements without a window or blocked filesystem.
