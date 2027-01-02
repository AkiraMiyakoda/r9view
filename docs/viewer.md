# Viewer and navigation

[Specification index](README.md) · [Shortcut reference](configuration.md#shortcut-reference) · [Desktop operations](desktop.md)

## Invocation

```text
r9view [--wayland | --x11] [--new-window] [PATH]
r9view --write-config
r9view --help
r9view --version
```

The command accepts at most one file or directory. Use `--` before a path beginning with a dash. The desktop launcher uses `r9view %f`. The default backend selection prefers native Wayland when available and otherwise uses X11. The two explicit backend flags are mutually exclusive. X11 can run through XWayland.

After upgrading from 0.4.0 or 0.4.1, close any older viewer windows and restart r9view. Those versions use a different D-Bus name and cannot receive requests from newer versions.

By default each launch opens an independent window. With `window.single_instance = true`, the first participating viewer owns `io.github.krmykd.r9view` on the D-Bus session bus. Later launches request activation and optionally send a file or directory to that viewer. Focus depends on the desktop. During loading, file selection or saving, only the latest pending path is retained. An activation without a path leaves it intact. A failed replacement leaves the current image visible.

Use `--new-window` to bypass registration and forwarding. Existing processes keep their startup setting. If the session bus or forwarding is unavailable, the viewer starts independently. The table below describes independent launches.

| Invocation | Initial result |
| --- | --- |
| No path | An empty viewer titled **r9view** with a solid background and an open/drop hint when the status bar is enabled. The hint uses the first Open binding, or just the drop instruction if Open is unbound. |
| File | Decode that file by content, even if the extension is unknown. After opening, scan the containing directory in the background. |
| Directory | Scan the directory, sort the candidates and attempt the first one. An empty candidate list is an error. |
| `--write-config` | Complete the [two configuration files](configuration.md#loading-and-writing) and print their paths, one per line. This exclusive option requires no display. |
| `-h`, `--help`, `-V`, `--version` | Print help or version information and exit. |

The viewer requires a working display connection, a compatible wgpu adapter and an 8-bit sRGB surface. A failed initial open ends the invocation with an error after any eligible directory retries. An error opening a replacement leaves the last successful image on screen. The viewer accepts a close request even while the first SVG is being rasterized.

## Opening and replacing images

1. **Open** requests one local file through the desktop portal. A drop can identify a local file or a directory. Cancelling the chooser changes nothing.
2. The application keeps the current source and prepares a candidate separately. It reads and decodes on a worker. SVG adds a request for the appropriate [raster size](rendering.md#svg-rasterization).
3. A replacement becomes current only after decoding and renderer setup succeed. The window title becomes `<filename> — r9view`. Playback, scrolling and orientation start with the new source.
4. Direct file opens start a fresh scan of the containing directory. A successful directory drop installs that directory's snapshot. Previous and Next reuse the current snapshot.
5. The application updates the position, available navigation buttons and [prefetch plan](media.md#prefetch-and-history). Late results from an obsolete source cannot replace the current frame.

During Previous or Next navigation, each further move starts from the latest requested candidate. A valid move cancels the superseded decode and retains only the latest destination. At a non-wrapping boundary the pending request continues. Moving back to the displayed file keeps its current view and playback without reloading. Menu availability follows the candidate immediately. The window title stays with the displayed image. The [status bar](#status-and-notifications) follows the candidate after a short delay.

The viewer ignores additional Open, Save As, drop and outgoing file-drag requests while busy. It also ignores navigation during a chooser, save, direct replacement, directory drop or queued directory scan. If navigation needs an outstanding directory scan, it queues one direction and tries it when the scan completes. A failed scan requested for navigation produces an error notification.

## Directory snapshot

A scan covers one directory level. It accepts regular files, including links that resolve to regular files, whose final extension matches the [format list](media.md#format-selection) ignoring ASCII case. There is no separate hidden-file exclusion. Entries with unavailable file metadata are skipped. A matching extension establishes candidacy before any content check, so corrupt files can appear in the total.

| Sort setting | Ascending order |
| --- | --- |
| `natural` | Compare filenames byte by byte, folding ASCII case. Compare pairs of decimal runs by significant length and then digits after stripping leading zeros. Use the original filename as a final tie-breaker. |
| `modified` | Earlier modification times first, with unavailable times before known times. Break ties by natural filename order. |
| `size` | Smaller encoded files first. Break ties by natural filename order. |

Descending order reverses the whole comparison. Natural sorting puts `photo2.jpg` before `photo10.jpg` without requiring the number to fit a machine integer. The viewer can navigate names that are not valid UTF-8.

- **Boundaries.** With wrapping disabled, navigation stops at either end. With wrapping enabled it crosses to the opposite end. A single listed image never navigates to itself.
- **Unlisted current file.** A file opened directly with an unrecognized suffix has no listed position. Natural order uses its insertion point. In the other sort modes Next starts at the first candidate and Previous at the last.
- **Unreadable candidates.** With `skip_errors = true`, opening a directory tries later candidates without wrapping. Navigation continues in the requested direction, respecting wrapping and visiting at most the other candidates once. A direct file open never substitutes a neighbor. Disabling skipping stops on the first failure.
- **Refresh.** Navigation follows a snapshot. There is no continuous directory watcher. A successful export triggers a rescan of the current source directory. If a scan was already pending, the application discards its stale result and requests a fresh scan.

### Background scans

The viewer creates its first directory worker on the first background request. The fixed pool keeps at most two threads. An idle worker sleeps on its own standard-library channel and handles the next scan. A second thread starts only when cancellation is still draining and no idle slot is available. Both workers remain available for reuse until shutdown, independent of Desktop initialization and Tokio.

Committing a replacement cancels the old read and clears the waiting request, including when the replacement supplies a directory snapshot. A failed candidate keeps the original source and its scan. While both workers are occupied, the event loop keeps only the latest waiting request. Each assignment has a fresh stop flag. A Rust unwind during a read becomes a scan error for the current source. Cancelled results stay silent. The event loop frees the slot and reconsiders the waiting request before applying any result. A same-source refresh waits for the earlier completion, so each source has at most one assigned read at a time.

Cancellation is cooperative. The scan checks between directory entries, around metadata reads, before and after sorting, while indexing and before delivery. An operating system call blocked on storage and a sort already in progress run until control returns. Repeated saves invalidate a running result once, even after publication. A queued read picks up changes when it starts. Only the current source can refresh the neighbor plan or consume the queued navigation direction.

One independent drop resolver can run alongside both directory workers. At exit the viewer discards the waiting request, cancels assigned jobs and closes both mailboxes. Idle workers wake on disconnection. Busy workers exit after returning from their reads. All directory handles, including idle threads, share the same 500 ms deadline with display and prefetch. Reads still blocked at the deadline are detached. Saving has its own shutdown policy.

## Pointer and keyboard behavior

The [keymap](configuration.md#shortcut-reference) defines viewer shortcuts. Pointer gestures and menu traversal have their own rules.

| Input | Effect |
| --- | --- |
| Right-click | Open the context menu near the pointer. |
| Left drag on an overflowing image | Pan by the pointer displacement. |
| Middle drag on an overflowing image | Pan even when Ctrl is held. |
| Left drag when the image fits, or Ctrl+left drag | Offer the original file after moving at least six logical pixels from the press. |
| Left press on a scrollbar | Grab the thumb or page toward the click. A press in the shared corner does not start an image drag. |
| Wheel up / down | By default, go to the previous / next image. |
| Ctrl+wheel | By default, zoom around the pointer when it is over the picture. |
| Shift+wheel | By default, scroll left / right. |
| Pixel scrolling without Ctrl | Pan continuously. Shift routes motion horizontally. Pure vertical input also pans horizontally if only that axis overflows. |

Dragging starts within the visible image, excluding menu, toast and scrollbar hit regions. Losing focus cancels the gesture, releases the scrollbar and clears modifiers and accumulated wheel motion. Leaving the window cancels an image gesture. Wheel input is suppressed while the menu is open or a thumb is being dragged.

For line events, the viewer uses the vertical component, or the horizontal component when Shift is down and vertical motion is zero. Ctrl+pixel events convert 48 logical pixels to one wheel step. Fractional steps accumulate until a whole step is available. Reversing direction or changing modifiers clears the remainder. The signed direction selects `WheelUp` or `WheelDown`. Zoom and bound scroll actions use the step count, with each scroll step moving 48 logical pixels. A navigation event requests one neighbor.

## Context menu

| Group | Actions and availability |
| --- | --- |
| File | Open is always available. Copy and Show in Folder require an image. Previous and Next use independent buttons and respect availability. |
| Edit | Rotate left or right and flip horizontally or vertically require an image. Reset and Save As require a non-identity user orientation. |
| View | Zoom offers both fit modes and 100% through 900%. Upscale and Downscale have separate filter submenus. The active direction shows the cycle shortcut when bound. |
| Settings | General and Key Bindings open or focus the corresponding page of the same [settings window](configuration.md#editing-settings). |

Hovering a submenu row opens it. Up and Down cycle through available rows, skipping disabled actions. Left and Right choose between paired tools. On submenu rows Right or Enter enters the child list, Left returns to the parent, and Enter activates the selection. Menu navigation keys take precedence over viewer shortcuts. Previous, Next, rotate, flip and reset keep the menu available for repeated operations.

Escape first backs out of a submenu, then dismisses the root menu. Outside the menu the default Exit binding dismisses a visible toast before exiting. An active X11 file drag can consume the exit request to cancel the drag. Closing the main window exits the application, including any settings window. Only saved settings survive.

## Status and notifications

A typical status line is `3 / 12 | PNG | 640 × 480 px | 125.00% | Lanczos3 | 1.5 MiB`.

- Position is one-based and appears only when the filename belongs to the snapshot.
- Previous and Next keep the existing status for the first 100 ms of a pending navigation. After that the bar shows the requested position and filename, for example `27 / 49 | Loading… | img_00027.png`. Repeated moves and automatic retries update the destination without restarting the delay. A successful replacement shows the new metadata. Returning to the displayed file or exhausting retries restores its normal status. Prefetch alone never changes the bar.
- The format comes from the content. An animation marker follows when playback exists. A nonempty mismatched suffix adds a warning. A missing suffix has no warning.
- Dimensions reflect the oriented source, using intrinsic dimensions for SVG. The zoom percentage has two decimal places. The filter appears only for a scaled raster.
- Size is the encoded source length. Below 1024 bytes it uses whole bytes, then binary units with one decimal place.

Copy and save successes and recoverable errors appear as transient notifications. A new notification replaces the previous one. The five-second lifetime starts on the first drawable frame and includes 250 ms fades at both ends. Clicking the close control starts a fade from the current opacity. Startup failures and diagnostics can also appear on the terminal.

**Implementation references** · [CLI](../src/app/cli.rs) · [Folder ordering](../src/app/folder.rs) · [Event handling](../src/app/mod.rs) · [Gestures](../src/platform/drag.rs) · [Menu](../src/ui/menu.rs) · [Status](../src/ui/status.rs) · [Toasts](../src/window/toast.rs)
