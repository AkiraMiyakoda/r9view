# Settings and persistence

[Specification index](README.md) · [Default configuration](../assets/config.toml) · [Default keymap](../assets/keymap.toml)

## Editing settings

Right-click the viewer and choose **General…** or **Key Bindings…**. The two commands open different pages of a single nonmodal settings window. Reopening it selects the requested page and retains pending edits. Its initial logical size is 720 × 520, with a minimum of 560 × 360, both multiplied by the initial UI font scale.

Click the version number below the r9view name in the sidebar to copy it to the clipboard. The compact sidebar hides both the name and version.

| Page | Values reset by **Reset this page** |
| --- | --- |
| General | Language, theme, fonts and single-instance mode and window restoration preferences |
| Display | Initial zoom, filters, background, checkerboard, status, scrollbars, autoplay and transform duration |
| Navigation | Sort, direction, wrapping, error skipping and transition settings |
| Key Bindings | All actions and shortcuts |
| Advanced | Prefetch distances and memory limits |

The draft starts from the last saved settings. Switching pages retains the draft. Reset uses the built-in defaults for the current page and leaves the rest of the draft intact. It is available when the page differs from its built-in values, including a previously saved customization.

| Control | Effect |
| --- | --- |
| Apply | Save changes across all pages and keep the window open. Disabled when the draft matches the saved values. |
| Save | Save changes across all pages and close on success. |
| Cancel | Close immediately and discard edits made since opening or the last successful Apply. |
| Window close | Close a clean editor. For pending changes, offer **Keep editing** or **Discard**. |
| Failed save | Show the error and leave the draft open. The last successful save remains the editor's baseline. |

### When changes take effect

| Change | While editing | After successful Apply or Save |
| --- | --- | --- |
| Filters, background, checkerboard | Preview in the viewer. The settings page also shows a checker sample. | Keep the preview and persist the defaults. JPEG export uses the saved background. |
| UI font size | Preview in the settings window only. | Restart to apply to the viewer. |
| Key bindings | Edit a private copy. | Replace the active map immediately, including shortcut labels and the empty-window hint. |
| Other settings | Retain the running behavior. | Restart to load them. |
| Changes made in an external editor | No automatic reload. | Restart to read the files. |

**Session filters.** The viewer menu and **N** affect the running session. The editor shows the saved defaults. Previewing one direction leaves the other direction alone. Cancel restores the session's choices, including a filter selected in the viewer while the editor was open. Saving an unrelated preference does not copy session-only choices to disk.

## File locations

| File | XDG location | Fallback |
| --- | --- | --- |
| Preferences | `$XDG_CONFIG_HOME/r9view/config.toml` | `~/.config/r9view/config.toml` |
| Shortcuts | `$XDG_CONFIG_HOME/r9view/keymap.toml` | `~/.config/r9view/keymap.toml` |
| Viewer geometry and Open dialog folder | `$XDG_STATE_HOME/r9view/window.toml` | `~/.local/state/r9view/window.toml` |

An XDG directory must be absolute. An empty, missing or relative value falls back to an absolute home directory. With no usable base directory the viewer uses defaults for that data and cannot persist it there.

## Configuration reference

Keys below use TOML dotted notation to identify their section. For example, `view.mode` is the key `mode` under `[view]`. Strings use the exact spellings shown. Colors are hexadecimal sRGB strings with a leading `#` and six digits. Counts and durations are nonnegative TOML integers that fit the platform's `usize`. A MiB is 1,048,576 bytes. Memory values must also fit after multiplication by that factor.

### General and window

| Key | Default | Accepted values and meaning |
| --- | --- | --- |
| `general.language` | `"auto"` | Desktop language or an embedded locale, currently `"en"` and `"ja"`. |
| `general.theme` | `"auto"` | Desktop preference, `"light"` or `"dark"`. |
| `general.font_family` | Omitted | A nonempty trimmed family name without control characters. Omit to inherit the system family. |
| `general.font_size` | Omitted | Integer or float from 1 to 256 pt. Omit to inherit size. Enabling custom size starts at 11 pt when unset. |
| `window.remember_size` | `true` | Restore normal client dimensions. |
| `window.remember_monitor` | `true` | Remember the monitor name. |
| `window.single_instance` | `false` | Reuse one viewer on the session bus for subsequent launches. See [invocation](viewer.md#invocation). |
| `window.remember_maximized` | `true` | Restore the maximized flag. |

### Display

| Key | Default | Accepted values and meaning |
| --- | --- | --- |
| `view.mode` | `"fit"` | `"fit"`, `"shrink_only"`, `"actual"` or `"200%"` through `"900%"` in 100-point steps. Use `"actual"` for 100%. |
| `view.upscale_filter` | `"lanczos3"` | Filter for enlargement. |
| `view.downscale_filter` | `"lanczos3"` | Filter for reduction. |
| `view.background_color` | `"#000000"` | Margins, empty window, transparency without a checkerboard and JPEG flattening. |
| `view.show_status_bar` | `true` | Reserve and display the status strip. |
| `view.show_scrollbars` | `true` | Reserve tracks on overflowing axes. |
| `view.autoplay` | `true` | Start animations on first presentation. |
| `view.transform_ms` | `250` | Rotation and flip duration in milliseconds. Zero disables motion. |
| `checkerboard.enabled` | `true` | Composite transparent regions over alternating tiles. |
| `checkerboard.color1` | `"#C0C0C0"` | Upper-left tile color. |
| `checkerboard.color2` | `"#808080"` | Adjacent tile color. |
| `checkerboard.size` | `16` | Tile edge in physical pixels, 1 through 2,147,483,647. |

Both [filter settings](rendering.md#raster-filters-and-compositing) accept `"nearest"`, `"bilinear"`, `"area"`, `"catmull_rom"`, `"mitchell"` and `"lanczos3"`.

### Navigation

| Key | Default | Accepted values and meaning |
| --- | --- | --- |
| `navigation.sort` | `"natural"` | `"natural"`, `"modified"` or `"size"`. See [directory ordering](viewer.md#directory-snapshot). |
| `navigation.descending` | `false` | Reverse the sort order. |
| `navigation.wrap` | `false` | Wrap between the first and last entries in the same folder. |
| `navigation.transition` | `"slide_fade"` | `"none"`, `"fade"` or `"slide_fade"`. |
| `navigation.transition_ms` | `250` | Transition time in milliseconds. Zero disables it. The control is disabled for `"none"`. |
| `navigation.skip_errors` | `true` | Try other candidates when opening a directory or navigating through unreadable files. |

### Prefetch and memory

| Key | Default | Accepted values and meaning |
| --- | --- | --- |
| `prefetch.previous` | `1` | 0–4 preceding candidates. Zero disables this direction. |
| `prefetch.next` | `2` | 0–4 following candidates. Zero disables this direction. |
| `memory.image_cache_mib` | `512` | Shared neighbor and history budget including retained animation streams. Under pressure the viewer releases codecs before discarding neighbor pixels. Zero disables both. |
| `memory.animation_cache_mib` | `512` | Decoded loop budget. Zero forces streaming. |
| `memory.max_frame_mib` | `512` | Maximum RGBA8 canvas size, at least 1 MiB. |
| `memory.jxl_decoder_mib` | `1024` | JPEG XL decoder allocation tracker limit, at least 1 MiB. |
| `memory.max_svg_mib` | `64` | Maximum SVG source size including embedded data, at least 1 MiB. Documents exactly at the limit are accepted. |

The viewer plans at most **four neighbors in total**. It tries the next image first, then the previous one, alternating until the plan is full or neither direction can continue. In Advanced, lowering one count makes room for the other. Set both counts to zero to disable speculative decoding while keeping history. Restart to apply changes.

Larger values from older files are accepted. Each direction can contribute up to four candidates. For example, with both counts at 4 the viewer normally plans two in each direction, but at the first image without wrapping it can plan four ahead. The editor shows the split for an unrestricted folder. Opening the settings window leaves the original values intact. Editing either count saves the displayed pair on Apply or Save.

See [prefetch and history](media.md#prefetch-and-history) for accounting and eviction order.

## Shortcut reference

Each top-level action in `keymap.toml` takes an array of strings. A supplied array replaces that action's defaults. An empty array unbinds it. Omitted actions retain their defaults. The first binding is the primary label where the interface displays a shortcut.

| Action | Default array | Effect |
| --- | --- | --- |
| `previous_image` | `["ArrowLeft", "WheelUp"]` | Previous image |
| `next_image` | `["ArrowRight", "WheelDown"]` | Next image |
| `open` | `["Ctrl+O"]` | Open a local file |
| `copy` | `["Ctrl+C"]` | Copy the oriented frame |
| `save_as` | `["Ctrl+Shift+S"]` | Save an edited image |
| `show_in_folder` | `["Ctrl+Shift+O"]` | Reveal the current file |
| `toggle_pause` | `["Space"]` | Pause, resume or replay a finished animation |
| `cycle_filter` | `["N"]` | Cycle the active filter |
| `exit` | `["Escape"]` | Dismiss a toast or exit |
| `rotate_left` | `[]` | Rotate 90° left |
| `rotate_right` | `[]` | Rotate 90° right |
| `flip_horizontal` | `[]` | Mirror left and right |
| `flip_vertical` | `[]` | Mirror top and bottom |
| `reset_edits` | `[]` | Clear the user orientation |
| `zoom_in` | `["Ctrl+WheelUp"]` | Zoom in one step |
| `zoom_out` | `["Ctrl+WheelDown"]` | Zoom out one step |
| `fit` | `["Ctrl+0"]` | Fit to the window |
| `shrink_only` | `[]` | Fit without enlargement |
| `zoom_100` | `["Ctrl+1"]` | Select 100% |
| `zoom_200` | `["Ctrl+2"]` | Select 200% |
| `zoom_300` | `["Ctrl+3"]` | Select 300% |
| `zoom_400` | `["Ctrl+4"]` | Select 400% |
| `zoom_500` | `["Ctrl+5"]` | Select 500% |
| `zoom_600` | `["Ctrl+6"]` | Select 600% |
| `zoom_700` | `["Ctrl+7"]` | Select 700% |
| `zoom_800` | `["Ctrl+8"]` | Select 800% |
| `zoom_900` | `["Ctrl+9"]` | Select 900% |
| `scroll_left` | `["Shift+WheelUp"]` | Scroll left |
| `scroll_right` | `["Shift+WheelDown"]` | Scroll right |
| `scroll_up` | `[]` | Scroll up |
| `scroll_down` | `[]` | Scroll down |

### Binding syntax

A binding is zero or more modifiers followed by one physical key or wheel direction, joined with `+`. Modifiers are `Ctrl` (or `Control`), `Shift`, `Alt` and `Super`. Modifier order is immaterial. Repeated modifiers are invalid. The modifier set must match exactly. Input tokens ignore ASCII case and surrounding whitespace.

| Input family | Names |
| --- | --- |
| Letters and digits | `A`–`Z` or `KeyA`–`KeyZ`, `0`–`9` or `Digit0`–`Digit9` |
| Arrows | `ArrowLeft`, `ArrowRight`, `ArrowUp`, `ArrowDown`. Short names such as `Left` and symbols such as `←` are aliases. |
| Editing and navigation | `Escape` or `Esc`, `Enter`, `Tab`, `Space`, `Backspace`, `PageUp`, `PageDown`, `Home`, `End`, `Insert`, `Delete` |
| Punctuation | `Minus`, `Equal`, `Comma`, `Period`, `Slash`, `Backslash`, `BracketLeft`, `BracketRight`, `Backquote`, `Quote`, `Semicolon` |
| Numeric keypad | `Numpad0`–`Numpad9`, `NumpadAdd`, `NumpadSubtract`, `NumpadMultiply`, `NumpadDivide`, `NumpadEnter` |
| Function keys | `F1`–`F24` |
| Wheel | `WheelUp`, `WheelDown` |

A physical combination can appear only once, including equivalent aliases. Unknown actions, invalid keys, duplicate combinations and wrong value types invalidate the entire map. For example, moving Ctrl+O to another action requires removing it from Open, even when Open would otherwise inherit its default.

```toml
open = ["Alt+O"]
show_in_folder = ["Ctrl+O", "Ctrl+Shift+O"]
previous_image = ["ArrowLeft", "PageUp", "WheelUp"]
next_image = ["ArrowRight", "PageDown", "WheelDown"]
```

In **Key Bindings**, search by localized action name or displayed shortcut. Click **+** and press a key combination or turn a vertical wheel that emits line events. Modifier-only presses, repeats, releases and synthetic key events do not complete capture. Unsupported keys produce a prompt. A combination already on the same action is a no-op. If another action owns it, **Move shortcut** transfers it. Click a binding marked **×** to remove it. Cancelling capture or switching pages abandons an unfinished assignment.

## Loading and writing

**Normal startup.** Create missing files from the embedded templates. Existing documents are read without filling in missing entries on disk. Missing preferences use defaults. Invalid recognized values produce diagnostics and fall back individually. Malformed TOML or a read failure causes fallback for the affected file. An invalid keymap uses the entire built-in map for the session. A legacy `view.filter` fills missing directional filter entries in memory, and explicit directional values take priority.

**Settings window.** Only changed documents need saving. The editor rereads each affected file and checks the effective settings or bindings against the last saved state. A detected external change blocks saving and calls for a restart. Preference updates retain unrelated keys and preserve existing value decorations where possible. Edited shortcut arrays are replaced, and missing actions are filled in.

The writer follows existing configuration symlinks to regular files and refuses dangling links. It stages synchronized temporary files in each destination directory, retaining existing permissions. New files are installed without overwriting an entry that appeared meanwhile. If both documents change, the application prepares both and a backup of any previous configuration before replacing either file. If the second replacement fails, it attempts to restore the first file or remove the newly created one. It reports a failed rollback, including when a subsequent change to the first file is detected. The two replacements are separate filesystem operations and cannot guarantee recovery from a process crash between them.

**Command-line completion.** `r9view --write-config` processes preferences first, then shortcuts. It writes missing defaults and can normalize invalid preference values. It refuses to overwrite a malformed document or invalid keymap. A failure in the second file can leave the first file updated. On success it prints the two paths in processing order.

## Window state

`window.toml` is a separate flat document. A representative saved state is shown below.

```toml
width = 800.0
height = 624.0
monitor = "DP-1"
maximized = false
open_directory = "/home/alex/Pictures"
```

The default normal client size is 800 × 624 logical pixels with the status bar enabled and 800 × 600 without it. Width and height must be supplied together and each be between 1 and 65,535. An unusable state file falls back to defaults. The viewer limits restored size to available monitor bounds when known. It can request centering on a matching monitor under X11. Exact coordinates are not stored.

A zero-sized window does not overwrite the last normal dimensions. Maximization records the flag while preserving the normal size. Shutdown saves enabled geometry fields and the last Open dialog directory independently. Only the parent directory is stored, as an absolute UTF-8 path. Cancelling the dialog, opening files outside it, and using Save As leave this entry unchanged.

**Implementation references** · [Schema](../src/config/mod.rs) · [Persistence](../src/config/file.rs) · [Keymap](../src/config/keymap.rs) · [Settings window](../src/window/settings/mod.rs) · [Shortcut capture](../src/window/settings/keys.rs) · [Window state](../src/window/state.rs)
