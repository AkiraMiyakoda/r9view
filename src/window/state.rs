// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Persist window geometry and the last Open dialog directory.
use std::fs;
use std::io::Write;
use std::io::{self};
use std::path::Path;
use std::path::PathBuf;

use r9view::config::Window;
use r9view::status;
use toml_edit::DocumentMut;
use toml_edit::value;
use winit::dpi::LogicalSize;
use winit::dpi::PhysicalPosition;
use winit::dpi::PhysicalSize;
use winit::event_loop::ActiveEventLoop;

use super::Conditions;

#[derive(Debug, PartialEq)]
pub(super) struct State {
    size: LogicalSize<f64>,
    monitor: Option<String>,
    pub(super) open_directory: Option<PathBuf>,
    pub(super) maximized: bool,
}

fn path() -> Option<PathBuf> {
    r9view::system::state_dir().map(|p| p.join("window.toml"))
}

fn centered(
    origin: PhysicalPosition<i32>, screen: PhysicalSize<u32>, size: PhysicalSize<u32>,
) -> PhysicalPosition<i32> {
    PhysicalPosition::new(
        origin.x + (screen.width.saturating_sub(size.width) / 2) as i32,
        origin.y + (screen.height.saturating_sub(size.height) / 2) as i32,
    )
}

impl Default for State {
    fn default() -> Self {
        Self {
            size: LogicalSize::new(
                800.,
                600. + if r9view::config::get().view.show_status_bar {
                    f64::from(status::HEIGHT)
                } else {
                    0.
                },
            ),
            monitor: None,
            open_directory: None,
            maximized: false,
        }
    }
}

impl State {
    fn parse(text: &str) -> Option<Self> {
        Self::parse_with(text, &r9view::config::get().window)
    }

    fn parse_with(text: &str, options: &Window) -> Option<Self> {
        let doc = text.parse::<DocumentMut>().ok()?;
        if doc.is_empty() {
            return None;
        }
        let dimension = |key: &str| {
            let item = doc.get(key)?;
            let n = item.as_float().or_else(|| item.as_integer().map(|i| i as f64))?;
            (1.0..=65535.).contains(&n).then_some(n)
        };
        let monitor = match doc.get("monitor").filter(|_| options.remember_monitor) {
            Some(item) => Some(item.as_str()?.to_owned()),
            None => None,
        };
        let maximized = match doc.get("maximized").filter(|_| options.remember_maximized) {
            Some(item) => item.as_bool()?,
            None => false,
        };
        Some(Self {
            size: if options.remember_size && (doc.contains_key("width") || doc.contains_key("height")) {
                LogicalSize::new(dimension("width")?, dimension("height")?)
            } else {
                Self::default().size
            },
            monitor,
            open_directory: doc
                .get("open_directory")
                .and_then(|item| item.as_str())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute()),
            maximized,
        })
    }

    fn document(&self) -> DocumentMut {
        self.document_with(&r9view::config::get().window)
    }

    fn document_with(&self, options: &Window) -> DocumentMut {
        let mut doc = DocumentMut::new();
        if options.remember_size {
            doc["width"] = value(self.size.width);
            doc["height"] = value(self.size.height);
        }

        if options.remember_maximized {
            doc["maximized"] = value(self.maximized);
        }

        if options.remember_monitor
            && let Some(name) = &self.monitor
        {
            doc["monitor"] = value(name.as_str());
        }

        if let Some(directory) = self.open_directory.as_deref().and_then(Path::to_str) {
            doc["open_directory"] = value(directory);
        }
        doc
    }

    pub(super) fn load() -> Self {
        path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub(super) fn geometry(&self, events: &ActiveEventLoop) -> (LogicalSize<f64>, Option<PhysicalPosition<i32>>) {
        let mut position = None;
        let mut size = self.size;
        let outputs = events.available_monitors().filter(|m| {
            let screen = m.size();
            screen.width > 1 && screen.height > 1
        });
        let matches = |m: &winit::monitor::MonitorHandle| self.monitor.is_some() && m.name() == self.monitor;
        if let Some(output) = outputs.max_by_key(|m| matches(m)) {
            let scale = output.scale_factor();
            let screen = output.size();
            let bounds = screen.to_logical::<f64>(scale);
            size.width = size.width.min(bounds.width);
            size.height = size.height.min(bounds.height);
            if matches(&output) {
                position = Some(centered(output.position(), screen, size.to_physical(scale)));
            }
        }

        (size, position)
    }

    pub(super) fn update(&mut self, current: &Conditions, maximized: bool) {
        if let Some(name) = current.monitor.as_ref().and_then(|m| m.name()) {
            self.monitor = Some(name);
        }
        let (w, h) = current.size;
        if w == 0 || h == 0 {
            return;
        }
        self.maximized = maximized;
        if !maximized {
            self.size = PhysicalSize::new(w, h).to_logical(current.scale);
        }
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            write!(file, "{}", self.document())?;
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub(super) fn save(&self) {
        let options = &r9view::config::get().window;
        if self.open_directory.is_none()
            && !options.remember_size
            && !options.remember_monitor
            && !options.remember_maximized
        {
            return;
        }

        if let Some(path) = path()
            && let Err(e) = self.write(&path)
        {
            eprintln!("Cannot save window state: {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_restore_and_save() {
        let state = State {
            size: LogicalSize::new(980., 720.),
            monitor: Some("DP-2".into()),
            open_directory: Some("/tmp/写真 1".into()),
            maximized: true,
        };
        let all = state.document().to_string();
        for mask in 0..8 {
            let options = Window {
                single_instance: false,
                remember_size: mask & 1 != 0,
                remember_monitor: mask & 2 != 0,
                remember_maximized: mask & 4 != 0,
            };
            let loaded = State::parse_with(&all, &options).unwrap();
            assert_eq!(loaded.size == state.size, options.remember_size);
            assert_eq!(loaded.monitor.is_some(), options.remember_monitor);
            assert_eq!(loaded.open_directory, state.open_directory);
            assert_eq!(loaded.maximized, options.remember_maximized);
            let doc = state.document_with(&options);
            assert_eq!(doc["open_directory"].as_str(), Some("/tmp/写真 1"));
            assert_eq!(doc.contains_key("width"), options.remember_size);
            assert_eq!(doc.contains_key("monitor"), options.remember_monitor);
            assert_eq!(doc.contains_key("maximized"), options.remember_maximized);
        }
    }

    #[test]
    fn normal_size_survives_maximize_and_minimize() {
        let mut state = State::parse("width = 800\nheight = 624\nmonitor = 'DP-2' # output\n").unwrap();
        let mut conditions = Conditions {
            size: (1500, 960),
            scale: 1.5,
            monitor: None,
        };
        state.update(&conditions, false);
        conditions.size = (1920, 1080);
        state.update(&conditions, true);
        conditions.size = (0, 0);
        state.update(&conditions, false);
        assert_eq!(state.size, LogicalSize::new(1000., 640.));
        assert!(state.maximized);
        assert_eq!(state.monitor.as_deref(), Some("DP-2"));
    }

    #[test]
    fn replace_saved_window() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("r9view-state-{}", std::process::id()));
        let file = dir.join("r9view/window.toml");
        fs::create_dir(&dir)?;
        let state = State {
            size: LogicalSize::new(960.5, 720.),
            monitor: Some("DP-2".into()),
            open_directory: Some("/tmp/写真 1".into()),
            maximized: true,
        };
        State::default().write(&file)?;
        state.write(&file)?;
        let saved = fs::read_to_string(&file)?;
        fs::remove_dir_all(dir)?;
        assert_eq!(State::parse(&saved), Some(state));
        Ok(())
    }

    #[test]
    fn toml_round_trip() {
        for monitor in [None, Some("display \"A\" \\ #1".to_owned())] {
            let state = State {
                monitor,
                ..State::default()
            };
            assert_eq!(State::parse(&state.document().to_string()), Some(state));
        }
    }

    #[test]
    fn invalid_directory_does_not_discard_geometry() {
        for entry in ["", "open_directory = 1", "open_directory = 'relative'"] {
            let state = State::parse(&format!("width=980\nheight=720\n{entry}")).unwrap();
            assert_eq!(state.size, LogicalSize::new(980., 720.));
            assert!(state.open_directory.is_none());
        }
    }

    #[test]
    fn malformed_state() {
        for text in [
            "",
            "width=0\nheight=600",
            "width=nan\nheight=600",
            "width=800\nheight=inf",
            "width=800\nheight=624\nmaximized=1",
            "width=800\nheight=624\nmonitor=DP-2",
            "width=800\nheight=624\nwidth=640",
        ] {
            assert!(State::parse(text).is_none());
        }
    }

    #[test]
    fn center_on_left_monitor() {
        assert_eq!(
            centered((-1920, 100).into(), (1920, 1080).into(), (1200, 900).into()),
            PhysicalPosition::new(-1560, 190)
        );
    }
}
