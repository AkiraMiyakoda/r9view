// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::env;
use std::path::PathBuf;

fn directory(xdg: Option<PathBuf>, home: Option<PathBuf>, fallback: &str) -> Option<PathBuf> {
    xdg.filter(|p| p.is_absolute())
        .or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(fallback)))
        .map(|p| p.join("r9view"))
}

pub(crate) fn config_dir() -> Option<PathBuf> {
    directory(
        env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        env::home_dir(),
        ".config",
    )
}

pub fn state_dir() -> Option<PathBuf> {
    directory(
        env::var_os("XDG_STATE_HOME").map(PathBuf::from),
        env::home_dir(),
        ".local/state",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_xdg_directory_takes_precedence() {
        for home in [None, Some("/home/viewer".into())] {
            assert_eq!(
                directory(Some("/custom".into()), home, ".config"),
                Some("/custom/r9view".into())
            );
        }
    }

    #[test]
    fn missing_or_relative_xdg_uses_absolute_home() {
        for fallback in [".config", ".local/state"] {
            for xdg in [None, Some("".into()), Some("relative".into())] {
                assert_eq!(
                    directory(xdg.clone(), Some("/home/viewer".into()), fallback),
                    Some(PathBuf::from("/home/viewer").join(fallback).join("r9view"))
                );
                assert_eq!(directory(xdg.clone(), None, fallback), None);
                assert_eq!(directory(xdg, Some("relative".into()), fallback), None);
            }
        }
    }
}
