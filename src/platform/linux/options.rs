// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

#[derive(Debug, clap::Args)]
pub(crate) struct Options {
    /// Use X11 (XWayland in a Wayland session)
    #[arg(long, conflicts_with = "wayland")]
    pub(super) x11: bool,

    /// Use native Wayland (preferred by default when available, otherwise X11)
    #[arg(long)]
    pub(super) wayland: bool,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;

    use crate::app::Cli;

    #[test]
    fn auto_and_explicit() {
        let auto = Cli::try_parse_from(["r9view", "日本語 photo.jpg"]).unwrap();
        assert!(!auto.platform.x11 && !auto.platform.wayland);
        assert_eq!(auto.path, Some(PathBuf::from("日本語 photo.jpg")));
        let x = Cli::try_parse_from(["r9view", "--x11", "--", "-a.gif"]).unwrap();
        assert!(x.platform.x11 && !x.platform.wayland);
        assert_eq!(x.path, Some(PathBuf::from("-a.gif")));
        let w = Cli::try_parse_from(["r9view", "a.png", "--wayland"]).unwrap();
        assert!(w.platform.wayland && !w.platform.x11);
    }

    #[test]
    fn without_path() {
        for backend in [None, Some("--x11"), Some("--wayland")] {
            let cli = Cli::try_parse_from(std::iter::once("r9view").chain(backend)).unwrap();
            assert_eq!(cli.path, None);
            assert_eq!(cli.platform.x11, backend == Some("--x11"));
            assert_eq!(cli.platform.wayland, backend == Some("--wayland"));
        }
    }

    #[test]
    fn conflicting_backends() {
        let error = Cli::try_parse_from(["r9view", "--x11", "--wayland", "a.png"]).unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }
}
