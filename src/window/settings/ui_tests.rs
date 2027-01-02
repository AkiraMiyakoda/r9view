// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Exercise the settings window with real egui input and no display server.
use std::env;
use std::process::Command;

use egui::Event;
use egui::Key;

use super::*;

pub(super) struct Dialog {
    ctx: egui::Context,
    pub(super) editor: Editor,
    output: egui::FullOutput,
}

impl Dialog {
    pub(super) fn new() -> Self {
        Self::open(&Config::default())
    }

    fn open(config: &Config) -> Self {
        let ctx = egui::Context::default();
        ctx.set_fonts(r9view::fonts::definitions());
        style::configure(&ctx);
        let mut dialog = Self {
            ctx,
            editor: Editor::new(config, 0),
            output: Default::default(),
        };
        dialog.frame(vec![]);
        dialog.frame(vec![]);
        dialog
    }

    pub(super) fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(720., 520.))),
            predicted_dt: 0.2,
            events,
            ..Default::default()
        };
        self.output = self.ctx.run_ui(input, |ctx| self.editor.show(ctx));
    }

    // Target rendered labels instead of hard-coding coordinates. For repeated
    // labels like the add button, select the last visible occurrence.
    pub(super) fn position(&self, label: &str) -> egui::Pos2 {
        self.output
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    let pos = t.visual_bounding_rect().center();
                    s.clip_rect.contains(pos).then_some(pos)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing visible label: {label}"))
    }

    pub(super) fn click(&mut self, label: &str) {
        self.click_and_release(label);
        self.frame(vec![]);
    }

    fn click_and_release(&mut self, label: &str) {
        let pos = self.position(label);
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }
    }

    fn press(&mut self, key: Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
    }
}

#[test]
fn sidebar_version() {
    let mut ui = Dialog::new();
    let version = concat!("v", env!("CARGO_PKG_VERSION"));
    assert!(ui.position(version).y > ui.position("r9view").y);
    ui.click_and_release(version);
    assert!(
        ui.output
            .platform_output
            .commands
            .iter()
            .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == version))
    );
    assert!(!ui.editor.dirty());

    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500., 420.))),
        ..Default::default()
    };
    let compact = ui.ctx.run_ui(input, |root| ui.editor.show(root));
    assert!(
        !compact
            .shapes
            .iter()
            .any(|s| { matches!(&s.shape, egui::Shape::Text(t) if ["r9view", version].contains(&t.galley.text())) })
    );
}

#[test]
fn font_size_arrows_and_page_reset() {
    let mut ui = Dialog::new();
    ui.click(tr!("settings-custom-font-size"));
    assert_eq!(ui.editor.draft.general.font_size, Some(11.));
    // DragValue paints the value and its suffix as separate text shapes.
    assert!(ui.position(" pt").x > ui.position("11.0").x);
    ui.click("11.0");
    ui.press(Key::ArrowUp);
    assert_eq!(ui.editor.draft.general.font_size, Some(11.5));
    ui.press(Key::ArrowDown);
    assert_eq!(ui.editor.draft.general.font_size, Some(11.));

    ui.click(tr!("settings-display"));
    ui.click(tr!("settings-show-checkerboard-for-transparency"));
    assert!(!ui.editor.draft.checkerboard.enabled);
    ui.click(tr!("settings-reset-this-page"));
    assert!(ui.editor.draft.checkerboard.enabled);
    assert!(!ui.editor.can_reset());
    assert_eq!(ui.editor.draft.general.font_size, Some(11.));
    ui.click(tr!("settings-general"));
    ui.click(tr!("settings-reset-this-page"));
    assert!(!ui.editor.dirty());
}

#[test]
fn change_sort_order_and_confirm_discard() {
    let mut ui = Dialog::new();
    ui.click(tr!("settings-navigation"));
    ui.click(tr!("settings-natural-filename-order"));
    ui.click(tr!("settings-file-size"));
    assert_eq!(ui.editor.draft.navigation.sort, r9view::config::Sort::Size);

    ui.editor.close();
    ui.frame(vec![]);
    ui.click(tr!("settings-keep-editing"));
    assert!(!ui.editor.confirm);
    assert!(ui.editor.dirty());
    ui.editor.close();
    ui.frame(vec![]);
    ui.click(tr!("settings-discard"));
    assert!(matches!(ui.editor.decision, Decision::Cancel));
}

#[test]
fn apply_cancel_and_save() -> Result<()> {
    // Keep the process-wide config path and language isolated from other tests.
    let Some(dir) = env::var_os("R9VIEW_UI_TEST_DIR") else {
        let dir = tempfile::tempdir()?;
        let status = Command::new(env::current_exe()?)
            .args(["--exact", "window::settings::ui_tests::apply_cancel_and_save"])
            .env("R9VIEW_UI_TEST_DIR", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env("LANGUAGE", "ja")
            .status()?;
        assert!(status.success());
        assert!(dir.path().join("r9view/config.toml").exists());
        return Ok(());
    };
    let path = std::path::PathBuf::from(dir).join("r9view/config.toml");
    assert_eq!(r9view::config::path().as_ref(), Some(&path));
    assert!(!path.try_exists()?);
    r9view::i18n::use_desktop_language()?;
    assert_eq!(
        i18n_embed::LanguageLoader::current_language(&*r9view::i18n::LOADER)
            .language
            .as_str(),
        "ja"
    );
    let mut ui = Dialog::new();
    ui.click(tr!("settings-apply"));
    assert!(matches!(ui.editor.decision, Decision::Edit));
    ui.click(tr!("settings-navigation"));
    ui.click(tr!("settings-descending-order"));
    ui.click(tr!("settings-apply"));
    assert!(matches!(std::mem::take(&mut ui.editor.decision), Decision::Apply));
    ui.editor.save()?;
    assert!(!ui.editor.dirty());
    let applied = Config::load_or_create(&path)?;
    assert!(applied.navigation.descending);

    ui.click(tr!("settings-descending-order"));
    ui.click(tr!("settings-cancel"));
    assert!(matches!(ui.editor.decision, Decision::Cancel));
    assert_eq!(Config::load_or_create(&path)?, applied);

    let mut ui = Dialog::open(&applied);
    ui.click(tr!("settings-navigation"));
    ui.click(tr!("settings-descending-order"));
    ui.click(tr!("settings-save"));
    assert!(matches!(ui.editor.decision, Decision::Save));
    ui.editor.save()?;
    assert_eq!(Config::load_or_create(&path)?, Config::default());

    let keymap = path.with_file_name("keymap.toml");
    ui.click(tr!("settings-descending-order"));
    ui.click(tr!("settings-key-bindings"));
    ui.click("Ctrl+O  ×");
    std::fs::write(&keymap, "open = []\n")?;
    assert!(ui.editor.save().is_err());
    assert_eq!(Config::load_or_create(&path)?, Config::default());
    assert_eq!(ui.editor.original, Config::default());
    assert!(ui.editor.keys.dirty());
    assert!(r9view::config::keymap::get().owner("Ctrl+O").is_some());

    std::fs::write(&keymap, "open = ['Ctrl+O']\n")?;
    ui.editor.save()?;
    assert!(!ui.editor.dirty());
    assert!(Config::load_or_create(&path)?.navigation.descending);
    assert!(r9view::config::keymap::get().owner("Ctrl+O").is_none());

    let legacy = "[prefetch]\nprevious=9223372036854775807\nnext=6\n";
    std::fs::write(&path, legacy)?;
    let mut ui = Dialog::open(&Config::load_or_create(&path)?);
    ui.click(tr!("settings-advanced"));
    assert!(!ui.editor.dirty());
    assert_eq!(std::fs::read_to_string(&path)?, legacy);
    ui.click(tr!("settings-reset-this-page"));
    std::fs::write(&path, legacy.replace("next=6", "next=7"))?;
    assert!(ui.editor.save().is_err());
    std::fs::write(&path, legacy)?;
    ui.editor.save()?;
    assert_eq!(Config::load_or_create(&path)?, Config::default());
    Ok(())
}

#[test]
fn excessive_prefetch_is_editable_without_dirtying_the_file() {
    let mut config = Config::default();
    config.prefetch.previous = usize::MAX;
    config.prefetch.next = usize::MAX;
    let mut ui = Dialog::open(&config);
    ui.click(tr!("settings-advanced"));
    assert!(!ui.editor.dirty());
    ui.click("2");
    ui.press(Key::ArrowUp);
    assert_eq!(ui.editor.draft, config);
    ui.press(Key::ArrowDown);
    let counts = &ui.editor.draft.prefetch;
    assert_eq!((counts.previous, counts.next), (2, 1));
    ui.press(Key::ArrowUp);
    ui.press(Key::ArrowUp);
    assert_eq!(ui.editor.draft.prefetch.next, 2);
    ui.click(tr!("settings-reset-this-page"));
    assert_eq!(ui.editor.draft.prefetch, Config::default().prefetch);
    assert_eq!(ui.editor.original, config);
}
