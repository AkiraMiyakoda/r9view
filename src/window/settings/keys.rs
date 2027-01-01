// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::sync::LazyLock;

use r9view::config::keymap;
use r9view::config::keymap::Action;
use r9view::config::keymap::Input;
use r9view::config::keymap::Keymap;
use winit::event::MouseScrollDelta;
use winit::event::WindowEvent;
use winit::keyboard::ModifiersState;
use winit::keyboard::PhysicalKey;

use super::style;

static DEFAULTS: LazyLock<Keymap> = LazyLock::new(keymap::defaults);

pub(super) struct Keys {
    original: Keymap,
    edits: Keymap,
    query: String,
    modifiers: ModifiersState,
    waiting: Option<Action>,
    conflict: Option<(String, Action)>,
    unsupported: bool,
}

impl Default for Keys {
    fn default() -> Self {
        let original = keymap::get().clone();
        Self {
            edits: original.clone(),
            original,
            query: String::new(),
            modifiers: ModifiersState::empty(),
            waiting: None,
            conflict: None,
            unsupported: false,
        }
    }
}

impl Keys {
    pub(super) fn cancel_capture(&mut self) {
        self.waiting = None;
        self.conflict = None;
        self.unsupported = false;
    }

    pub(super) fn can_reset(&self) -> bool {
        !self.edits.same_bindings(&DEFAULTS)
    }

    pub(super) fn reset(&mut self) {
        self.edits = DEFAULTS.clone();
        self.cancel_capture();
        self.query.clear();
    }

    pub(super) fn dirty(&self) -> bool {
        !self.edits.same_bindings(&self.original)
    }

    pub(super) fn changes(&self) -> Option<&Keymap> {
        self.dirty().then_some(&self.edits)
    }

    pub(super) fn mark_saved(&mut self) {
        self.original.clone_from(&self.edits);
    }

    pub(super) fn capture(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::ModifiersChanged(mods) => self.modifiers = mods.state(),
            WindowEvent::Focused(false) => self.modifiers = ModifiersState::empty(),
            _ => {}
        }
        let Some(action) = self.waiting else {
            return false;
        };
        if self.conflict.is_some() {
            return matches!(
                event,
                WindowEvent::KeyboardInput { .. } | WindowEvent::MouseWheel { .. }
            );
        }
        let input = match event {
            WindowEvent::KeyboardInput {
                event, is_synthetic, ..
            } => {
                if *is_synthetic || event.repeat || !event.state.is_pressed() {
                    return true;
                }
                let PhysicalKey::Code(code) = event.physical_key else {
                    return true;
                };
                use winit::keyboard::KeyCode::*;
                if matches!(
                    code,
                    ControlLeft | ControlRight | ShiftLeft | ShiftRight | AltLeft | AltRight | SuperLeft | SuperRight
                ) {
                    return true;
                }
                Input::Key(code)
            }
            WindowEvent::MouseWheel {
                delta: MouseScrollDelta::LineDelta(_, y),
                ..
            } if *y != 0. => {
                if *y > 0. {
                    Input::WheelUp
                } else {
                    Input::WheelDown
                }
            }
            _ => return false,
        };
        let Some(key) = keymap::shortcut(self.modifiers, input) else {
            self.unsupported = true;
            return true;
        };
        match self.edits.owner(&key) {
            Some(owner) if owner != action => self.conflict = Some((key, owner)),
            owner => {
                if owner.is_none() {
                    self.edits.assign(&key, Some(action));
                }
                self.cancel_capture();
            }
        }
        true
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled(
            self.waiting.is_none(),
            egui::TextEdit::singleline(&mut self.query)
                .hint_text(tr!("settings-search-actions-or-shortcuts"))
                .margin(egui::Margin::symmetric(10, 7))
                .desired_width(f32::INFINITY),
        );
        let mut anchor = None;
        let query = self.query.trim().to_lowercase();
        ui.add_enabled_ui(self.waiting.is_none(), |ui| {
            let mut section = None;
            for (id, action) in keymap::actions() {
                let title = name(action);
                if !title.to_lowercase().contains(&query)
                    && !self.edits.labels(action).any(|s| s.to_lowercase().contains(&query))
                {
                    continue;
                }
                let group = match action {
                    Action::Transform(_) | Action::ResetEdits => tr!("settings-edit"),
                    Action::Mode(_) | Action::ZoomIn | Action::ZoomOut => tr!("settings-zoom"),
                    Action::Left | Action::Right | Action::Up | Action::Down => tr!("settings-scrolling"),
                    _ => tr!("settings-viewer"),
                };
                if section != Some(group) {
                    style::section(ui, group);
                    section = Some(group);
                }

                ui.push_id(id, |ui| {
                    ui.separator();
                    ui.horizontal_top(|ui| {
                        let width = (ui.available_width() * 0.4).min(175.);
                        ui.allocate_ui_with_layout(
                            egui::vec2(width, 28.),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_width(width);
                                ui.add(egui::Label::new(title).wrap());
                            },
                        );
                        ui.horizontal_wrapped(|ui| {
                            let mut remove = None;
                            for key in self.edits.labels(action) {
                                if ui
                                    .button(format!("{key}  ×"))
                                    .on_hover_text(tr!("settings-remove-shortcut"))
                                    .clicked()
                                {
                                    remove = Some(key.to_owned());
                                }
                            }
                            if let Some(key) = remove {
                                self.edits.assign(&key, None);
                            }
                            let p = style::palette(ui.visuals().dark_mode);
                            let add = ui.add(
                                egui::Button::new(style::bold("+", 16.).color(p.accent))
                                    .fill(p.selected)
                                    .stroke(egui::Stroke::NONE),
                            );
                            if add.clicked() {
                                self.waiting = Some(action);
                            }

                            if self.waiting == Some(action) {
                                anchor = Some((action, add));
                            } else {
                                add.on_hover_text(tr!("settings-add-shortcut"));
                            }
                        });
                    });
                });
            }
            if section.is_none() {
                ui.label(tr!("settings-no-matching-actions"));
            }
        });

        if let Some((action, add)) = anchor {
            self.prompt(ui, action, &add);
        }
    }

    fn prompt(&mut self, ui: &egui::Ui, action: Action, add: &egui::Response) {
        let viewport = ui.clip_rect().intersect(ui.ctx().content_rect());
        if !viewport.intersects(add.rect) {
            self.cancel_capture();
            return;
        }

        // Keep the list geometry unchanged, even when a conflict needs more space.
        let (pos, pivot) = if add.rect.center().y < viewport.center().y {
            (add.rect.expand(4.).center_bottom(), egui::Align2::CENTER_TOP)
        } else {
            (add.rect.expand(4.).center_top(), egui::Align2::CENTER_BOTTOM)
        };
        let popup = egui::Area::new(ui.make_persistent_id("binding"))
            .order(egui::Order::Foreground)
            .pivot(pivot)
            .fixed_pos(pos)
            .constrain_to(viewport)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).inner_margin(10).show(ui, |ui| {
                    ui.set_width((viewport.width() - 24.).min(300.));
                    ui.strong(name(action));
                    if let Some((key, owner)) = &self.conflict {
                        ui.label(format!("{key}  {}  {}", tr!("settings-is-assigned-to"), name(*owner)));
                        if ui.button(tr!("settings-move-shortcut")).clicked() {
                            self.edits.assign(key, Some(action));
                            self.cancel_capture();
                        }
                    } else {
                        ui.label(tr!("settings-press-a-key-or-turn-the-mouse-wheel"));
                        if self.unsupported {
                            ui.colored_label(ui.visuals().error_fg_color, tr!("settings-unsupported-key"));
                        }
                    }
                    if ui.button(tr!("settings-cancel-binding")).clicked() {
                        self.cancel_capture();
                    }
                });
            });
        if !add.clicked() && popup.response.clicked_elsewhere() {
            self.cancel_capture();
        }
    }
}

fn name(action: Action) -> String {
    use r9view::render::Transform::*;
    use r9view::view::ViewMode;
    match action {
        Action::Previous => tr!("settings-previous-image"),
        Action::Next => tr!("settings-next-image"),
        Action::Open => tr!("settings-open"),
        Action::Copy => tr!("settings-copy"),
        Action::SaveAs => tr!("settings-save-as"),
        Action::ShowInFolder => tr!("settings-show-in-folder"),
        Action::Pause => tr!("settings-pause-resume"),
        Action::Filter => tr!("settings-cycle-filter"),
        Action::Exit => tr!("settings-quit"),
        Action::Transform(RotateLeft) => tr!("settings-rotate-left"),
        Action::Transform(RotateRight) => tr!("settings-rotate-right"),
        Action::Transform(FlipHorizontal) => tr!("settings-flip-horizontally"),
        Action::Transform(FlipVertical) => tr!("settings-flip-vertically"),
        Action::ResetEdits => tr!("settings-reset-edits"),
        Action::Mode(ViewMode::Fit) => tr!("settings-fit-to-window"),
        Action::Mode(ViewMode::ShrinkOnly) => tr!("settings-shrink-only"),
        Action::Mode(ViewMode::Actual) => tr!("settings-actual-size-100"),
        Action::Mode(ViewMode::Zoom(n)) => return format!("{} {}%", tr!("settings-zoom"), n * 100.),
        Action::ZoomIn => tr!("settings-zoom-in"),
        Action::ZoomOut => tr!("settings-zoom-out"),
        Action::Left => tr!("settings-scroll-left"),
        Action::Right => tr!("settings-scroll-right"),
        Action::Up => tr!("settings-scroll-up"),
        Action::Down => tr!("settings-scroll-down"),
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_and_conflict_keep_the_last_row_in_place() {
        use super::super::ui_tests::Dialog;

        let mut ui = Dialog::new();
        ui.click(tr!("settings-key-bindings"));
        ui.frame(vec![
            egui::Event::PointerMoved(ui.position(tr!("settings-search-actions-or-shortcuts"))),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Page,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0., -10.),
                modifiers: Default::default(),
            },
        ]);
        ui.frame(vec![]);
        let add = ui.position("+");
        ui.click("+");
        assert_eq!(ui.editor.keys.waiting, Some(Action::Down));
        assert_eq!(ui.position("+"), add);
        assert!(ui.position(tr!("settings-cancel-binding")).y < add.y);

        assert!(ui.editor.keys.capture(&WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(0., 1.),
            phase: winit::event::TouchPhase::Moved,
        }));
        ui.frame(vec![]);
        ui.frame(vec![]);
        assert_eq!(ui.position("+"), add);
        ui.click(tr!("settings-move-shortcut"));
        assert_eq!(ui.editor.keys.edits.owner("WheelUp"), Some(Action::Down));
        assert!(ui.editor.keys.waiting.is_none());
    }
}
