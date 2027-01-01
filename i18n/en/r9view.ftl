## Context menu. Keyboard shortcuts are displayed separately.

menu-file = File
menu-open = Open
menu-copy = Copy
menu-show-in-folder = Show in Folder
menu-navigation = Previous / Next
menu-edit = Edit
menu-reset = Reset
menu-view = View
menu-actual = Actual size
menu-fit = Fit to window
menu-fit-both = Enlarge or shrink
menu-fit-shrink = Shrink only
menu-rotate = Rotate
menu-flip = Flip
menu-zoom = Zoom
menu-upscale-filter = Upscale filter
menu-downscale-filter = Downscale filter
menu-settings = Settings
menu-general = General…
menu-key-bindings = Key Bindings…

## File chooser

chooser-title = Open file
chooser-images = Images
chooser-all = All files
chooser-local = Select a local file.

## Status bar

status-drop = Drop an image or folder here
status-open = Press { $shortcut } to open an image, or drop an image or folder here
# $format is the detected format name, e.g. GIF or JPEG XL.
status-animated = { $format } (Animated)
# $label includes the format and any animation marker.
# $extension is the actual file extension without the leading dot.
status-extension = { $label } ⚠ Extension .{ $extension }

## Errors. $reason is a diagnostic from the application or the system.
## $path is a file or directory path.

copy-success = Image copied to clipboard
error-zoom-limit = Cannot zoom further because the SVG would exceed the rendering size limit
error-reveal-init = Could not initialize the desktop portal
error-reveal = Could not show the file in the file manager: { $reason }
error-copy = Could not copy image: { $reason }
error-open = Could not open image: { $reason }
error-unsupported = Unsupported format
error-chooser-init = Could not initialize the file chooser.
error-chooser = File selection failed: { $reason }
error-folder = Could not load folder: { $reason }
error-read-directory = Could not read directory { $path }: { $reason }
error-no-images = No supported images found in { $path }
error-no-readable-images = No readable images found in { $path }: { $reason }
error-playback = Animation playback stopped: { $reason }
error-drag = Could not start dragging: { $reason }
# $hint names the display backend and environment variables to check.
error-display = Could not connect to the display. Check { $hint }. { $reason }

menu-save-as = Save As…
save-title = Save As
save-format = File format
save-auto = By extension
save-confirm = Overwrite “{ $name }”?
save-overwrite = Overwrite
save-success = Saved “{ $name }”
error-save = Could not save image: { $reason }
save-extension = Use a PNG, JPEG or WebP extension
save-changed = The destination changed. Please save again.
save-not-file = Select a regular file
save-mismatch = Overwrite cancelled because the destination changed
