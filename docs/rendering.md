# Rendering and geometry

[Specification index](README.md) · [Input behavior](viewer.md#pointer-and-keyboard-behavior) · [Output pixels](desktop.md#copy-drag-and-export)

## Coordinate systems

The renderer uses an 8-bit sRGB BGRA or RGBA surface. Window placement and gesture thresholds use logical pixels. Image size, texture size, scrolling and final drawing use physical pixels in the window buffer. A desktop compositor can rescale that buffer, particularly at fractional display scales.

| Term | Definition |
| --- | --- |
| Surface | Client area of the window in physical pixels. A zero width or height suspends drawing. |
| Content | Surface minus the enabled status strip. The strip height is `round(24 × device scale × font scale)`. If it would consume the whole height, the image gets the full surface. |
| Image dimensions | Width and height after source orientation and the current user transform. For SVG, use the oriented intrinsic dimensions. |
| Display size | Dimensions chosen by the zoom mode, before clipping. |
| Viewport | Content remaining after reserving any scrollbar tracks. |

## Zoom

For a positive content size `W × H` and image size `w × h`, the fit factor is `min(W / w, H / h)`.

| Mode | Calculation | Default input |
| --- | --- | --- |
| Fit to window | Scale up or down to meet the limiting edge. Round the other extent to the nearest pixel, with a minimum of one. | Ctrl+0 |
| Shrink only | Use the smaller of the fit factor and 1. | Zoom submenu |
| Actual size | Use `w × h`. One source pixel maps to one buffer pixel. | Ctrl+1 |
| Fixed preset | Multiply each extent by 2 through 9. | Ctrl+2 through Ctrl+9 |
| Incremental zoom | Move to the next 50-percentage-point boundary in the requested direction. Subsequent steps move by 50 points. | Ctrl+wheel |

Incremental zoom targets 50% through 6400%. At 100% it selects Actual size. Fit and fixed presets remain distinct even when their current dimensions coincide. From 125%, one step in gives 150% and one step out gives 100%. When fit lies outside the incremental range, a step cannot move the image in the opposite direction. Manual magnifications other than the fixed presets cannot be saved as startup modes.

**Worked example.** With 800 × 600 content and a 640 × 480 image, Fit gives 800 × 600 at 125%, Shrink only and Actual give 640 × 480 at 100%, and 200% gives 1280 × 960 before clipping. The image at 100% still occupies 640 × 480 buffer pixels on a display with a device scale of 2.

## Scrolling

Scrollbar tracks are nominally 14 logical pixels wide or high, capped at half of the corresponding content dimension. The viewer checks overflow twice because adding one track may require the other. Hiding scrollbars leaves panning enabled.

For each axis, a fitting image starts at `floor((viewport extent − display extent) / 2)`. An overflowing image starts at the negative rounded scroll offset. The offset is clamped between zero and the overflow. Newly overflowing axes start centered. Ordinary resizing preserves the prior fraction of the scroll range while overflow continues.

Wheel zoom keeps the image point under the cursor stationary where the new scroll limits allow. Zoom without an image pointer uses the center of the visible region. A track click moves one viewport length. Thumb dragging maps available thumb travel to the entire scroll range.

## Raster filters and compositing

The viewer compares rounded display dimensions with oriented source dimensions. Equal sizes bypass resampling. Growth on either axis activates the upscale filter. Otherwise a reduction activates the downscale filter. **N** cycles the active filter in the order below and wraps. It has no effect at equal size or on SVG. Both directions default to Lanczos3.

| Setting | Sampling rule |
| --- | --- |
| `nearest` | Map output pixel centers to the closest source texel. Exact ties choose the right or bottom texel. |
| `bilinear` | Interpolate four neighbors. An opaque still can use the hardware linear sampler. Transparent images and animations use explicit premultiplied interpolation. |
| `area` | Weight each contributing source pixel by its overlap with the output pixel footprint. |
| `catmull_rom` | Bicubic Catmull–Rom kernel with B = 0 and C = 1/2. |
| `mitchell` | Bicubic Mitchell–Netravali kernel with B = C = 1/3. |
| `lanczos3` | Windowed sinc kernel with radius 3. |

Area, both bicubic filters and Lanczos3 use separable horizontal and vertical passes with a linear, premultiplied RGBA16F intermediate. The cubic and Lanczos kernels widen for reduction, clamp samples at image edges and normalize their weights. The horizontal pass only needs columns that can reach the surface. Clipping preserves sampling coordinates relative to the full image. A new animation frame invalidates cached rows.

RGB samples are converted from sRGB to linear light for filtering. Alpha is premultiplied before interpolation. After filtering, clamp alpha to [0, 1] and each premultiplied color channel to [0, alpha]. Composite each channel as `foreground + background × (1 − alpha)` before sRGB output. For example, an equal-area mix of opaque black and white encodes to approximately 188 on the 8-bit scale.

The margin always uses the configured background. Within the image, a checkerboard starts with `color1` in the upper-left tile and alternates with `color2`. Tile size is in displayed physical pixels, anchored to the image origin. Disabling it uses the solid background. An empty viewer always shows the solid background without changing the preference for the first image.

## SVG rasterization

The worker parses the document and reports its intrinsic dimensions. The viewer computes the requested canvas from the current content and zoom. The worker renders that size directly. The resulting texture is displayed at 1:1 without a raster resampling filter. Rotation can swap the axes of the requested canvas.

- At startup, a fixed scale that exceeds the GPU's maximum 2D texture dimension or the configured RGBA8 frame budget falls back to Fit. During navigation it falls back to the last chosen fit mode, including Shrink only.
- For example, at 900% a 2000 × 2000 SVG would need an 18,000 × 18,000 raster. With the default 512 MiB frame budget and 800 × 600 content, startup instead requests 600 × 600 and uses Fit.
- An interactive fixed zoom beyond either limit is rejected with a notification. A fallback raster must itself pass allocation and upload checks.
- Only one rerasterization request is outstanding at a time. While it runs, the viewer retains the last complete raster. Completion triggers a check of the latest size. The viewer suppresses repeated requests for a failed target until conditions change.

## Edits and transitions

Rotate left and right apply quarter turns. Horizontal and vertical flips mirror the currently displayed axes. Operations compose in order into one of eight orthogonal orientations. The user orientation takes effect immediately for copy and export. Four identical quarter turns or two identical flips restore the prior orientation. Reset removes all user transforms and leaves source orientation intact.

An orientation change resets scrolling. The presentation interpolates the image rectangle and rotation or flip using smoothstep easing and linear sampling. A zero transform duration skips motion. Repeated edits speed up the pending sequence. A fifth pending step discards the earlier visual backlog while retaining the committed orientation. A change in content size or zoom cancels the interpolation.

A successful replacement can transition from a snapshot of the previous image and margins, excluding UI. The first image in an empty window has no outgoing image. The default **Slide and fade** moves by one eighth of the surface width, with Next entering from the right and Previous from the left. Offsets round to whole pixels. Opening without a navigation direction only fades. **Fade** has no displacement. **None** or zero duration disables the transition. A surface resize discards the snapshot.

An accepted Previous or Next move is rapid if it comes from keyboard auto-repeat or follows another accepted move by less than 250 ms. This interval is independent of the configured transition duration. On a rapid move, finish the current transition immediately and display the next image without a slide or fade once ready. The decision persists across slow decodes and retries. A fresh move after a pause of at least 250 ms uses the configured transition again. Other interruptions start from the current composite.

**Implementation references** · [Zoom and scale](../src/render/view.rs) · [Scroll layout](../src/ui/scroll.rs) · [Window and SVG handling](../src/window/mod.rs) · [Renderer](../src/render/mod.rs) · [Pixel shader](../src/render/pixel.wgsl) · [Filters](../src/render/resample.wgsl) · [Orientation](../src/render/transform.rs) · [Motion](../src/render/motion.rs)
