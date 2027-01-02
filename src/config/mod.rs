// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Typed startup settings shared by the event loop and decoder threads.
mod file;
pub mod keymap;

use std::sync::LazyLock;
use std::sync::OnceLock;

use toml_edit::DocumentMut;
use toml_edit::Item;
use toml_edit::Value;
use winit::window::Theme;

pub use self::file::path;
use crate::view::Filter;
use crate::view::ViewMode;

pub const MIB: usize = 1024 * 1024;
const DEFAULTS: &str = include_str!("../../assets/config.toml");
static BUILTIN: LazyLock<Config> = LazyLock::new(|| {
    let doc = DEFAULTS.parse().expect("invalid assets/config.toml");
    Config::from_defaults(&doc)
});
static SETTINGS: OnceLock<Config> = OnceLock::new();

/// Library tools use reproducible defaults unless explicitly initialized.
pub fn get() -> &'static Config {
    SETTINGS.get_or_init(Config::default)
}

pub fn init() {
    keymap::init();
    SETTINGS.get_or_init(|| {
        file::load().unwrap_or_else(|e| {
            eprintln!("r9view config: {e}");
            Config::default()
        })
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Natural,
    Modified,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    None,
    Fade,
    SlideFade,
}

trait Field: Sized {
    fn parse(value: &Value) -> Option<Self>;
    fn encode(&self) -> Option<Value>;

    // Only settings inherited from the desktop may be omitted from the template.
    fn omitted() -> Option<Self> {
        None
    }
}

macro_rules! choices {
    ($ty:ty, $($name:literal => $variant:path),+ $(,)?) => {
        impl Field for $ty {
            fn parse(value: &Value) -> Option<Self> {
                match value.as_str()? {
                    $($name => Some($variant),)+
                    _ => None,
                }
            }

            fn encode(&self) -> Option<Value> {
                Some(Value::from(match self { $($variant => $name,)+ }))
            }
        }
    };
}

// Only the fixed zoom presets from the menu can be saved as percentages.
impl Field for ViewMode {
    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "fit" => Some(Self::Fit),
            "shrink_only" => Some(Self::ShrinkOnly),
            "actual" => Some(Self::Actual),
            name => Self::from_digit((2..=9).find(|n| name == format!("{n}00%"))?),
        }
    }

    fn encode(&self) -> Option<Value> {
        match self {
            Self::Fit => Some("fit".into()),
            Self::ShrinkOnly => Some("shrink_only".into()),
            Self::Actual => Some("actual".into()),
            Self::Zoom(_) => (2..=9)
                .find(|&n| Self::from_digit(n) == Some(*self))
                .map(|n| format!("{n}00%").into()),
        }
    }
}

choices!(Filter,
    "nearest" => Filter::Nearest, "bilinear" => Filter::Bilinear, "area" => Filter::Area,
    "catmull_rom" => Filter::CatmullRom, "mitchell" => Filter::Mitchell, "lanczos3" => Filter::Lanczos3,
);
choices!(Sort, "natural" => Sort::Natural, "modified" => Sort::Modified, "size" => Sort::Size);
choices!(Transition, "none" => Transition::None, "fade" => Transition::Fade, "slide_fade" => Transition::SlideFade);

impl Field for Option<Theme> {
    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "auto" => Some(None),
            "light" => Some(Some(Theme::Light)),
            "dark" => Some(Some(Theme::Dark)),
            _ => None,
        }
    }

    fn encode(&self) -> Option<Value> {
        Some(Value::from(match self {
            None => "auto",
            Some(Theme::Light) => "light",
            Some(Theme::Dark) => "dark",
        }))
    }
}

impl Field for String {
    fn parse(value: &Value) -> Option<Self> {
        Some(value.as_str()?.to_owned())
    }

    fn encode(&self) -> Option<Value> {
        Some(self.into())
    }
}

impl Field for Option<String> {
    fn omitted() -> Option<Self> {
        Some(None)
    }

    fn parse(value: &Value) -> Option<Self> {
        let name = value.as_str()?.trim();
        (!name.is_empty() && !name.contains(char::is_control)).then(|| Some(name.to_owned()))
    }

    fn encode(&self) -> Option<Value> {
        self.as_ref().map(Value::from)
    }
}

impl Field for Option<f32> {
    fn omitted() -> Option<Self> {
        Some(None)
    }

    fn parse(value: &Value) -> Option<Self> {
        let n = value.as_float().or_else(|| value.as_integer().map(|n| n as f64))?;
        (1.0..=256.0).contains(&n).then_some(Some(n as f32))
    }

    fn encode(&self) -> Option<Value> {
        self.map(|size| Value::from(f64::from(size)))
    }
}

impl Field for bool {
    fn parse(value: &Value) -> Option<Self> {
        value.as_bool()
    }

    fn encode(&self) -> Option<Value> {
        Some((*self).into())
    }
}

impl Field for usize {
    fn parse(value: &Value) -> Option<Self> {
        usize::try_from(value.as_integer()?).ok()
    }

    fn encode(&self) -> Option<Value> {
        Some((*self as i64).into())
    }
}

impl Field for [u8; 3] {
    fn parse(value: &Value) -> Option<Self> {
        let hex = value.as_str()?.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        Some([r, g, b])
    }

    fn encode(&self) -> Option<Value> {
        let [r, g, b] = self;
        Some(format!("#{r:02X}{g:02X}{b:02X}").into())
    }
}

// Apply the same types and constraints to the embedded defaults and user overrides.
macro_rules! settings {
    ($($section:ident: $group:ident { $($key:ident: $ty:ty $(, if $valid:expr)?;)+ })+) => {
        #[derive(Clone, Debug, Default, PartialEq)]
        pub struct Config {
            $(pub $section: $group,)+
        }

        $(
            #[derive(Clone, Debug, PartialEq)]
            pub struct $group {
                $(pub $key: $ty,)+
            }

            impl Default for $group {
                fn default() -> Self {
                    BUILTIN.$section.clone()
                }
            }
        )+

        impl Config {
            fn from_defaults(doc: &DocumentMut) -> Self {
                Self {
                    $($section: $group {
                        $($key: match doc.get(stringify!($section)).and_then(|t| t.get(stringify!($key))) {
                            Some(item) => item.as_value().and_then(<$ty as Field>::parse)$(.filter($valid))?,
                            None => <$ty as Field>::omitted(),
                        }.expect(concat!("Missing or invalid assets/config.toml entry: ", stringify!($section), ".", stringify!($key))),)+
                    },)+
                }
            }

            fn read(doc: &DocumentMut) -> Self {
                let mut config = Self::default();
                $(
                    if let Some(table) = doc.get(stringify!($section)) {
                        $(
                            if let Some(item) = table.get(stringify!($key)) {
                                match item.as_value().and_then(<$ty as Field>::parse)$(.filter($valid))? {
                                    Some(value) => config.$section.$key = value,
                                    None => eprintln!("Invalid config value: {}.{}", stringify!($section), stringify!($key)),
                                }
                            }
                        )+
                    }
                )+
                config
            }

            fn update(&self, doc: &mut DocumentMut) -> crate::Result<()> {
                $(
                    let name = stringify!($section);
                    if !doc.contains_key(name) {
                        doc[name] = Item::Table(toml_edit::Table::new());
                    }
                    let table = doc[name].as_table_like_mut().ok_or_else(|| format!("Expected table [{name}]"))?;
                    $(file::set(table, stringify!($key), self.$section.$key.encode());)+
                )+
                Ok(())
            }
        }
    };
}

fn fits_mib(n: &usize) -> bool {
    n.checked_mul(MIB).is_some()
}

settings! {
    general: General {
        language: String, if |s| s == "auto" || crate::i18n::supported(s);
        theme: Option<Theme>;
        font_family: Option<String>;
        font_size: Option<f32>;
    }
    window: Window {
        single_instance: bool;
        remember_size: bool;
        remember_monitor: bool;
        remember_maximized: bool;
    }
    view: View {
        mode: ViewMode;
        upscale_filter: Filter;
        downscale_filter: Filter;
        background_color: [u8; 3];
        show_status_bar: bool;
        show_scrollbars: bool;
        autoplay: bool;
        transform_ms: usize;
    }
    checkerboard: Checkerboard {
        enabled: bool;
        color1: [u8; 3];
        color2: [u8; 3];
        size: usize, if |n| (1..=i32::MAX as usize).contains(n);
    }
    navigation: Navigation {
        sort: Sort;
        descending: bool;
        wrap: bool;
        transition: Transition;
        transition_ms: usize;
        skip_errors: bool;
    }
    prefetch: Prefetch {
        previous: usize;
        next: usize;
    }
    memory: Memory {
        image_cache_mib: usize, if fits_mib;
        animation_cache_mib: usize, if fits_mib;
        max_frame_mib: usize, if |n| *n > 0 && fits_mib(n);
        jxl_decoder_mib: usize, if |n| *n > 0 && fits_mib(n);
        max_svg_mib: usize, if |n| *n > 0 && fits_mib(n);
    }
}

/// Maximum number of speculative neighbors, shared by both directions.
pub const PREFETCH_LIMIT: usize = 4;

impl Prefetch {
    /// Keep raw file values for external edit detection. The editor shows
    /// the alternating plan for an unconstrained directory, Next first.
    pub fn for_editor(&self) -> Self {
        let next = self.next.min(PREFETCH_LIMIT - self.previous.min(PREFETCH_LIMIT / 2));
        let previous = self.previous.min(PREFETCH_LIMIT - next);
        Self { previous, next }
    }
}

pub fn image_cache_limit() -> usize {
    get().memory.image_cache_mib * MIB
}

#[cfg(test)]
mod zoom_tests {
    use super::*;

    #[test]
    fn initial_zoom_round_trips_every_menu_item() {
        for (mode, _) in crate::menu::zoom_options() {
            assert_eq!(ViewMode::parse(&mode.encode().unwrap()), Some(mode));
        }

        assert_eq!(ViewMode::parse(&Value::from("250%")), None);
    }
}
