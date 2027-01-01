// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use egui::Button;
use egui::Layout;
use egui::Rect;
use egui::Ui;
use egui::UiBuilder;
use egui::pos2;
use egui::vec2;
use i18n_embed_fl::fl;
use winit::window::Theme;

use super::paint;
use crate::config::keymap;
use crate::i18n::LOADER;
use crate::render::Orientation;
use crate::render::Transform;
use crate::view::Filter;
use crate::view::Scale;
use crate::view::ScaleFilters;
use crate::view::ViewMode;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Open,
    Copy,
    SaveAs,
    ShowInFolder,
    Previous,
    Next,
    Transform(Transform),
    ResetEdits,
    GeneralSettings,
    KeyBindings,
    Mode(ViewMode),
    Filter(Scale, Filter),
}

impl Action {
    pub fn keeps_menu_open(self) -> bool {
        matches!(
            self,
            Self::Previous | Self::Next | Self::Transform(_) | Self::ResetEdits
        )
    }
}

const WIDTH: f64 = 248.;
const ROW: f64 = 32.;
const ROOT_H: f64 = top(KEY_BINDINGS) + ROW + 6.;
const SHOW_IN_FOLDER: usize = 2;
const NAVIGATION: usize = 3;
const ROTATE: usize = 4;
const FLIP: usize = 5;
const RESET: usize = 6;
const SAVE_AS: usize = 7;
const ZOOM: usize = 8;
const FIT_MODES: [ViewMode; 2] = [ViewMode::Fit, ViewMode::ShrinkOnly];
const ZOOM_GAP: f64 = 10.;
const GAP: f64 = 3.;
const UPSCALE: usize = 9;
const DOWNSCALE: usize = 10;
const GENERAL_SETTINGS: usize = 11;
const KEY_BINDINGS: usize = 12;
const ROOT_ROWS: usize = KEY_BINDINGS + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submenu {
    Zoom,
    Filters(Scale),
}

impl Submenu {
    fn at(row: usize) -> Option<Self> {
        match row {
            ZOOM => Some(Self::Zoom),
            UPSCALE => Some(Self::Filters(Scale::Up)),
            DOWNSCALE => Some(Self::Filters(Scale::Down)),
            _ => None,
        }
    }

    fn count(self) -> usize {
        match self {
            Self::Zoom => FIT_MODES.len() + 9,
            Self::Filters(_) => Filter::ALL.len(),
        }
    }

    fn height(self) -> f64 {
        self.row_top(self.count()) + 6.
    }

    fn row_top(self, i: usize) -> f64 {
        let start = match self {
            Self::Filters(_) => 6.,
            Self::Zoom if i < FIT_MODES.len() => 30.,
            Self::Zoom => 30. + ZOOM_GAP,
        };
        start + ROW * i as f64
    }

    fn top(self) -> f64 {
        top(match self {
            Self::Zoom => ZOOM,
            Self::Filters(Scale::Up) => UPSCALE,
            Self::Filters(Scale::Down) => DOWNSCALE,
        })
    }

    pub fn branch_rect(self) -> (u32, u32) {
        let scale = f64::from(crate::fonts::scale());
        ((self.top() * scale).round() as u32, (ROW * scale).round() as u32)
    }
}

pub fn zoom_options() -> impl Iterator<Item = (ViewMode, String)> {
    (0..Submenu::Zoom.count()).map(|i| {
        let mode = zoom_mode(i);
        // The combo box has no section heading to explain the two fit modes.
        let label = match mode {
            ViewMode::Fit => fl!(LOADER, "settings-zoom-fit-both"),
            ViewMode::ShrinkOnly => fl!(LOADER, "settings-zoom-fit-shrink"),
            _ => zoom_label(mode),
        };
        (mode, label)
    })
}

fn zoom_label(mode: ViewMode) -> String {
    match mode {
        ViewMode::Fit => fl!(LOADER, "menu-fit-both"),
        ViewMode::ShrinkOnly => fl!(LOADER, "menu-fit-shrink"),
        ViewMode::Actual => format!("{} (100%)", fl!(LOADER, "menu-actual")),
        ViewMode::Zoom(factor) => format!("{factor}00%"),
    }
}

fn zoom_mode(i: usize) -> ViewMode {
    if let Some(mode) = FIT_MODES.get(i) {
        *mode
    } else {
        ViewMode::from_digit((i - FIT_MODES.len() + 1) as u8).expect("valid zoom row")
    }
}

const fn top(i: usize) -> f64 {
    let sections = (i >= ROTATE) as u8 + (i >= ZOOM) as u8 + (i >= GENERAL_SETTINGS) as u8;
    30. + ROW * i as f64 + 34. * sections as f64
}

#[derive(Clone, Copy, PartialEq)]
struct Panel {
    x: f64,
    y: f64,
}

// Native input arrives in panel coordinates. Share the widget bounds with
// the keyboard and pointer navigation across the two independent surfaces.
fn row_rect(i: usize, submenu: Option<Submenu>) -> Rect {
    let y = submenu.map_or_else(|| top(i), |s| s.row_top(i));
    Rect::from_min_size(pos2(6., y as f32), vec2(WIDTH as f32 - 12., ROW as f32))
}

fn tool_rect(row: usize, column: usize) -> Rect {
    let center = pos2(
        WIDTH as f32 - 26. - 36. * (1 - column) as f32,
        (top(row) + ROW / 2.) as f32,
    );
    Rect::from_center_size(center, vec2(32., 30.))
}

fn tool(row: usize, column: usize) -> Transform {
    match (row, column) {
        (ROTATE, 0) => Transform::RotateLeft,
        (ROTATE, 1) => Transform::RotateRight,
        (FLIP, 0) => Transform::FlipHorizontal,
        (FLIP, 1) => Transform::FlipVertical,
        _ => unreachable!(),
    }
}

#[derive(Clone, Copy, Hash)]
enum Icon {
    Previous,
    Next,
    Tool(Transform),
    ChevronLeft,
    ChevronRight,
}

fn tool_icon(row: usize, column: usize) -> Icon {
    match (row, column) {
        (NAVIGATION, 0) => Icon::Previous,
        (NAVIGATION, 1) => Icon::Next,
        _ => Icon::Tool(tool(row, column)),
    }
}

fn icon_image(icon: Icon, size: u32) -> egui::ColorImage {
    use resvg::tiny_skia;
    use resvg::usvg;
    let svg: &[u8] = match icon {
        Icon::Previous => include_bytes!("../../assets/tabler-icons/arrow-narrow-left.svg"),
        Icon::Next => include_bytes!("../../assets/tabler-icons/arrow-narrow-right.svg"),
        Icon::ChevronLeft => include_bytes!("../../assets/tabler-icons/chevron-left.svg"),
        Icon::ChevronRight => include_bytes!("../../assets/tabler-icons/chevron-right.svg"),
        Icon::Tool(Transform::RotateLeft) => include_bytes!("../../assets/tabler-icons/rotate.svg"),
        Icon::Tool(Transform::RotateRight) => include_bytes!("../../assets/tabler-icons/rotate-clockwise.svg"),
        Icon::Tool(Transform::FlipHorizontal) => include_bytes!("../../assets/tabler-icons/arrows-horizontal.svg"),
        Icon::Tool(Transform::FlipVertical) => include_bytes!("../../assets/tabler-icons/arrows-vertical.svg"),
    };
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .expect("invalid embedded Tabler icon");
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("invalid menu icon size");
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // A white mask lets egui tint the same texture for every theme and button state.
    egui::ColorImage {
        size: [size as usize; 2],
        source_size: egui::Vec2::splat(size as f32),
        pixels: pixmap
            .pixels()
            .iter()
            .map(|p| egui::Color32::from_white_alpha(p.alpha()))
            .collect(),
    }
}

fn paint_icon(painter: &egui::Painter, center: egui::Pos2, icon: Icon, color: egui::Color32) {
    let ctx = painter.ctx();
    let points = match icon {
        Icon::Previous | Icon::Next | Icon::Tool(_) => 20.,
        Icon::ChevronLeft | Icon::ChevronRight => 16.,
    };
    let size = (points * painter.pixels_per_point()).round().max(1.) as u32;
    let id = egui::Id::new(("tabler", icon));
    let texture = ctx
        .data(|data| data.get_temp::<egui::TextureHandle>(id))
        .filter(|texture| texture.size() == [size as usize; 2])
        .unwrap_or_else(|| {
            let texture = ctx.load_texture("tabler", icon_image(icon, size), egui::TextureOptions::LINEAR);
            ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
            texture
        });
    let rect = Rect::from_center_size(center, vec2(points, points));
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        color,
    );
}

impl Panel {
    fn row(self, pos: (f64, f64), scale: f64, submenu: Option<Submenu>) -> Option<usize> {
        let x = (pos.0 - self.x) / scale;
        let y = (pos.1 - self.y) / scale;
        let count = submenu.map_or(ROOT_ROWS, Submenu::count);
        (0..count).find(|&i| row_rect(i, submenu).contains(pos2(x as f32, y as f32)))
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Navigation {
    pub previous: bool,
    pub next: bool,
}

#[derive(Clone, PartialEq)]
pub struct Menu {
    root: Panel,
    child: Panel,
    scale: f64,
    device_scale: f64,
    image_enabled: bool,
    edited: bool,
    pub navigation: Navigation,
    parent_row: Option<usize>,
    tool_column: Option<usize>,
    expanded: Option<Submenu>,
    bottom: f64,
    child_row: Option<usize>,
}

impl Menu {
    fn enabled_columns(&self, row: usize) -> [bool; 2] {
        match row {
            NAVIGATION => [self.navigation.previous, self.navigation.next],
            ROTATE | FLIP => [self.image_enabled; 2],
            _ => [false; 2],
        }
    }

    // Independent popup surfaces have their own local coordinate spaces.
    pub fn popup(device_scale: f64) -> Self {
        let scale = device_scale * f64::from(crate::fonts::scale());
        Self {
            device_scale,
            root: Panel { x: 0., y: 0. },
            child: Panel {
                x: WIDTH * scale,
                y: 0.,
            },
            scale,
            image_enabled: true,
            edited: false,
            navigation: Navigation {
                previous: true,
                next: true,
            },
            parent_row: None,
            tool_column: None,
            expanded: None,
            bottom: 0.,
            child_row: None,
        }
    }

    pub fn set_image_enabled(&mut self, enabled: bool) {
        self.image_enabled = enabled;
        if !enabled {
            self.edited = false;
        }
    }

    pub fn set_orientation(&mut self, orientation: Orientation) {
        self.edited = self.image_enabled && orientation != Orientation::default();
    }

    pub fn panel_size(submenu: Option<Submenu>) -> (u32, u32) {
        let scale = f64::from(crate::fonts::scale());
        (
            (WIDTH * scale).round() as u32,
            (submenu.map_or(ROOT_H, Submenu::height) * scale).round() as u32,
        )
    }

    pub fn submenu(&self) -> Option<Submenu> {
        self.expanded
    }

    pub fn expanded(&self) -> bool {
        self.expanded.is_some()
    }

    fn expand(&mut self, submenu: Option<Submenu>) {
        self.expanded = submenu;
        if let Some(submenu) = submenu {
            self.child.y =
                (self.root.y + submenu.top() * self.scale).min((self.bottom - submenu.height() * self.scale).max(0.));
        }
    }

    pub fn panel_point(&mut self, child: bool, x: f64, y: f64) -> bool {
        let panel = if child { self.child } else { self.root };
        let pos = (panel.x + x * self.device_scale, panel.y + y * self.device_scale);
        self.point(pos);
        !child && self.keeps_open(pos)
    }

    pub fn open(cursor: (f64, f64), size: (u32, u32), device_scale: f64) -> Self {
        let scale = device_scale * f64::from(crate::fonts::scale());
        let (w, h) = (size.0.max(1) as f64, size.1.max(1) as f64);
        // Both branches need a horizontal pointer path that doesn't cross
        // another parent row. Reserve space for the taller child.
        let height = Submenu::Zoom
            .height()
            .max(Submenu::Filters(Scale::Up).height())
            .max(ROOT_H);
        let scale = scale.min(w / (2. * WIDTH + GAP)).min(h / height);
        let pw = WIDTH * scale;
        let gap = GAP * scale;
        let mut root = Panel {
            x: cursor.0.clamp(0., (w - pw).max(0.)),
            y: cursor.1.clamp(0., (h - ROOT_H * scale).max(0.)),
        };
        let right = root.x + 2. * pw + gap <= w || root.x < pw + gap && root.x + pw / 2. <= w / 2.;
        let x = if right {
            root.x = root.x.min((w - 2. * pw - gap).max(0.));
            root.x + pw + gap
        } else {
            root.x = root.x.max(pw + gap);
            root.x - pw - gap
        };
        // A subpixel panel still occupies at least one physical pixel.
        root.x = root.x.min(w - 1.);
        root.y = root.y.min(h - 1.);
        Self {
            root,
            child: Panel { x, y: 0. },
            bottom: h,
            scale,
            ..Self::popup(device_scale)
        }
    }

    pub fn origin(&self) -> [u32; 2] {
        let p = if self.expanded() { self.child } else { self.root };
        [self.root.x.min(p.x).round() as u32, self.root.y.min(p.y).round() as u32]
    }

    pub fn size(&self) -> (u32, u32) {
        let [x, y] = self.origin();
        let mut right = self.root.x + WIDTH * self.scale;
        let mut bottom = self.root.y + ROOT_H * self.scale;
        if let Some(submenu) = self.expanded {
            right = right.max(self.child.x + WIDTH * self.scale);
            bottom = bottom.max(self.child.y + submenu.height() * self.scale);
        }
        (
            ((right.round() as u32) - x).max(1),
            ((bottom.round() as u32) - y).max(1),
        )
    }

    pub fn point(&mut self, pos: (f64, f64)) -> bool {
        let prev = (self.parent_row, self.expanded, self.child_row, self.tool_column);
        self.tool_column = None;
        self.child_row = None;
        if let Some(i) = self.root.row(pos, self.scale, None) {
            if matches!(i, NAVIGATION | ROTATE | FLIP) {
                let local = pos2(
                    ((pos.0 - self.root.x) / self.scale) as f32,
                    ((pos.1 - self.root.y) / self.scale) as f32,
                );
                self.tool_column = (0..2).find(|&column| tool_rect(i, column).contains(local));
            }
            self.parent_row = Some(i);
            self.expand(Submenu::at(i));
        } else if self.expanded() {
            // Keep the submenu open while crossing the gap between panels.
            self.child_row = self.child.row(pos, self.scale, self.expanded);
        } else {
            self.parent_row = None;
        }
        prev != (self.parent_row, self.expanded, self.child_row, self.tool_column)
    }

    pub fn keeps_open(&self, pos: (f64, f64)) -> bool {
        self.root.row(pos, self.scale, None).is_some_and(|row| {
            Submenu::at(row).is_some()
                || (matches!(row, RESET | SAVE_AS) && !self.edited)
                || (row == NAVIGATION && self.selected().is_none())
        })
    }

    pub fn horizontal(&mut self, right: bool) -> bool {
        if let Some(row @ (NAVIGATION | ROTATE | FLIP)) = self.parent_row {
            let column = usize::from(right);
            if self.enabled_columns(row)[column] {
                self.tool_column = Some(column);
            }

            true
        } else if right {
            self.enter()
        } else {
            self.back()
        }
    }

    pub fn enter(&mut self) -> bool {
        let Some(submenu) = self.parent_row.and_then(Submenu::at) else {
            return false;
        };
        self.expand(Some(submenu));
        self.child_row.get_or_insert(0);
        true
    }

    pub fn back(&mut self) -> bool {
        let was = self.expanded.take().is_some();
        self.child_row = None;
        was
    }

    pub fn step(&mut self, down: bool) {
        let (row, n) = if let Some(submenu) = self.expanded {
            (self.child_row, submenu.count())
        } else {
            (self.parent_row, ROOT_ROWS)
        };
        let mut next = match (row, down) {
            (Some(i), _) => i,
            (None, true) => n - 1,
            (None, false) => 0,
        };
        loop {
            next = if down { (next + 1) % n } else { (next + n - 1) % n };
            if self.expanded.is_some() {
                self.child_row = Some(next);
                break;
            }

            self.tool_column = match next {
                1 | SHOW_IN_FOLDER if !self.image_enabled => continue,
                RESET | SAVE_AS if !self.edited => continue,
                NAVIGATION | ROTATE | FLIP => {
                    let enabled = self.enabled_columns(next);
                    let preferred = self.tool_column.unwrap_or(0);
                    if enabled[preferred] {
                        Some(preferred)
                    } else if enabled[1 - preferred] {
                        Some(1 - preferred)
                    } else {
                        continue;
                    }
                }
                _ => None,
            };
            self.parent_row = Some(next);
            break;
        }
    }

    pub fn selected(&self) -> Option<Action> {
        match self.parent_row? {
            0 => Some(Action::Open),
            1 => self.image_enabled.then_some(Action::Copy),
            SHOW_IN_FOLDER => self.image_enabled.then_some(Action::ShowInFolder),
            NAVIGATION => match self.tool_column? {
                0 => self.navigation.previous.then_some(Action::Previous),
                _ => self.navigation.next.then_some(Action::Next),
            },
            row @ (ROTATE | FLIP) if self.image_enabled => Some(Action::Transform(tool(row, self.tool_column?))),
            SAVE_AS => self.edited.then_some(Action::SaveAs),
            RESET => self.edited.then_some(Action::ResetEdits),
            GENERAL_SETTINGS => Some(Action::GeneralSettings),
            KEY_BINDINGS => Some(Action::KeyBindings),
            ZOOM => self.child_row.map(|i| Action::Mode(zoom_mode(i))),
            UPSCALE | DOWNSCALE => {
                let Submenu::Filters(scale) = self.expanded? else {
                    return None;
                };
                self.child_row.map(|i| Action::Filter(scale, Filter::ALL[i]))
            }
            _ => None,
        }
    }

    pub fn panel_pixel_size(&self, child: bool) -> (u32, u32) {
        let (w, h) = Self::panel_size(if child { self.expanded } else { None });
        let px = |v| (v as f64 * self.device_scale).round() as u32;
        (px(w), px(h))
    }

    pub(crate) fn scale(&self) -> f32 {
        self.scale as f32
    }
}

#[derive(PartialEq)]
pub struct Frame {
    pub menu: Menu,
    pub mode: ViewMode,
    pub scale_filters: ScaleFilters,
    pub active: Option<Scale>,
    pub theme: Theme,
}

impl Frame {
    pub(crate) fn show(&self, ctx: &egui::Context, native: Option<(bool, bool)>) {
        let menu = &self.menu;
        let mut ui = Ui::new(ctx.clone(), egui::Id::new("menu"), UiBuilder::new());
        *ui.visuals_mut() = match self.theme {
            Theme::Dark => egui::Visuals::dark(),
            Theme::Light => egui::Visuals::light(),
        };
        ui.style_mut().override_font_id = Some(egui::FontId::proportional(14.));
        if let Some((child, left)) = native {
            self.panel(&mut ui, egui::Pos2::ZERO, child, left);
        } else {
            let position = |p: Panel| pos2(p.x as f32, p.y as f32) / menu.scale();
            let left = menu.child.x < menu.root.x;
            self.panel(&mut ui, position(menu.root), false, left);
            if menu.expanded() {
                self.panel(&mut ui, position(menu.child), true, left);
            }
        }
    }

    fn panel(&self, ui: &mut Ui, at: egui::Pos2, child: bool, left: bool) {
        let submenu = if child { self.menu.submenu() } else { None };
        let (w, h) = (WIDTH, submenu.map_or(ROOT_H, Submenu::height));
        let bounds = Rect::from_min_size(at, vec2(w as f32, h as f32));
        let mut ui = ui.new_child(UiBuilder::new().max_rect(bounds).id_salt(child));
        ui.set_clip_rect(bounds);
        let frame = egui::Frame::menu(ui.style())
            .inner_margin(0)
            .shadow(egui::Shadow::NONE)
            .corner_radius(10);
        ui.painter().add(frame.paint(bounds.shrink(frame.stroke.width)));
        let muted = paint::palette(self.theme).muted;
        let mut section = |title: String, y: f32, separator: Option<f32>| {
            if let Some(separator) = separator {
                ui.put(
                    Rect::from_min_size(at + vec2(12., separator), vec2(w as f32 - 24., 2.)),
                    egui::Separator::default().horizontal().spacing(2.),
                );
            }

            let header = Rect::from_min_size(at + vec2(14., y), vec2(w as f32 - 28., 24.));
            let mut heading = ui.new_child(
                UiBuilder::new()
                    .max_rect(header)
                    .layout(Layout::left_to_right(egui::Align::Center)),
            );
            heading.style_mut().override_font_id = Some(egui::FontId::proportional(12.));
            heading.colored_label(muted, title);
        };
        match submenu {
            None => {
                for (row, title) in [
                    (0, fl!(LOADER, "menu-file")),
                    (ROTATE, fl!(LOADER, "menu-edit")),
                    (ZOOM, fl!(LOADER, "menu-view")),
                    (GENERAL_SETTINGS, fl!(LOADER, "menu-settings")),
                ] {
                    let y = top(row) as f32;
                    section(title, y - 26., (row != 0).then_some(y - 31.));
                }
            }
            Some(Submenu::Zoom) => {
                let y = Submenu::Zoom.row_top(FIT_MODES.len()) - ZOOM_GAP / 2.;
                section(fl!(LOADER, "menu-fit"), 3., Some(y as f32 - 1.));
            }
            Some(Submenu::Filters(_)) => {}
        }

        let hover = if child {
            self.menu.child_row
        } else {
            self.menu.parent_row
        };
        let mut row = |i| {
            let rect = row_rect(i, submenu).translate(at.to_vec2());
            if hover == Some(i)
                && (child
                    || !matches!(i, NAVIGATION | ROTATE | FLIP) && (!matches!(i, RESET | SAVE_AS) || self.menu.edited))
            {
                ui.painter().rect_filled(rect, 5., ui.visuals().selection.bg_fill);
            }
            let mut row = ui.new_child(
                UiBuilder::new()
                    .max_rect(rect.shrink2(vec2(8., 0.)))
                    .layout(Layout::left_to_right(egui::Align::Center)),
            );
            row.spacing_mut().button_padding = egui::Vec2::ZERO;
            row.spacing_mut().interact_size = row.available_size();
            row
        };

        // The native grabs deliver presses and keys to the window. It activates
        // the selected row immediately, without waiting for a release event.
        if submenu == Some(Submenu::Zoom) {
            for i in 0..Submenu::Zoom.count() {
                let mode = zoom_mode(i);
                let label = zoom_label(mode);
                let map = keymap::get();
                let shortcut = map.primary(keymap::Action::Mode(mode));
                let mut item = row(i);
                item.spacing_mut().interact_size.x = 0.;
                item.add(egui::RadioButton::new(self.mode == mode, label));
                if !shortcut.is_empty() {
                    item.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.colored_label(muted, shortcut);
                    });
                }
            }
        } else if let Some(Submenu::Filters(scale)) = submenu {
            let selected = self.scale_filters.get(scale);
            for (i, filter) in Filter::ALL.into_iter().enumerate() {
                row(i).add(egui::RadioButton::new(selected == filter, filter.to_string()));
            }
        } else {
            let button = |label, key: &str| {
                // Without a shortcut egui centers the label inside the button.
                let width = if key.is_empty() { 0. } else { WIDTH as f32 - 28. };
                Button::new(label)
                    .frame(false)
                    .shortcut_text(egui::RichText::new(key).color(muted))
                    .min_size(vec2(width, ROW as f32))
            };
            row(0).add(button(
                fl!(LOADER, "menu-open"),
                keymap::get().primary(keymap::Action::Open),
            ));
            row(1).add_enabled(
                self.menu.image_enabled,
                button(fl!(LOADER, "menu-copy"), keymap::get().primary(keymap::Action::Copy)),
            );
            row(SHOW_IN_FOLDER).add_enabled(
                self.menu.image_enabled,
                button(
                    fl!(LOADER, "menu-show-in-folder"),
                    keymap::get().primary(keymap::Action::ShowInFolder),
                ),
            );
            for (i, label) in [
                (NAVIGATION, fl!(LOADER, "menu-navigation")),
                (ROTATE, fl!(LOADER, "menu-rotate")),
                (FLIP, fl!(LOADER, "menu-flip")),
            ] {
                let mut item = row(i);
                let columns = self.menu.enabled_columns(i);
                item.add_enabled(columns.contains(&true), Button::new(label).frame(false));
                for (column, enabled) in columns.into_iter().enumerate() {
                    let rect = tool_rect(i, column).translate(at.to_vec2());
                    let selected = enabled && hover == Some(i) && self.menu.tool_column == Some(column);
                    let color = if selected {
                        item.painter().rect_filled(rect, 5., item.visuals().selection.bg_fill);
                        item.visuals().selection.stroke.color
                    } else if enabled {
                        item.visuals().text_color()
                    } else {
                        item.visuals().weak_text_color()
                    };
                    paint_icon(item.painter(), rect.center(), tool_icon(i, column), color);
                }
            }

            row(RESET).add_enabled(
                self.menu.edited,
                button(
                    fl!(LOADER, "menu-reset"),
                    keymap::get().primary(keymap::Action::ResetEdits),
                ),
            );

            row(SAVE_AS).add_enabled(
                self.menu.edited,
                button(
                    fl!(LOADER, "menu-save-as"),
                    keymap::get().primary(keymap::Action::SaveAs),
                ),
            );

            let chevron = if left { Icon::ChevronLeft } else { Icon::ChevronRight };
            for (i, label) in [
                (ZOOM, fl!(LOADER, "menu-zoom")),
                (UPSCALE, fl!(LOADER, "menu-upscale-filter")),
                (DOWNSCALE, fl!(LOADER, "menu-downscale-filter")),
            ] {
                let mut item = row(i);
                let center = item.max_rect().right_center() - vec2(6., 0.);
                item.spacing_mut().interact_size.x = 0.;
                item.add(Button::new(label).frame(false));
                if self
                    .active
                    .is_some_and(|scale| Submenu::at(i) == Some(Submenu::Filters(scale)))
                {
                    item.painter().text(
                        center - vec2(14., 0.),
                        egui::Align2::RIGHT_CENTER,
                        keymap::get().primary(keymap::Action::Filter),
                        egui::FontId::proportional(14.),
                        muted,
                    );
                }

                paint_icon(item.painter(), center, chevron, muted);
            }

            row(GENERAL_SETTINGS).add(button(fl!(LOADER, "menu-general"), ""));
            row(KEY_BINDINGS).add(button(fl!(LOADER, "menu-key-bindings"), ""));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_center(row: usize) -> f64 {
        top(row) + ROW / 2.
    }

    #[test]
    fn native_panels_use_local_coordinates_at_full_scale() {
        for scale in [1., 1.25, 2.] {
            let mut menu = Menu::popup(scale);
            assert!(menu.panel_point(false, 50., row_center(UPSCALE)));
            assert!(menu.expanded());
            menu.panel_point(true, 50., 86.);
            assert_eq!(menu.selected(), Some(Action::Filter(Scale::Up, Filter::Area)));
            menu.panel_point(false, 60., row_center(1));
            assert!(!menu.expanded());
            assert_eq!(menu.selected(), Some(Action::Copy));
        }
    }

    #[test]
    fn switch_native_submenus_and_select_each_zoom() {
        for scale in [1., 1.25, 1.5, 2.] {
            let mut menu = Menu::popup(scale);
            assert!(menu.panel_point(false, 50., row_center(ZOOM)));
            assert_eq!(menu.submenu(), Some(Submenu::Zoom));
            menu.panel_point(true, 50., 46.);
            assert_eq!(menu.selected(), Some(Action::Mode(ViewMode::Fit)));
            menu.panel_point(true, 50., 78.);
            assert_eq!(menu.selected(), Some(Action::Mode(ViewMode::ShrinkOnly)));
            menu.panel_point(true, 50., 99.);
            assert_eq!(menu.selected(), None);
            for digit in 1..=9 {
                menu.panel_point(true, 165., 120. + 32. * f64::from(digit - 1));
                assert_eq!(menu.selected(), ViewMode::from_digit(digit).map(Action::Mode));
            }
            assert!(menu.panel_point(false, 50., row_center(UPSCALE)));
            assert_eq!(menu.submenu(), Some(Submenu::Filters(Scale::Up)));
            assert_eq!(menu.selected(), None);
            menu.panel_point(true, 50., 86.);
            assert_eq!(menu.selected(), Some(Action::Filter(Scale::Up, Filter::Area)));
            assert!(menu.panel_point(false, 50., row_center(DOWNSCALE)));
            assert_eq!(menu.selected(), None);
            menu.panel_point(true, 50., 86.);
            assert_eq!(menu.selected(), Some(Action::Filter(Scale::Down, Filter::Area)));
        }
    }

    #[test]
    fn submenu_hit_testing() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for cursor in [(0., 0.), (799., 599.), (400., 300.)] {
                let mut m = Menu::open(cursor, (800, 600), scale);
                let scale = m.scale;
                let at = |panel: Panel, y: f64| (panel.x + 70. * scale, panel.y + y * scale);
                let parent = m.root;
                assert!(!m.expanded());
                m.point(at(parent, 16.));
                assert_eq!(m.selected(), None);
                m.point(at(parent, row_center(0)));
                assert_eq!(m.selected(), Some(Action::Open));
                m.point(at(parent, row_center(1)));
                assert_eq!(m.selected(), Some(Action::Copy));
                m.set_image_enabled(false);
                assert_eq!(m.selected(), None);
                m.point(at(parent, row_center(SHOW_IN_FOLDER)));
                assert_eq!(m.selected(), None);
                m.set_image_enabled(true);
                assert_eq!(m.selected(), Some(Action::ShowInFolder));
                m.point(at(parent, row_center(NAVIGATION)));
                assert_eq!(m.selected(), None);
                m.point((parent.x + 186. * scale, parent.y + row_center(NAVIGATION) * scale));
                assert_eq!(m.selected(), Some(Action::Previous));
                m.point((parent.x + 222. * scale, parent.y + row_center(NAVIGATION) * scale));
                assert_eq!(m.selected(), Some(Action::Next));
                m.point(at(parent, top(ROTATE) - 16.));
                assert_eq!(m.selected(), None);
                m.point((parent.x + 222. * scale, parent.y + row_center(ROTATE) * scale));
                assert_eq!(m.selected(), Some(Action::Transform(Transform::RotateRight)));
                m.point((parent.x + 186. * scale, parent.y + row_center(FLIP) * scale));
                assert_eq!(m.selected(), Some(Action::Transform(Transform::FlipHorizontal)));
                m.point(at(parent, top(SAVE_AS) + ROW / 2.));
                assert_eq!(m.selected(), None);
                m.point(at(parent, row_center(ZOOM)));
                assert_eq!(m.submenu(), Some(Submenu::Zoom));
                m.point(at(parent, row_center(UPSCALE)));
                assert_eq!(m.submenu(), Some(Submenu::Filters(Scale::Up)));
                assert!(m.selected().is_none());
                let [x, y] = m.origin();
                let (w, h) = m.size();
                assert!(x + w <= 800 && y + h <= 600);
                let child = m.child;
                m.point((child.x + scale, child.y + scale));
                assert!(m.expanded());
                for (i, f) in Filter::ALL.iter().enumerate() {
                    m.point(at(child, 22. + 32. * i as f64));
                    assert_eq!(m.selected(), Some(Action::Filter(Scale::Up, *f)));
                }
                m.point(at(parent, row_center(1)));
                assert!(!m.expanded());
                m.point(at(child, 22.));
                assert_eq!(m.selected(), None);
            }
        }
    }

    #[test]
    fn skip_image_actions_on_empty_window() {
        let mut menu = Menu::popup(1.);
        menu.set_image_enabled(false);
        menu.navigation = Navigation::default();
        menu.step(true);
        menu.step(true);
        assert!(menu.enter());
        assert_eq!(menu.submenu(), Some(Submenu::Zoom));
        assert!(menu.back());
        menu.step(false);
        assert_eq!(menu.selected(), Some(Action::Open));
    }

    #[test]
    fn navigation_stays_open_at_folder_boundaries() {
        let mut menu = Menu::popup(1.);
        for (x, action) in [(222., Action::Next), (186., Action::Previous)] {
            assert!(!menu.panel_point(false, x, row_center(NAVIGATION)));
            assert_eq!(menu.selected(), Some(action));
            assert!(action.keeps_menu_open());
            menu.navigation = Navigation {
                previous: action == Action::Next,
                next: action == Action::Previous,
            };
            assert!(menu.panel_point(false, x, row_center(NAVIGATION)));
            assert_eq!(menu.selected(), None);
        }

        assert!(!Action::Open.keeps_menu_open());
    }

    #[test]
    fn disabled_navigation_skips_pointer_and_keyboard_selection() {
        let mut menu = Menu::popup(1.);
        menu.navigation.previous = false;
        menu.panel_point(false, 186., row_center(NAVIGATION));
        assert_eq!(menu.selected(), None);
        menu.step(false);
        menu.step(true);
        assert!(menu.horizontal(false));
        assert_eq!(menu.selected(), Some(Action::Next));
        menu.step(false);
        assert_eq!(menu.selected(), Some(Action::ShowInFolder));
        menu.navigation = Navigation {
            previous: true,
            next: false,
        };
        menu.step(true);
        assert_eq!(menu.selected(), Some(Action::Previous));
        menu.step(true);
        assert_eq!(menu.selected(), Some(Action::Transform(Transform::RotateLeft)));
        menu.step(true);
        assert_eq!(menu.selected(), Some(Action::Transform(Transform::FlipHorizontal)));
        menu.step(true);
        assert!(menu.enter());
        assert_eq!(menu.submenu(), Some(Submenu::Zoom));
    }

    #[test]
    fn chevron_tips_point_toward_the_submenu() {
        for size in [16, 20, 24, 32] {
            let mid = size as usize / 2;
            for (icon, left) in [(Icon::ChevronLeft, true), (Icon::ChevronRight, false)] {
                let image = icon_image(icon, size);
                let row = image.pixels.chunks_exact(size as usize).nth(mid).unwrap();
                let (lhs, rhs) = row.split_at(mid);
                assert_eq!(lhs.iter().any(|p| p.a() > 0), left);
                assert_eq!(rhs.iter().any(|p| p.a() > 0), !left);
            }
        }
    }

    #[test]
    fn toolbar_icons_have_distinct_alpha_masks() {
        for size in [20, 25, 30, 40] {
            for row in [NAVIGATION, ROTATE, FLIP] {
                let icons = [0, 1].map(|column| icon_image(tool_icon(row, column), size));
                assert_ne!(icons[0].pixels, icons[1].pixels);
                for icon in icons {
                    assert_eq!(icon.size, [size as usize; 2]);
                    assert!(icon.pixels.iter().any(|p| p.a() == 0));
                    assert!(icon.pixels.iter().any(|p| p.a() > 200));
                }
            }
        }
    }

    #[test]
    fn transform_buttons_have_independent_targets() {
        for scale in [1., 1.5, 2.] {
            let mut menu = Menu::popup(scale);
            for row in [ROTATE, FLIP] {
                let y = row_center(row);
                menu.panel_point(false, 42., y);
                assert_eq!(menu.selected(), None);
                for (column, x) in [186., 222.].into_iter().enumerate() {
                    menu.panel_point(false, x, y);
                    assert_eq!(menu.selected(), Some(Action::Transform(tool(row, column))));
                    menu.set_image_enabled(false);
                    assert_eq!(menu.selected(), None);
                    menu.set_image_enabled(true);
                }
            }
        }
    }

    #[test]
    fn reset_and_save_as_track_the_current_orientation() {
        let mut menu = Menu::popup(1.);
        let mut orientation = Orientation::default();
        for op in [
            Transform::RotateRight,
            Transform::RotateLeft,
            Transform::FlipVertical,
            Transform::FlipVertical,
        ] {
            orientation.apply(op);
            menu.set_orientation(orientation);
            let edited = orientation != Orientation::default();
            for (row, action) in [(RESET, Action::ResetEdits), (SAVE_AS, Action::SaveAs)] {
                assert_eq!(menu.panel_point(false, 50., top(row) + ROW / 2.), !edited);
                assert_eq!(menu.selected(), edited.then_some(action));
            }
        }

        orientation.apply(Transform::FlipHorizontal);
        menu.set_orientation(orientation);
        menu.step(false);
        assert_eq!(menu.selected(), Some(Action::ResetEdits));
        menu.step(true);
        assert_eq!(menu.selected(), Some(Action::SaveAs));
        menu.set_orientation(Orientation::default());
        assert_eq!(menu.selected(), None);
        menu.step(true);
        assert!(menu.enter());
        assert_eq!(menu.submenu(), Some(Submenu::Zoom));
    }

    #[test]
    fn keyboard_navigation() {
        let mut m = Menu::open((0., 0.), (800, 600), 1.);
        m.step(true);
        assert_eq!(m.selected(), Some(Action::Open));
        assert!(!m.enter());
        m.step(true);
        assert_eq!(m.selected(), Some(Action::Copy));
        m.step(true);
        assert_eq!(m.selected(), Some(Action::ShowInFolder));
        m.step(true);
        assert_eq!(m.selected(), Some(Action::Previous));
        assert!(m.horizontal(true));
        assert_eq!(m.selected(), Some(Action::Next));
        m.step(true);
        assert!(m.horizontal(true));
        assert_eq!(m.selected(), Some(Action::Transform(Transform::RotateRight)));
        m.step(true);
        assert_eq!(m.selected(), Some(Action::Transform(Transform::FlipVertical)));
        assert!(m.horizontal(false));
        assert_eq!(m.selected(), Some(Action::Transform(Transform::FlipHorizontal)));
        m.step(true);
        assert!(m.enter());
        assert_eq!(m.selected(), Some(Action::Mode(ViewMode::Fit)));
        m.step(true);
        assert_eq!(m.selected(), Some(Action::Mode(ViewMode::ShrinkOnly)));
        m.step(true);
        for digit in 1..=9 {
            assert_eq!(m.selected(), ViewMode::from_digit(digit).map(Action::Mode));
            m.step(true);
        }
        assert_eq!(m.selected(), Some(Action::Mode(ViewMode::Fit)));
        assert!(m.back());
        m.step(true);
        assert!(m.enter());
        assert_eq!(m.selected(), Some(Action::Filter(Scale::Up, Filter::Nearest)));
        m.step(false);
        assert_eq!(m.selected(), Some(Action::Filter(Scale::Up, Filter::Lanczos3)));
        m.step(true);
        assert!(m.back());
        m.step(true);
        assert!(m.enter());
        assert_eq!(m.selected(), Some(Action::Filter(Scale::Down, Filter::Nearest)));
        assert!(m.back());
        m.step(false);
        assert_eq!(m.selected(), None);
        assert!(!m.back());
        m.step(false);
        assert_eq!(m.selected(), None);
        m.step(false);
        assert_eq!(m.selected(), Some(Action::Transform(Transform::FlipHorizontal)));
        m.step(false);
        assert_eq!(m.selected(), Some(Action::Transform(Transform::RotateLeft)));
        m.step(false);
        assert_eq!(m.selected(), Some(Action::Previous));
        m.step(false);
        assert_eq!(m.selected(), Some(Action::ShowInFolder));
        m.step(false);
        assert_eq!(m.selected(), Some(Action::Copy));
    }

    #[test]
    fn narrow_window_pointer_path() {
        for cursor_x in [0., 200.] {
            let mut m = Menu::open((cursor_x, 490.), (260, 500), 1.);
            for sub in [
                Submenu::Zoom,
                Submenu::Filters(Scale::Up),
                Submenu::Filters(Scale::Down),
            ] {
                let y = m.root.y + (sub.top() + 16.) * m.scale;
                let x = m.root.x + 60. * m.scale;
                let dx = m.child.x - m.root.x;
                for j in 0..=dx.abs().ceil() as usize {
                    m.point((x + dx.signum() * j as f64, y));
                    assert_eq!(m.submenu(), Some(sub));
                }
                m.point((
                    m.child.x + 60. * m.scale,
                    m.child.y + (sub.row_top(0) + ROW / 2.) * m.scale,
                ));
                assert!(m.selected().is_some());
            }
        }
    }

    #[test]
    fn settings_are_selectable_without_an_image() {
        let mut menu = Menu::popup(1.);
        menu.set_image_enabled(false);
        for (row, action) in [
            (GENERAL_SETTINGS, Action::GeneralSettings),
            (KEY_BINDINGS, Action::KeyBindings),
        ] {
            assert!(!menu.panel_point(false, 50., top(row) + ROW / 2.));
            assert_eq!(menu.selected(), Some(action));
            assert!(!menu.enter());
            assert!(!action.keeps_menu_open());
        }

        menu.step(true);
        assert_eq!(menu.selected(), Some(Action::Open));
        menu.step(false);
        assert_eq!(menu.selected(), Some(Action::KeyBindings));
        menu.step(false);
        assert_eq!(menu.selected(), Some(Action::GeneralSettings));
    }

    #[test]
    fn small_window() {
        for (w, h) in [(130, 120), (200, 500), (800, 180), (1, 1)] {
            let mut menu = Menu::open((10., 20.), (w, h), 2.);
            let [x, y] = menu.origin();
            let (mw, mh) = menu.size();
            assert!(x + mw <= w && y + mh <= h);
            for _ in DOWNSCALE..ROOT_ROWS {
                menu.step(false);
            }

            assert!(menu.enter());
            let [x, y] = menu.origin();
            let (mw, mh) = menu.size();
            assert!(x + mw <= w && y + mh <= h);
        }
    }
}
