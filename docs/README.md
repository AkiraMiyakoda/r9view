# r9view detailed specification

This specification describes **r9view 0.4.1** on Linux. It tracks the behavior of the viewer, its files and its desktop integrations since the [initial baseline](https://github.com/krmykd/r9view/tree/e9fe34c2db79e2a6c1fd2a6f9675a834ac9d48e4). The [project README](../README.md) covers building, installing and trying the application.

r9view displays one local image at a time. It can browse a single directory, play animations, inspect individual pixels and export rotated or flipped images. It keeps the original file unchanged until the user explicitly confirms an overwrite. Each invocation has its own viewer and can open one settings window.

## Find a requirement

| Chapter | Questions it answers |
| --- | --- |
| [Viewer and navigation](viewer.md) | What opens at startup? Which inputs are available? How are neighbors chosen and failures handled? |
| [Media and playback](media.md) | Which bytes and extensions are recognized? How are frames timed, cached and reused? |
| [AVIF decoder thread-safety audit](avif-thread-safety.md) | Can a live AVIF decoder move between workers? |
| [Rendering and geometry](rendering.md) | How are zoom, scrolling, transparency, filtering, orientation and SVG sizing calculated? |
| [Desktop integration and export](desktop.md) | How do copy, drag, reveal and Save As differ? When can an existing file be replaced? |
| [Settings and persistence](configuration.md) | Which settings take effect now? What are the defaults, accepted values, key names and file locations? |
| [Verification](verification.md) | Which automated checks and manual scenarios exercise these requirements? |

## State and lifetime

The distinction between a source file, its decoded pixels and the current view determines what survives a change of image or a restart.

| State | On successful image replacement | On restart |
| --- | --- | --- |
| Current path, metadata and animation | Replaced with the new source and its initial frame | Determined by the invocation |
| Rotation and flips applied by the user | Cleared, including when returning to a cached image | Cleared |
| Pan position | Recomputed for the new image, initially centered | Recomputed |
| Zoom mode | Retained, subject to SVG limits | Loaded from `view.mode` |
| Upscale and downscale filters | Both retained | Loaded from the saved defaults |
| Background and transparency checkerboard | Retained, including any live preview | Loaded from the saved defaults |
| Settings draft | Remains in the settings window | Only saved values survive |
| Shortcut assignments | Remain active | Loaded from `keymap.toml` |
| Normal size, monitor and maximized state | Belong to the viewer window | Restored according to the three window preferences |

**Example.** Open a transparent PNG, set the zoom to 200%, rotate right and change the upscale filter with **N**. Copy places the entire rotated frame on the clipboard at source resolution. A file drag offers the original PNG. Save As can write a rotated image. Moving to the next raster keeps 200% and the selected filter, but clears the rotation.

## Implementation boundaries

| Component | Responsibility |
| --- | --- |
| [Application](../src/app/mod.rs) | Owns the event loop, tracks the current and pending sources, routes window events and coordinates directory scans. |
| [Viewer](../src/window/mod.rs) and [settings window](../src/window/settings/mod.rs) | Handle input, presentation and redraw scheduling. Each window has a separate surface. They share the GPU device and queue. |
| [Formats](../src/formats/mod.rs) and [decoder](../src/media/decoder.rs) | Detect content, prepare frames and render SVG requests on workers. Source IDs distinguish current results from obsolete notifications. |
| [Renderer](../src/render/mod.rs) and [UI](../src/ui/mod.rs) | Present the image, transitions and overlays. Display effects stay separate from output pixels. |
| [Linux backend](../src/platform/linux/mod.rs) | Connects to Wayland or X11. Desktop portal operations run outside the window event loop. |
| [Configuration](../src/config/mod.rs) | Reads typed startup values. The settings editor tracks saved values and a draft separately. The active keymap can change during a session. |

The application schedules redraws for input, changes in window conditions, animation deadlines, transitions, toast fades and settings repaint requests. It also polls native popups, desktop transfers and retiring decoders when needed. On exit it drops the settings window, shuts down desktop work and decoders, saves eligible window state and waits for outstanding viewer GPU work before releasing the surface.
