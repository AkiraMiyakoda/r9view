# Desktop integration and export

[Specification index](README.md) · [Viewer controls](viewer.md) · [Settings and persistence](configuration.md)

## Copy, drag and export

The visible viewport can show a cropped, scaled or moving image. The three output operations use different data.

| Operation | Raster or animation | SVG | User rotation and flips |
| --- | --- | --- | --- |
| Copy | Full decoded image or current animation canvas | Most recently completed display raster at its rendered size | Applied |
| Drag to another application | Original file URI | Original SVG file URI | Unchanged source file |
| Save As | Full decoded image or a single current animation frame | New raster at intrinsic size | Applied |

Copy and Save As capture the frame and committed orientation when invoked. Neither includes scrollbars, the status strip, a transition snapshot, checkerboard tiles or other viewer UI. Copy retains transparency. Only one clipboard conversion is prepared at a time. Repeated requests while the worker is busy do not queue additional copies.

**Show in Folder** passes the current file to the desktop portal's OpenDirectory request so the file manager can select it. Selection behavior depends on the file manager. Cancelling the request is harmless.

## File chooser and local paths

The portal Open dialog is modal and requests one file. Its initial directory is the absolute parent of the current source when viewing an image. An empty viewer starts in the folder of the last file selected in the Open dialog, even after a restart. If that folder is unknown or no longer available, it uses the process working directory. The Images filter includes lowercase and uppercase patterns for the [recognized suffixes](media.md#format-selection). All files permits direct opening of other names. An empty selection or cancellation leaves the viewer unchanged.

Portal selections and Wayland drops use local file URIs. The parser accepts absolute forms such as `file:///tmp/a%20b.png`, `file:/tmp/a.png` and `file://localhost/tmp/a.png`. It percent-decodes Unix path bytes, rejects decoded NUL bytes and requires literal question marks and number signs in filenames to be escaped. Remote hosts and relative paths are rejected. An outgoing file drag offers an absolute, percent-encoded URI with a CRLF terminator.

## Save As

Saving is available only while the effective user orientation differs from identity. The dialog opens in the source directory. Saving does not switch the current source to the exported file, clear the user's transform or update the original image automatically.

| Output | Recognized extension | Encoding and alpha |
| --- | --- | --- |
| PNG | `.png` | Lossless RGBA8 with transparency. |
| WebP | `.webp` | Lossless RGBA8 with transparency. |
| JPEG | `.jpg`, `.jpeg` | RGB8, quality 95. Composite transparent pixels in linear light over the last saved background. |

JPEG input defaults to JPEG, WebP input to WebP and all other input formats to PNG. Original EXIF and ICC metadata are omitted. For JPEG the background is captured when Save As starts. An applied background is used even while the settings window remains open. An unsaved preview is excluded. Exporting an SVG can fail if its intrinsic raster exceeds the frame budget even when a smaller preview fits.

### Name and format selection

1. Propose `<stem>-edited.<extension>`. For a collision, try `-edited (1)`, `-edited (2)` and so on. An existing edited suffix advances the numbering. Even a dangling link occupies a name.
2. With **By extension**, use the typed suffix, ignoring ASCII case. With no suffix use the default format and append its extension. An unknown suffix in this mode is an error.
3. An explicit format choice takes precedence over the suffix. If the suggested filename is unchanged and the format changes, compute a fresh unused suggestion for the selected format. Otherwise keep the entered stem and correct an absent or incompatible extension. A matching `.jpeg` extension is preserved.

For example, exporting `lake.png` suggests `lake-edited.png`. If the user changes the format to JPEG and `lake-edited.jpg` already exists, the unchanged suggestion becomes `lake-edited (1).jpg`. A custom name of `cover.png` with explicit JPEG becomes `cover.jpg` and follows the overwrite rules below.

### Destination and overwrite behavior

- Inspect the destination directory entry. Only an absent entry or a regular file qualifies. A symlink, directory or other special entry is rejected.
- For an existing file, record its device, inode, length and change timestamp. Request explicit overwrite confirmation for the same path. Cancellation stops the operation. Choosing a different path at confirmation produces an error.
- Encode into a temporary file in the destination directory, flush it and synchronize its contents. For a new name, install without replacing any entry that appeared meanwhile. For an overwrite, recheck the file type and recorded identity, preserve permissions and replace the file. A detected change aborts the save.
- On success, display the saved filename and rescan the current source directory. On error, report the failure and keep the current view.

## Backend differences

| Feature | Wayland | X11 / XWayland |
| --- | --- | --- |
| Window placement | The compositor controls placement. | The viewer can request centering on a remembered monitor. |
| File drop | A separate event queue on the shared display reads `text/uri-list`. Use the first nonempty, noncomment line. | The window system delivers dropped paths through winit. |
| Outgoing drag | Offer a copy through the data device using the initiating button serial. | Use an Xdnd file drag. Escape can cancel an active drag. |
| Clipboard | Encode PNG on a worker, publish `image/png` with an input serial and serve requests until cancellation or replacement. | Send oriented RGBA through arboard and retain the X selection owner. |
| Context menu | Native popup surfaces where available. | Separate override-redirect popup windows where available. |

If native popup creation fails, the viewer renders the menu inside the image window. Portal failures are reported for the affected operation. The viewer can still open files from the command line without a file chooser. Clipboard contents after process exit depend on the desktop's clipboard management.

## Appearance and language

The viewer embeds [English](../i18n/en/r9view.ftl) and [Japanese](../i18n/ja/r9view.ftl) Fluent catalogs. Automatic language selection uses desktop preferences at startup with English fallback. Portal buttons and system diagnostics may use their own language.

With automatic theme selection, the portal's dark preference selects dark. Light and no preference select light. A configured theme overrides desktop changes. The viewer and the settings window share the resolved theme.

An unspecified font family or size follows desktop updates. The portal reader tries the KDE font description before the GNOME font and text scale. The fallback is sans-serif at 14 logical pixels. Explicit point sizes convert at 96 logical pixels per inch. The UI font scale is the resulting logical pixel size divided by 14, clamped to 0.6 through 3. Fontconfig resolves regular and bold faces with fallback coverage for the shipped catalogs. UI font size affects menus and status layout independently of actual-size image pixels.

**Implementation references** · [Chooser](../src/platform/linux/portal/chooser.rs) · [Save dialog](../src/platform/linux/portal/save.rs) · [Encoding and destination checks](../src/media/save.rs) · [URI handling](../src/platform/linux/uri.rs) · [Wayland](../src/platform/linux/wayland/mod.rs) · [X11](../src/platform/linux/x11/mod.rs) · [Desktop settings](../src/platform/linux/portal/mod.rs) · [Fonts](../src/ui/fonts.rs)
