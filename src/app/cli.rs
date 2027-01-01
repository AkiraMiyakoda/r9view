// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::path::PathBuf;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "View JPEG, PNG, GIF, WebP, AVIF, JPEG XL, HEIF, TIFF, BMP, ICO, and SVG images."
)]
pub struct Cli {
    #[command(flatten)]
    pub(crate) platform: crate::platform::Options,

    /// Write current settings and missing defaults to config.toml and keymap.toml, then exit.
    #[arg(long, exclusive = true)]
    pub write_config: bool,

    /// Image file or directory (natural sort by default, no subdirectories). Omit to open an empty window.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;

    use super::*;
    #[test]
    fn reject_invalid_args() {
        for (args, error) in [
            (vec!["a.jpg", "b.jpg"], ErrorKind::UnknownArgument),
            (vec!["--bad", "a.png"], ErrorKind::UnknownArgument),
        ] {
            assert_eq!(
                Cli::try_parse_from(std::iter::once("r9view").chain(args))
                    .unwrap_err()
                    .kind(),
                error
            );
        }
    }
}
