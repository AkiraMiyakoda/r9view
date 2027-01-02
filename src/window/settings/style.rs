// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use egui::Align2;
use egui::Color32;
use egui::FontId;
use egui::Frame;
use egui::Margin;
use egui::Rect;
use egui::RichText;
use egui::Sense;
use egui::Stroke;
use egui::StrokeKind;
use egui::Ui;
use egui::vec2;

pub(super) const BUTTON_HEIGHT: f32 = 36.;

pub(super) struct Palette {
    pub canvas: Color32,
    pub rail: Color32,
    pub surface: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub selected: Color32,
    pub primary: Color32,
    pub track: Color32,
}

pub(super) fn palette(dark: bool) -> Palette {
    let rgb = Color32::from_rgb;
    if dark {
        Palette {
            canvas: rgb(25, 28, 35),
            rail: rgb(30, 34, 43),
            surface: rgb(36, 41, 51),
            border: rgb(58, 65, 80),
            text: rgb(237, 241, 250),
            muted: rgb(172, 184, 204),
            accent: rgb(155, 192, 255),
            selected: rgb(42, 63, 99),
            primary: rgb(54, 104, 219),
            track: rgb(92, 102, 122),
        }
    } else {
        Palette {
            canvas: rgb(248, 249, 252),
            rail: rgb(239, 243, 249),
            surface: Color32::WHITE,
            border: rgb(218, 225, 236),
            text: rgb(28, 39, 57),
            muted: rgb(84, 100, 124),
            accent: rgb(30, 82, 190),
            selected: rgb(216, 230, 255),
            primary: rgb(40, 92, 209),
            track: rgb(155, 167, 186),
        }
    }
}

pub(super) fn configure(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        for font in style.text_styles.values_mut() {
            font.size = font.size.max(14.);
        }

        let scroll = &mut style.spacing.scroll;
        scroll.floating = true;
        scroll.floating_allocated_width = 11.;
        scroll.floating_width = 4.;
        scroll.bar_width = 8.;
        scroll.foreground_color = true;
        scroll.dormant_handle_opacity = 0.35;
        scroll.active_handle_opacity = 0.55;
        style.spacing.button_padding = vec2(10., 5.);
        style.spacing.interact_size.y = 28.;
        style.spacing.item_spacing = vec2(8., 6.);
        let v = &mut style.visuals;
        let p = palette(v.dark_mode);
        v.panel_fill = p.canvas;
        v.window_fill = p.surface;
        v.extreme_bg_color = p.surface;

        v.selection.bg_fill = p.selected;
        v.selection.stroke = Stroke::new(1_f32, p.accent);
        v.window_stroke = Stroke::new(1_f32, p.border);
        v.widgets.noninteractive.fg_stroke.color = p.text;
        v.widgets.noninteractive.bg_stroke = v.window_stroke;
        for w in [
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = 6.into();
            w.expansion = 0.;
            w.fg_stroke.color = p.text;
            w.bg_fill = p.rail;
            w.weak_bg_fill = p.rail;
            w.bg_stroke = Stroke::new(1_f32, p.accent);
        }

        v.widgets.inactive.weak_bg_fill = p.canvas;
        v.widgets.inactive.bg_fill = p.canvas;
        v.widgets.inactive.bg_stroke.color = p.border;
    });
}

pub(super) fn bold(text: &str, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, r9view::fonts::bold()))
}

pub(super) fn group(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let p = palette(ui.visuals().dark_mode);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1_f32, p.border))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(14, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            content(ui);
        });
}

pub(super) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.);
    ui.label(bold(title, 14.));
}

pub(super) fn toggle(ui: &mut Ui, name: &str, value: &mut bool) {
    let p = palette(ui.visuals().dark_mode);
    let width = ui.available_width();
    let galley = ui.painter().layout(
        name.to_owned(),
        FontId::proportional(14.),
        p.text,
        (width - 48.).max(1.),
    );
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, (galley.size().y + 10.).max(38.)), Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }

    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *value, name));
    let center = rect.right_center() - vec2(17., 0.);
    let track = Rect::from_center_size(center, vec2(34., 20.));
    if response.has_focus() || response.hovered() {
        ui.painter()
            .rect_stroke(track.expand(2.), 12, Stroke::new(1_f32, p.accent), StrokeKind::Outside);
    }

    ui.painter()
        .galley(rect.left_center() - vec2(0., galley.size().y / 2.), galley, p.text);
    ui.painter()
        .rect_filled(track, 10, if *value { p.primary } else { p.track });
    ui.painter()
        .circle_filled(center + vec2(if *value { 7. } else { -7. }, 0.), 7., Color32::WHITE);
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
}

pub(super) fn sidebar(ui: &mut Ui, titles: &[&str], current: usize) -> usize {
    let p = palette(ui.visuals().dark_mode);
    let compact = ui.available_width() < 100.;
    if !compact {
        brand(ui, &p);
    }

    let mut page = current;
    for (i, &title) in titles.iter().enumerate() {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), BUTTON_HEIGHT), Sense::click());
        let selected = current == i;
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, title));
        if response.clicked() {
            page = i;
        }

        let painter = ui.painter();
        if selected || response.hovered() {
            painter.rect_filled(rect, 8, if selected { p.selected } else { p.surface });
        }

        if response.has_focus() {
            painter.rect_stroke(rect, 8, Stroke::new(1_f32, p.accent), StrokeKind::Inside);
        }

        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let center = if compact {
            rect.center()
        } else {
            rect.left_center() + vec2(19., 0.)
        };
        icon(painter, center, i, if selected { p.accent } else { p.muted });
        if compact {
            response.on_hover_text(title);
        } else {
            let font = if selected {
                FontId::new(14., r9view::fonts::bold())
            } else {
                FontId::proportional(14.)
            };
            painter.text(
                rect.left_center() + vec2(36., 0.),
                Align2::LEFT_CENTER,
                title,
                font,
                if selected { p.accent } else { p.text },
            );
        }
    }
    page
}

fn brand(ui: &mut Ui, p: &Palette) {
    let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::hover());
    let logo_id = egui::Id::new("r9view-logo");
    let logo = ui
        .ctx()
        .data(|data| data.get_temp::<egui::TextureHandle>(logo_id))
        .unwrap_or_else(|| {
            let pixels = crate::platform::icon_pixels().expect("embedded application icon");
            let size = [pixels.width() as usize, pixels.height() as usize];
            let image = egui::ColorImage::from_rgba_premultiplied(size, pixels.data());
            let texture = ui.ctx().load_texture("r9view", image, egui::TextureOptions::LINEAR);
            ui.ctx().data_mut(|data| data.insert_temp(logo_id, texture.clone()));
            texture
        });
    let painter = ui.painter();
    painter.image(
        logo.id(),
        Rect::from_center_size(header.left_center() + vec2(24., 0.), vec2(34., 34.)),
        Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
        Color32::WHITE,
    );
    painter.text(
        header.left_center() + vec2(48., -9.),
        Align2::LEFT_CENTER,
        "r9view",
        FontId::new(20., r9view::fonts::bold()),
        p.text,
    );
    let version = concat!("v", env!("CARGO_PKG_VERSION"));
    let bounds = painter.text(
        header.left_center() + vec2(48., 11.),
        Align2::LEFT_CENTER,
        version,
        FontId::proportional(13.),
        p.muted,
    );
    let response = ui
        .interact(bounds.expand(2.), ui.id().with("version"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr!("settings-copy"));
    if response.clicked() {
        ui.ctx().copy_text(version.to_owned());
    }

    ui.add_space(12.);
}

fn icon(p: &egui::Painter, center: egui::Pos2, page: usize, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    let at = |x, y| center + vec2(x, y);
    let line = |a, b| {
        p.line_segment([a, b], stroke);
    };
    let frame = |w, h| {
        p.rect_stroke(
            Rect::from_center_size(center, vec2(w, h)),
            2,
            stroke,
            StrokeKind::Middle,
        );
    };
    match page {
        0 => {
            for (x, y) in [(-3., -5.), (3., 0.), (-2., 5.)] {
                line(at(-8., y), at(x - 2., y));
                line(at(x + 2., y), at(8., y));
                p.circle_stroke(at(x, y), 1.8, stroke);
            }
        }
        1 => {
            p.rect_stroke(
                Rect::from_center_size(at(0., -2.), vec2(16., 11.)),
                2,
                stroke,
                StrokeKind::Middle,
            );
            line(at(0., 4.), at(0., 7.));
            line(at(-4., 7.), at(4., 7.));
        }
        2 => {
            for d in [-1., 1.] {
                line(at(-7. * d, -3. * d), at(7. * d, -3. * d));
                line(at(4. * d, -6. * d), at(7. * d, -3. * d));
                line(at(4. * d, 0.), at(7. * d, -3. * d));
            }
        }
        3 => {
            frame(17., 12.);
            for x in [-5., -1.7, 1.7, 5.] {
                p.circle_filled(at(x, -2.), 1., color);
            }
            line(at(-4., 2.), at(4., 2.));
        }
        _ => {
            frame(11., 11.);
            frame(5., 5.);
            for d in [-3., 0., 3.] {
                for edge in [-8., 8.] {
                    line(at(d, edge), at(d, edge * 0.7));
                    line(at(edge, d), at(edge * 0.7, d));
                }
            }
        }
    }
}
