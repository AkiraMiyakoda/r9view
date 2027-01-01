// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

pub mod config;
pub mod formats;
pub mod i18n;
mod media;
pub mod render;
#[cfg(target_os = "linux")]
#[path = "platform/linux/system.rs"]
pub mod system;
mod ui;

pub use media::animation;
pub use media::decode_with_info;
pub use media::decoder;
pub use media::load;
pub use media::load_media;
pub use media::load_with_info;
pub use media::save;
pub use render::compare::Difference;
pub use render::compare::Report;
pub use render::compare::compare;
pub use render::view;
pub use render::view::origin;
pub use ui::fonts;
pub use ui::menu;
pub use ui::scroll;
pub use ui::status;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
