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
status-loading = Loading…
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
error-svg-too-large = SVG exceeds the input limit of { $limit } MiB
error-input-changed = The file changed while it was being read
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

## Settings

settings-general = General
settings-display = Display
settings-navigation = Navigation
settings-key-bindings = Key Bindings
settings-advanced = Advanced
settings-discard-unsaved-changes = Discard unsaved changes?
settings-keep-editing = Keep editing
settings-discard = Discard
settings-reset-short = Reset
settings-reset-this-page = Reset this page
settings-apply = Apply
settings-save = Save
settings-cancel = Cancel
settings-font-preview = Preview font size here. Restart after saving to apply other changes.
settings-display-preview =
    You can preview filters, background color, and the checkerboard in the viewer.
    Save and restart r9view to apply other changes.
settings-keys-hint = Select + to add a shortcut or × to remove one.
settings-restart = Restart r9view after saving to apply changes.
settings-r9view-settings = r9view Settings
settings-search-actions-or-shortcuts = Search actions or shortcuts
settings-is-assigned-to = is assigned to
settings-move-shortcut = Move shortcut
settings-press-a-key-or-turn-the-mouse-wheel = Press a key or turn the mouse wheel
settings-unsupported-key = Unsupported key
settings-cancel-binding = Cancel binding
settings-edit = Edit
settings-zoom = Zoom
settings-scrolling = Scrolling
settings-viewer = Viewer
settings-remove-shortcut = Remove shortcut
settings-add-shortcut = Add shortcut
settings-no-matching-actions = No matching actions
settings-previous-image = Previous image
settings-next-image = Next image
settings-open = Open
settings-copy = Copy
settings-save-as = Save As
settings-show-in-folder = Show in Folder
settings-pause-resume = Pause / resume / replay
settings-cycle-filter = Cycle filter
settings-quit = Quit
settings-rotate-left = Rotate left
settings-rotate-right = Rotate right
settings-flip-horizontally = Flip horizontally
settings-flip-vertically = Flip vertically
settings-reset-edits = Reset edits
settings-fit-to-window = Fit to window
settings-shrink-only = Shrink only
settings-actual-size-100 = Actual size (100%)
settings-zoom-in = Zoom in
settings-zoom-out = Zoom out
settings-scroll-left = Scroll left
settings-scroll-right = Scroll right
settings-scroll-up = Scroll up
settings-scroll-down = Scroll down
settings-system-default = System default
settings-language = Language
settings-theme = Theme
settings-light = Light
settings-dark = Dark
settings-font-family = Font family
settings-font-size = Font size
settings-custom-font-size = Custom font size
settings-single-instance = Use a single instance
settings-remember-window-settings = Remember window settings
settings-window-size = Window size
settings-monitor = Monitor
settings-maximized-state = Maximized state
settings-initial-zoom = Initial zoom
settings-zoom-fit-both = { menu-fit } ({ menu-fit-both })
settings-zoom-fit-shrink = { menu-fit } ({ menu-fit-shrink })
settings-upscale-filter = Upscale filter
settings-downscale-filter = Downscale filter
settings-background-color = Background color
settings-show-checkerboard-for-transparency = Show checkerboard for transparency
settings-color-1 = Color 1
settings-color-2 = Color 2
settings-square-size = Square size
settings-show-status-bar = Show status bar
settings-show-scrollbars = Show scrollbars
settings-autoplay-animated-images = Autoplay animated images
settings-rotate-and-flip-duration-0-to-disable = Rotate and flip duration (0 to disable)
settings-sort-by = Sort by
settings-natural-filename-order = Natural filename order
settings-date-modified = Date modified
settings-file-size = File size
settings-descending-order = Descending order
settings-wrap-around-at-the-ends-of-the-folder = Wrap around at the ends of the folder
settings-skip-unreadable-images = Skip unreadable images
settings-transition = Transition
settings-none = None
settings-fade = Fade
settings-slide-and-fade = Slide and fade
settings-duration = Duration
settings-prefetch = Prefetch
settings-prefetch-limit = Up to { $limit } images in total.
settings-previous-images = Previous images
settings-next-images = Next images
settings-memory-limits = Memory limits
settings-image-cache = Image cache
settings-animation-cache = Animation cache
settings-single-frame = Single frame
settings-svg-input = SVG file size
settings-jpeg-xl-decoder = JPEG XL decoder
settings-changed-on-disk = Settings changed on disk. Restart r9view to reload them.
