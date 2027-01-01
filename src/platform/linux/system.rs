// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! System services shared by the library and the viewer.
mod directories;
mod fontconfig;
mod metadata;

pub(crate) use directories::config_dir;
pub use directories::state_dir;
pub(crate) use fontconfig::resolve as resolve_fonts;
pub(crate) use metadata::Stamp;
pub(crate) use metadata::stamp;
