// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use egui::Color32;
use egui::ComboBox;
use egui::DragValue;
use egui::Ui;
use r9view::config::Config;
use r9view::config::MIB;
use r9view::config::PREFETCH_LIMIT;
use r9view::config::Sort;
use r9view::config::Transition;
use r9view::view::Filter;
use winit::window::Theme;

use super::style::group;
use super::style::section;
use super::style::toggle;

pub(super) fn show(ui: &mut Ui, page: usize, c: &mut Config) {
    match page {
        0 => general(ui, c),
        1 => display(ui, c),
        2 => navigation(ui, c),
        4 => advanced(ui, c),
        _ => unreachable!(),
    }
}

fn row(ui: &mut Ui, name: &str, max_width: f32, field: impl FnOnce(&mut Ui, f32)) {
    let width = ui.available_width();
    let field_width = (width - 105.).max(width * 0.55).min(max_width);
    let label_width = (width - field_width - ui.spacing().item_spacing.x).max(1.);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(width, 42.), layout, |ui| {
        ui.allocate_ui_with_layout(egui::vec2(label_width, 38.), layout, |ui| {
            ui.set_width(label_width);
            ui.add(egui::Label::new(name).wrap());
        });
        field(ui, field_width);
    });
}

fn choice<T: PartialEq + Clone>(ui: &mut Ui, name: &str, current: &mut T, options: &[(T, &str)]) {
    let selected = options
        .iter()
        .find(|(value, _)| value == current)
        .map_or("", |(_, text)| *text);
    let mut combo = |ui: &mut Ui, width| {
        ComboBox::from_id_salt(name)
            .wrap_mode(egui::TextWrapMode::Wrap)
            .width(width)
            .selected_text(selected)
            .icon(|ui, rect, visuals, _| {
                let center = rect.center();
                ui.painter().add(egui::Shape::line(
                    vec![
                        center + egui::vec2(-4., -2.),
                        center + egui::vec2(0., 2.),
                        center + egui::vec2(4., -2.),
                    ],
                    visuals.fg_stroke,
                ));
            })
            .show_ui(ui, |ui| {
                for (value, text) in options {
                    ui.selectable_value(current, value.clone(), *text);
                }
            });
    };
    let width = ui.spacing().combo_width.max(218.);
    if width > 218. && ui.available_width() < width + 105. {
        ui.add_space(6.);
        ui.label(name);
        ui.add_space(4.);
        combo(ui, ui.available_width());
        ui.add_space(6.);
    } else {
        row(ui, name, width, combo);
    }
}

fn number(ui: &mut Ui, name: &str, value: &mut usize, min: usize, max: usize, suffix: &str) {
    row(ui, name, 114., |ui, width| {
        ui.add_sized(
            [width, 28.],
            DragValue::new(value).speed(1.0).range(min..=max).suffix(suffix),
        );
    });
}

fn general(ui: &mut Ui, c: &mut Config) {
    group(ui, |ui| {
        let g = &mut c.general;
        let auto = tr!("settings-system-default");
        choice(
            ui,
            tr!("settings-language"),
            &mut g.language,
            &[("auto".into(), auto), ("en".into(), "English"), ("ja".into(), "日本語")],
        );
        choice(
            ui,
            tr!("settings-theme"),
            &mut g.theme,
            &[
                (None, auto),
                (Some(Theme::Light), tr!("settings-light")),
                (Some(Theme::Dark), tr!("settings-dark")),
            ],
        );
        row(ui, tr!("settings-font-family"), 218., |ui, width| {
            let mut family = g.font_family.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut family)
                        .hint_text(auto)
                        .margin(egui::Margin::symmetric(10, 5))
                        .desired_width(width - 20.),
                )
                .changed()
            {
                g.font_family = (!family.trim().is_empty()).then_some(family);
            }
        });
        let mut custom = g.font_size.is_some();
        toggle(ui, tr!("settings-custom-font-size"), &mut custom);
        if custom {
            let size = g.font_size.get_or_insert(11.);
            row(ui, tr!("settings-font-size"), 114., |ui, width| {
                ui.add_sized(
                    [width, 28.],
                    DragValue::new(size).speed(0.5).range(1.0..=256.0).suffix(" pt"),
                );
            });
        } else {
            g.font_size = None;
        }
        toggle(ui, tr!("settings-single-instance"), &mut c.window.single_instance);
    });

    section(ui, tr!("settings-remember-window-settings"));
    group(ui, |ui| {
        toggle(ui, tr!("settings-window-size"), &mut c.window.remember_size);
        toggle(ui, tr!("settings-monitor"), &mut c.window.remember_monitor);
        toggle(ui, tr!("settings-maximized-state"), &mut c.window.remember_maximized);
    });
}

fn color(ui: &mut Ui, name: &str, rgb: &mut [u8; 3]) {
    row(ui, name, 114., |ui, _| {
        ui.color_edit_button_srgb(rgb);
        let [r, g, b] = *rgb;
        ui.monospace(format!("#{r:02X}{g:02X}{b:02X}"));
    });
}

fn display(ui: &mut Ui, c: &mut Config) {
    let v = &mut c.view;
    group(ui, |ui| {
        ui.spacing_mut().combo_width = 284.;
        let modes = r9view::menu::zoom_options().collect::<Vec<_>>();
        let choices = modes
            .iter()
            .map(|(mode, label)| (*mode, label.as_str()))
            .collect::<Vec<_>>();
        choice(ui, tr!("settings-initial-zoom"), &mut v.mode, &choices);
        let names = Filter::ALL.map(|filter| filter.to_string());
        let filters = Filter::ALL
            .into_iter()
            .zip(names.iter().map(String::as_str))
            .collect::<Vec<_>>();
        choice(ui, tr!("settings-upscale-filter"), &mut v.upscale_filter, &filters);
        choice(ui, tr!("settings-downscale-filter"), &mut v.downscale_filter, &filters);
    });
    ui.add_space(4.);
    group(ui, |ui| {
        color(ui, tr!("settings-background-color"), &mut v.background_color);
        let board = &mut c.checkerboard;
        toggle(
            ui,
            tr!("settings-show-checkerboard-for-transparency"),
            &mut board.enabled,
        );
        if board.enabled {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 110.).max(155.));
                    color(ui, tr!("settings-color-1"), &mut board.color1);
                    color(ui, tr!("settings-color-2"), &mut board.color2);
                    number(
                        ui,
                        tr!("settings-square-size"),
                        &mut board.size,
                        1,
                        i32::MAX as usize,
                        " px",
                    );
                });
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width().min(102.), 106.), egui::Sense::hover());
                let step = (board.size as f32 / ui.ctx().pixels_per_point()).max(0.5);
                let painter = ui.painter_at(rect);
                let [first, second] = [board.color1, board.color2].map(|[r, g, b]| Color32::from_rgb(r, g, b));
                painter.rect_filled(rect, 0., first);
                for y in 0..(rect.height() / step).ceil() as usize {
                    for x in ((y + 1) % 2..(rect.width() / step).ceil() as usize).step_by(2) {
                        let pos = rect.min + egui::vec2(x as f32, y as f32) * step;
                        painter.rect_filled(
                            egui::Rect::from_min_size(pos, egui::Vec2::splat(step)).intersect(rect),
                            0.,
                            second,
                        );
                    }
                }
            });
        }
    });
    ui.add_space(4.);
    group(ui, |ui| {
        toggle(ui, tr!("settings-show-status-bar"), &mut v.show_status_bar);
        toggle(ui, tr!("settings-show-scrollbars"), &mut v.show_scrollbars);
        toggle(ui, tr!("settings-autoplay-animated-images"), &mut v.autoplay);
        number(
            ui,
            tr!("settings-rotate-and-flip-duration-0-to-disable"),
            &mut v.transform_ms,
            0,
            i64::MAX as usize,
            " ms",
        );
    });
}

fn navigation(ui: &mut Ui, c: &mut Config) {
    let n = &mut c.navigation;
    group(ui, |ui| {
        choice(
            ui,
            tr!("settings-sort-by"),
            &mut n.sort,
            &[
                (Sort::Natural, tr!("settings-natural-filename-order")),
                (Sort::Modified, tr!("settings-date-modified")),
                (Sort::Size, tr!("settings-file-size")),
            ],
        );
        toggle(ui, tr!("settings-descending-order"), &mut n.descending);
        toggle(ui, tr!("settings-wrap-around-at-the-ends-of-the-folder"), &mut n.wrap);
        toggle(ui, tr!("settings-skip-unreadable-images"), &mut n.skip_errors);
    });
    ui.add_space(4.);
    group(ui, |ui| {
        choice(
            ui,
            tr!("settings-transition"),
            &mut n.transition,
            &[
                (Transition::None, tr!("settings-none")),
                (Transition::Fade, tr!("settings-fade")),
                (Transition::SlideFade, tr!("settings-slide-and-fade")),
            ],
        );
        ui.add_enabled_ui(n.transition != Transition::None, |ui| {
            number(
                ui,
                tr!("settings-duration"),
                &mut n.transition_ms,
                0,
                i64::MAX as usize,
                " ms",
            );
        });
    });
}

fn advanced(ui: &mut Ui, c: &mut Config) {
    section(ui, tr!("settings-prefetch"));
    group(ui, |ui| {
        let initial = c.prefetch.for_editor();
        let mut counts = initial.clone();
        number(
            ui,
            tr!("settings-previous-images"),
            &mut counts.previous,
            0,
            PREFETCH_LIMIT - counts.next,
            "",
        );
        // DragValue applies keyboard increments after its initial range check.
        counts.previous = counts.previous.min(PREFETCH_LIMIT - counts.next);
        number(
            ui,
            tr!("settings-next-images"),
            &mut counts.next,
            0,
            PREFETCH_LIMIT - counts.previous,
            "",
        );
        counts.next = counts.next.min(PREFETCH_LIMIT - counts.previous);
        if counts != initial {
            c.prefetch = counts;
        }

        static LIMIT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            use r9view::i18n::LOADER;
            i18n_embed_fl::fl!(LOADER, "settings-prefetch-limit", limit = PREFETCH_LIMIT)
        });
        ui.weak(LIMIT.as_str());
    });
    section(ui, tr!("settings-memory-limits"));
    group(ui, |ui| {
        let m = &mut c.memory;
        let max = usize::MAX / MIB;
        number(ui, tr!("settings-image-cache"), &mut m.image_cache_mib, 0, max, " MiB");
        number(
            ui,
            tr!("settings-animation-cache"),
            &mut m.animation_cache_mib,
            0,
            max,
            " MiB",
        );
        number(ui, tr!("settings-single-frame"), &mut m.max_frame_mib, 1, max, " MiB");
        number(
            ui,
            tr!("settings-jpeg-xl-decoder"),
            &mut m.jxl_decoder_mib,
            1,
            max,
            " MiB",
        );
        number(ui, tr!("settings-svg-input"), &mut m.max_svg_mib, 1, max, " MiB");
    });
}
