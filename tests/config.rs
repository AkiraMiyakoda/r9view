// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use r9view::Result;
use r9view::config;

#[cfg(unix)]
#[test]
fn write_config_preserves_symlinks() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir()?;
    let settings = dir.path().join("r9view");
    let dotfiles = dir.path().join("dotfiles");
    fs::create_dir(&settings)?;
    fs::create_dir(&dotfiles)?;
    let config = dotfiles.join("viewer.toml");
    let keys = dotfiles.join("keys.toml");
    fs::write(&config, "# custom\n[view]\nautoplay = false\n")?;
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600))?;
    fs::write(&keys, "# shortcuts\ncopy = []\n")?;
    let relative = Path::new("../dotfiles/viewer.toml");
    symlink(relative, settings.join("config.toml"))?;
    symlink(&keys, settings.join("keymap.toml"))?;

    let mut write = Command::new(env!("CARGO_BIN_EXE_r9view"));
    write.env("XDG_CONFIG_HOME", dir.path()).arg("--write-config");
    assert!(write.output()?.status.success());
    assert_eq!(fs::read_link(settings.join("config.toml"))?, relative);
    assert_eq!(fs::read_link(settings.join("keymap.toml"))?, keys);
    assert_eq!(fs::metadata(&config)?.permissions().mode() & 0o777, 0o600);
    let text = fs::read_to_string(&config)?;
    assert!(text.contains("# custom") && text.contains("autoplay = false") && text.contains("upscale_filter ="));
    let text = fs::read_to_string(&keys)?;
    assert!(text.contains("# shortcuts") && text.contains("copy = []") && text.contains("previous_image ="));

    for (name, target) in [("keymap.toml", keys), ("config.toml", config)] {
        fs::remove_file(&target)?;
        assert!(!write.output()?.status.success());
        assert!(settings.join(name).is_symlink());
        assert!(!target.try_exists()?);
    }
    Ok(())
}

#[test]
fn startup_font_scale() -> Result<()> {
    if env::var_os("R9VIEW_TEST_FONT_CHILD").is_some() {
        config::init();
        // 21 pt = 28 logical pixels, twice the base size. Include display scaling.
        let check_layout = || {
            assert_eq!(r9view::status::content((1600, 1200), 1.5), (1600, 1128));
            assert_eq!(r9view::menu::Menu::popup(1.5).panel_pixel_size(false), (744, 1662));
        };
        check_layout();
        r9view::fonts::Fonts::load("sans-serif", 14.).install();
        check_layout();
        return Ok(());
    }

    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join("r9view"))?;
    fs::write(
        dir.path().join("r9view/config.toml"),
        "[general]\nfont_family = 'sans-serif'\nfont_size = 21\n",
    )?;
    let status = Command::new(env::current_exe()?)
        .args(["--exact", "startup_font_scale"])
        .env("R9VIEW_TEST_FONT_CHILD", "1")
        .env("XDG_CONFIG_HOME", dir.path())
        .status()?;
    assert!(status.success());
    Ok(())
}

#[test]
fn startup_settings() -> Result<()> {
    // Isolate the process-wide settings and locale without changing the test runner's environment.
    if env::var_os("R9VIEW_TEST_SETTINGS_CHILD").is_some() {
        return check_settings();
    }
    let dir = env::temp_dir().join(format!("r9view-startup-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let mut write = Command::new(env!("CARGO_BIN_EXE_r9view"));
    write.env("XDG_CONFIG_HOME", &dir).arg("--write-config");
    assert!(write.output()?.status.success());
    let path = dir.join("r9view/config.toml");
    assert_eq!(fs::read_to_string(&path)?, include_str!("../assets/config.toml"));
    let keys = dir.join("r9view/keymap.toml");
    assert_eq!(fs::read_to_string(&keys)?, include_str!("../assets/keymap.toml"));
    let shortcuts = r#"# Custom shortcuts
open = ["Alt+P", "Ctrl+O"]
next_image = ["PageDown", "WheelDown", "J"]
copy = []
"#;
    fs::write(&keys, shortcuts)?;
    let settings = r#"[general]
language = "ja"
[view]
show_status_bar = false
show_scrollbars = false
autoplay = false
[memory]
image_cache_mib = 0
animation_cache_mib = 0
max_frame_mib = 1
max_svg_mib = 1
"#;
    fs::write(&path, settings)?;
    let status = Command::new(env::current_exe()?)
        .args(["--exact", "startup_settings"])
        .env("R9VIEW_TEST_SETTINGS_CHILD", "1")
        .env("XDG_CONFIG_HOME", &dir)
        .env("LANG", "C")
        .status()?;
    assert!(status.success());
    assert_eq!(fs::read_to_string(&path)?, settings);
    assert_eq!(fs::read_to_string(&keys)?, shortcuts);
    assert!(write.output()?.status.success());
    let completed = fs::read_to_string(&keys)?;
    assert!(completed.contains("# Custom shortcuts"));
    assert!(completed.contains("copy = []"));
    assert!(completed.contains("previous_image ="));
    let bad = r#"open = ["Ctrl+C"]"#;
    fs::write(&keys, bad)?;
    assert!(!write.output()?.status.success());
    assert_eq!(fs::read_to_string(&keys)?, bad);
    fs::write(&path, "[invalid")?;
    assert!(!write.output()?.status.success());
    assert_eq!(fs::read_to_string(path)?, "[invalid");
    fs::remove_dir_all(dir)?;
    Ok(())
}

fn check_settings() -> Result<()> {
    config::init();
    r9view::i18n::use_desktop_language()?;
    assert!(r9view::status::open_hint().contains("画像"));
    assert!(r9view::status::open_hint().contains("Alt+P"));
    use config::keymap::Action;
    use config::keymap::Input;
    use config::keymap::{self};
    use winit::keyboard::KeyCode;
    use winit::keyboard::ModifiersState;
    let map = keymap::get();
    assert_eq!(map.primary(Action::Copy), "");
    assert_eq!(map.primary(Action::Previous), "←");
    for key in [
        Input::Key(KeyCode::PageDown),
        Input::WheelDown,
        Input::Key(KeyCode::KeyJ),
    ] {
        assert_eq!(map.lookup(ModifiersState::empty(), key), Some(Action::Next));
    }
    assert_eq!(
        map.lookup(ModifiersState::empty(), Input::Key(KeyCode::ArrowRight)),
        None
    );
    assert_eq!(config::image_cache_limit(), 0);
    let media = r9view::load_media("tests/fixtures/decode/cycle.gif")?;
    let (mut clock, mut uncached) = media.animation.unwrap();
    clock.toggle_pause(Instant::now());
    for _ in 1..3 {
        clock.advance(clock.deadline().unwrap()).unwrap();
        clock.supply(uncached.read_next()?.unwrap());
    }

    let pixels = clock.advance(clock.deadline().unwrap()).unwrap();
    assert_eq!(pixels, media.first);
    assert!(!std::sync::Arc::ptr_eq(&pixels, &media.first));
    let size = (320, 240);
    assert_eq!(r9view::status::content(size, 1.), size);
    let mut scroll = r9view::scroll::Scroll::default();
    scroll.layout(size, (640, 480), 1.);
    assert_eq!(scroll.viewport(), size);
    assert!(scroll.wheel(0., -10., false));
    let (mut playback, _) = r9view::load_media("tests/fixtures/bounce.gif")?.animation.unwrap();
    let now = Instant::now();
    playback.start(now);
    assert!(playback.deadline().is_none());
    playback.toggle_pause(now);
    assert!(playback.deadline().is_some());
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("document.bin");
    let mut bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#.to_vec();
    bytes.resize(config::MIB, b' ');
    fs::write(&path, &bytes)?;
    assert_eq!(r9view::load(&path)?.dimensions(), (1, 1));
    assert!(r9view::decode_with_info(&path, bytes.clone()).is_ok());
    bytes.push(b' ');
    fs::write(&path, &bytes)?;
    let file_error = r9view::load(&path).unwrap_err().to_string();
    let snapshot_error = r9view::decode_with_info(&path, bytes).err().unwrap().to_string();
    assert_eq!(file_error, snapshot_error);
    assert!(
        file_error.contains("SVG") && file_error.contains("1 MiB"),
        "{file_error}"
    );

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024"/>"#;
    let error = r9view::decode_with_info(Path::new("large.svg"), svg.to_vec())
        .err()
        .unwrap();
    assert!(error.to_string().contains("1 MiB"), "{error}");
    Ok(())
}
