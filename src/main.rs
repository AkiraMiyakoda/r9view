// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

mod app;
mod platform;
mod window;

use clap::Parser;

fn main() -> r9view::Result<()> {
    let cli = app::Cli::parse();
    if cli.write_config {
        let path = r9view::config::path().ok_or("No config directory")?;
        r9view::config::Config::complete(&path)?;
        let keys = path.with_file_name("keymap.toml");
        r9view::config::keymap::complete(&keys)?;
        println!("{}\n{}", path.display(), keys.display());
        return Ok(());
    }
    r9view::config::init();
    r9view::i18n::use_desktop_language()?;
    app::run(cli)
}
