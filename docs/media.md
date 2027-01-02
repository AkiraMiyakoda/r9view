# Media and playback

[Specification index](README.md) · [Directory snapshot](viewer.md#directory-snapshot) · [Rendering](rendering.md) · [Memory settings](configuration.md#prefetch-and-memory)

## Format selection

The viewer identifies images by content. The suffixes below drive directory scans, chooser filters and status warnings. For example, a PNG named `portrait.jpg` appears in the folder, decodes as PNG and shows a mismatch warning. A PNG named `portrait.bin` can be opened directly but is absent from the folder list.

Direct opens, navigation, prefetch and library file loads check the header before buffering the full file.

1. Read up to 16 bytes. This covers the fixed raster signatures and the extended ISO base media box header. Reject unknown data immediately unless it could start an XML document or contains an initial `ftyp` box.
2. For possible SVG, inspect at most the first 64 KiB. For `ftyp`, check the major and compatible brands within the declared box, skipping the minor version. Boxes larger than 64 KiB require a seekable input. Check their length against the file size and scan additional brands in blocks of at most 64 KiB. A non-image box can require scanning the entire box.
3. For every supported format except SVG, pass the open file to the decoder when it is a regular file with a known positive size. Other inputs use a complete byte snapshot after the probe succeeds. The library also accepts caller-supplied snapshots. A supported signature alone does not guarantee a valid image.

| Detected format | Recognized suffixes | Selection and decoding |
| --- | --- | --- |
| JPEG | `jpg`, `jpeg`, `jfif`, `pjpeg`, `pjp` | One still, including grayscale JPEG. Apply reported orientation. |
| PNG | `png`, `apng` | One still or the APNG animation according to the stream. |
| GIF | `gif` | Without loop information show only the first frame. Otherwise use the animation stream. |
| WebP | `webp` | Still or animation. Apply orientation to each displayed frame. |
| AVIF | `avif`, `avifs` | Still or sequence decoded with libavif and dav1d. Select sequence tracks when a track is present but the initial count is one. |
| JPEG XL | `jxl` | Raw codestream or container. Render loaded keyframes as needed. Request gray sRGB or sRGB and expand one to four channels to RGBA8. Incomplete streams fail. |
| HEIC, HEIF | `heic`, `heif` | Decode the primary image or first sample of a sequence as a still. Both suffixes are accepted for either label. |
| TIFF | `tif`, `tiff` | First page only. |
| BMP | `bmp` | One still. |
| ICO | `ico` | Largest width × height, then highest bit depth. A directory dimension byte of zero means 256. |
| SVG | `svg` | Static document rendered at the requested size using system fonts. Embedded image data is supported. External image paths and URLs are ignored. |

### Identification and normalization

- JPEG XL signatures take priority. For an ISO base media file with an initial `ftyp` box, the major and compatible brands determine the family. `avif` or `avis` takes priority. A HEIC major brand gives the HEIC label. Generic `mif1` or `msf1` and compatible-only HEIC brands give the HEIF label.
- The image library recognizes the other raster signatures. When it cannot identify a format, the XML probe looks for a first element with local name `svg` within the first 64 KiB. Declarations, processing instructions, comments, document types and whitespace may precede it. A nested SVG inside another root does not qualify.
- The viewer operates on 8-bit RGBA frames. The common still-image path applies decoder orientation before RGBA conversion. The EXIF fallback handles a retained `Exif\0\0` prefix. AVIF applies clean-aperture cropping after RGB conversion, then counterclockwise quarter turns and mirroring. These source transforms define the baseline for user edits.
- APNG normalizes samples, including 16-bit samples, to eight bits before composing patches. A standalone default image is skipped. Source blending replaces pixels and Over blends with the canvas. Disposal keeps the result, clears the affected patch to transparent or restores the preceding canvas. A zero delay denominator means 100.
- Each requested RGBA8 canvas must have positive dimensions and fit the single-frame budget. For example, 16,384 × 8,192 pixels consume exactly 512 MiB. Delta frames count at full canvas size. Native decoder allocation checks and GPU texture limits apply separately.

## File-backed still images

The system libjpeg-turbo decoder reads JPEG through a 64 KiB buffer on the original input. The viewer checks the frame budget after reading the header and before starting decompression. It requests RGBA8 scanlines directly, converting CMYK and YCCK rows in place. The first EXIF APP1 marker supplies orientation. The viewer applies it to the completed frame before display. Progressive decoding can require additional memory for coefficients.

A missing end marker after the start of a scan is tolerated. Truncated files can produce a partial image. Input errors and fatal decoder errors fail the load. The C bridge handles libjpeg error jumps entirely within C. JPEG export continues to use the Rust `image` encoder.

HEIC and HEIF use libheif with buffered read and seek callbacks on the same open file. A primary image takes precedence. For a sequence without a top-level image, decode only the first sample of the first visual track, ignoring edit lists. The decoder applies container transformations and returns interleaved RGBA8. The viewer checks dimensions before decoding and again when copying the rows, and converts premultiplied alpha to straight alpha. The single-frame pixel budget also applies to libheif's image size limit.

PNG, BMP, TIFF and WebP use buffered reads and can seek to the required metadata and pixel data. ICO scans the directory one entry at a time and presents the chosen entry as a single-icon file. Reads stay within the selected PNG or bitmap payload, including any bitmap transparency mask. An entry extending beyond the file is an error.

The viewer releases the file after decoding a still. This avoids a separate whole-file input buffer. A codec may still read the entire file, and the viewer needs the full decoded image for display. SVG requires the complete XML document for parsing.

### SVG input and memory

After identifying the SVG root, reject regular files larger than `memory.max_svg_mib` (64 MiB by default) before reading the remainder. Reuse the probe buffer and reserve space for the known document size. For unknown lengths and files that grow during reading, stop at the first byte over the limit. The same limit applies to caller-supplied snapshots before XML parsing. File names do not affect this decision.

Pass the contiguous source buffer directly to usvg and release it after parsing, before rasterization. Keep the parsed tree for subsequent renders. The source limit is independent of the RGBA frame budget and does not bound XML parsing, tree storage or decoded embedded image memory.

### JPEG decoder selection

The system libjpeg-turbo library supports sequential input and RGBA scanlines through its libjpeg API. In a standalone comparison on a 3840 × 2160 baseline 4:2:0 image, it reduced median decode time by 17% over the previous `zune-jpeg` path. Progressive decode time was similar. The viewer still allocates the complete output frame.

| Decoder | Baseline 4:2:0 | Progressive 4:2:0 |
| --- | ---: | ---: |
| Previous `zune-jpeg` 0.5.19 | 22.99 / 35.11 | 59.97 / 60.42 |
| `zune-jpeg` 0.5.19 scanlines | 23.96 / 35.30 | 89.91 / 60.57 |
| System libjpeg-turbo 2.1.5 scanlines | 19.05 / 34.94 | 60.13 / 58.43 |

Each cell gives median milliseconds from file open through oriented RGBA8 output and median process peak RSS in MiB. The benchmark used 11 warm-cache runs on one Intel Core Ultra 7 270K Plus core, Rust 1.89.0 release builds and the lake screenshot upscaled and encoded at quality 92. Results depend on the image. The system decoder was slower than the previous implementation for the CMYK sample.

## File-backed playback

The decoder reads from the same open file throughout playback. Buffered readers have independent positions, so each pass starts at offset zero without opening the path again. GIF and APNG consume the stream sequentially. WebP indexes its chunks and seeks to individual frames. AVIF requests byte ranges through libavif. JPEG XL receives chunks until the requested keyframe is available. A decoder can still read ahead, scan an index or retain data needed for later frames. The loop cache budget does not limit these allocations.

| Event | Behavior while the animation needs the file |
| --- | --- |
| Pause | Keep the file open. An outstanding request may finish. Issue no further requests until playback advances. |
| Rename, unlink or replace the path | Continue reading the original open file, including on later passes and manual replay. |
| Modify the open file in place | Check its size and modification time around decoding. On a detected change, stop, retain the last displayed frame and report the error. Checks occur during decoding, so a paused viewer can show a previously prepared frame before detecting a change. Changes preserving both fields can go undetected. |
| Complete the loop cache | Release the file and decoder. Subsequent passes use cached pixels and delays. |
| Finish without a complete cache | Release the exhausted codec and retain the file for manual replay. |
| Switch images or exit | Retire the worker and release the file. History retains no open file. |

## Playback clock

The worker obtains the first frame and tries to obtain a second before reporting a playable animation. An empty stream fails. A single frame is a still. The first frame is available immediately and the second is the one ready frame held by the playback clock. The status bar reports animation when playback exists, including a paused animation.

| Event | Result |
| --- | --- |
| First frame presented | Start the first delay if autoplay is enabled. Otherwise hold the first frame until resumed. |
| Deadline reached with a ready frame | Consume it, request one more from the worker and update the displayed texture. |
| Deadline reached before decoding completes | Keep the displayed frame. The worker's completion requests a redraw. |
| Pause / resume | Preserve the unelapsed portion of the current interval, then schedule it from resume time. |
| Last play completes | Leave the last frame displayed. |
| Pause binding after normal completion (default Space) | Start at the first frame and reset the original play count, even if autoplay is off. A decoding failure does not enter this state. |
| Later frame fails | Stop playback, retain the last uploaded frame and show an error. |
| Reopen a cached animation | Begin again at its first frame with the configured autoplay policy. |

An unspecified or zero delay becomes **100 ms**. Positive fractional delays retain sub-millisecond precision. The rational timing conversion used for AVIF and JPEG XL rejects a zero timescale. For ordinary clock jitter the next deadline is the previous deadline plus the new frame's duration. If that would already be due, the viewer gives the new frame a full interval starting now. It does not advance through a burst of missed frames.

Internally, zero plays means infinite and a positive count includes the current pass. APNG and JPEG XL provide play counts. WebP uses its decoded loop count. GIF with a positive repeat count and AVIF with a finite repetition count add one initial play. AVIF treats unknown or infinite repetition as unlimited.

## Display panic recovery

The display endpoint keeps the path, cancellation token and event sink outside the Rust unwind boundary on the owning thread. Through the first successful Loaded notification, including SvgReady, restoration and promotion, a decoder panic produces Failed. A panic advancing or replaying an animation sends PlaybackFailed once and retires that stream. The view stops playback and retains its last uploaded frame. Cancelled jobs suppress the failure. A panic in the notification callback disarms further delivery to that callback.

Each subsequent SVG request renders the immutable tree into a fresh pixmap. An unwind sends SvgFrame with an error, clears the outstanding size in the view and preserves the previous pixels. The failed size stays suppressed until the target changes. A closed request channel leaves no outstanding redraw. Worker-level recovery still releases the slot and wakes the scheduler. Speculative failures remain silent until selected. This covers unwinding Rust panics only. Process aborts and native crashes remain fatal.

## Decode cancellation

Each display decoder and speculative job has its own one-way stop flag. Retiring a display worker sets the flag and closes its request channel. The event loop collects finished workers without blocking on running ones. At process exit the viewer drops the plan, cancels outstanding jobs and closes the pool mailboxes to wake idle workers. Display decoders, prefetch workers and directory scans share one 500 ms deadline. The viewer detaches any read workers still blocked at that point. Saving has no such deadline. This deadline applies only to read workers. Library decoder shutdown continues to join its worker. Cancellation suppresses further image and error notifications. Source IDs protect against notifications already in transit.

The viewer opens inputs with `O_NONBLOCK` so opening a named pipe does not wait for a writer. FIFO reads poll for data or hangup in 25 ms intervals, checking cancellation between waits. When launched with a FIFO, the viewer opens a window that can be closed while waiting for input. A late writer can still supply the image. Closing the writer ends the stream.

File probes, SVG document reads and raster file cursors check the flag before reads of up to 64 KiB. JPEG also checks before allocating the frame and during libjpeg progress callbacks, including progressive input passes and output scanlines. A cancelled decode never supplies a partial frame. Cancellation is cooperative. An outstanding system call, a codec working on buffered data without callbacks, SVG parsing or rasterization can continue until control returns to a checkpoint.

The viewer creates image-decode workers on demand. With N configured neighbors (clamped to four, zero with caching disabled), normal capacity is max(2, N + 1). A single spare can serve display while cancellation drains. Closing threads count until termination. The event loop retains only the latest blocked destination and retries on completion. Surplus idle mailboxes close on reap.

## Prefetch and history

Two separate budgets govern reuse. Neither is a limit on total process memory. The currently displayed image, in-flight work, codec allocations, GPU textures and the parsed SVG tree can incur additional costs.

**Image cache.** The viewer shares `image_cache_mib` between previously displayed snapshots and speculative decodes. Setting it to zero disables both. With the default counts, the order from image 5 in a sufficiently large folder is **6, 4, 7**.

1. Generate at most four unique neighbors, alternating Next and Previous by distance. Honor wrapping, stop a direction at a boundary or duplicate, and exclude the current image. History has no count limit.
2. Run one speculative read at a time. Idle workers sleep on their mailbox. Reading can become displaying immediately through a per-job handoff. Completion publishes under the same lock, so selection can also claim a result before the UI consumes its notice. Job IDs reject stale completions. Revalidate stamps on the owning worker, including failures. Reload changed or missing inputs and suppress unselected errors.
3. Stills and SVG publish portable snapshots and relinquish the worker. Animated streams park after frame two on a condition variable. A lease carries control and cost. The codec and open cursor stay local from construction to destruction. Promotion transfers cancellation authority to the display handle, starts playback on display and continues at frame three on demand. No stream crosses a channel.
4. A new plan cancels obsolete reads. Dropping a lease wakes the owner to release its stream. The releasing slot blocks new speculation until cleanup finishes. Display jobs have priority and may reclaim a distant lease. Each assignment gets a fresh stop flag and request channel. Pool shutdown interrupts active and parked work. An extracted snapshot can still use its portable replay data.
5. On replacement, keep history in the current directory only. Give priority to previously displayed neighbors, then speculative results in target order, then older history in recency order.

Reserve neighbor snapshots first and admit live leases in plan order. Drop distant leases before their snapshots. History stores portable snapshots only. For each live stream add file length unless already shared with replay, 4 MiB for small buffers and native overhead, and RGBA-sized canvases for working storage. GIF uses three for canvas and disposal, PNG four for patches and composition, WebP five for blending and decoded output, AVIF twelve for high-depth references and conversion, and JPEG XL eighteen for references, channels and scratch. Arithmetic saturates. Native allocations, internal parallelism and bit depth vary. These estimates guide eviction and cannot bound RSS. Promotion moves playback under the existing loop policy.

Still-image accounting uses RGBA byte length. File-backed animation history and prefetch count the first two canvases, or a complete decoded loop when available. For a memory-backed stream also count any retained encoded bytes. Restoring a portable file-backed animation without a complete loop reopens and verifies the file. The first two frames, their delays and the play count survive in the snapshot. Only a request for the next frame rebuilds the codec and advances it past those two frames. That extra work can delay the third frame. It runs on the display decoder, so a paused image incurs no codec restart until playback advances. SVG prefetch counts file length. SVG history additionally counts the retained raster, which can be reused at the same requested size.

**Animation cache.** A single play or a zero `animation_cache_mib` budget skips loop caching. For repeating animations with a known frame count, first check whether `width × height × 4 × frame count` fits. Use the whole canvas even for small patches. At 1920 × 1080, 300 frames need about 2,373 MiB, so a 512 MiB budget skips caching from the start.

APNG, WebP and AVIF supply a frame count. For GIF and JPEG XL without a complete initial index, start collecting frames without scanning ahead to count them. In both cases enforce the actual budget as each frame arrives. If any frame would exceed it, discard the partial cache and decode subsequent passes from the original input. A complete loop shares the decoded pixels with playback and history.

**Implementation references** · [Detection](../src/formats/detect.rs) · [Format dispatch](../src/formats/mod.rs) · [JPEG](../src/formats/jpeg.rs) · [JPEG C bridge](../src/formats/jpeg.c) · [ICO](../src/formats/ico.rs) · [APNG](../src/formats/apng.rs) · [AVIF](../src/formats/avif.rs) · [JPEG XL](../src/formats/jxl.rs) · [SVG](../src/formats/svg.rs) · [File input](../src/media/input.rs) · [Playback](../src/media/animation.rs) · [Decoder](../src/media/decoder.rs) · [Prefetch](../src/app/prefetch.rs) · [Worker pool](../src/media/decoder/pool.rs)
