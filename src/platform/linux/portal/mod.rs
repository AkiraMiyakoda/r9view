// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Keep portal requests and appearance notifications off the winit event loop.
mod appearance;
mod chooser;
mod fonts;
mod instance;
mod save;

use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

use ashpd::WindowIdentifier;
use ashpd::desktop::ResponseError;
use ashpd::desktop::open_uri::OpenDirectoryRequest;
use tokio::runtime::Builder;
use tokio::runtime::Runtime;
use winit::raw_window_handle::HasDisplayHandle;
use winit::raw_window_handle::HasWindowHandle;
use winit::window::Window;

use super::DesktopEvent;

pub(crate) struct Portal {
    runtime: Runtime,
    instance: Option<zbus::Connection>,
    emit: Arc<dyn Fn(DesktopEvent) -> bool + Send + Sync>,
}

impl Portal {
    pub(crate) fn new(emit: impl Fn(DesktopEvent) -> bool + Send + Sync + 'static) -> io::Result<Self> {
        let emit = Arc::new(emit);
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("desktop-portal")
            .enable_all()
            .build()?;
        Ok(Self {
            runtime,
            emit,
            instance: None,
        })
    }

    pub(crate) fn handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    pub(crate) fn watch_settings(&self) {
        let runtime = &self.runtime;
        let emit = &self.emit;
        let general = &r9view::config::get().general;
        if general.theme.is_none() {
            let emit = emit.clone();
            runtime.spawn(async move {
                if let Err(e) = appearance::watch(|theme| emit(DesktopEvent::Appearance(theme))).await {
                    eprintln!("Portal Settings: {e}");
                }
            });
        }

        if general.font_family.is_none() || general.font_size.is_none() {
            let emit = emit.clone();
            runtime.spawn(async move {
                if let Err(e) = fonts::watch(|fonts| emit(DesktopEvent::Fonts(fonts))).await {
                    eprintln!("Portal fonts: {e}");
                }
            });
        }
    }

    pub(crate) fn show_in_folder(&self, window: Arc<Window>, path: &Path) {
        let path = path.to_owned();
        let emit = self.emit.clone();
        self.runtime.spawn(async move {
            if let Err(reason) = reveal(window, path).await {
                emit(DesktopEvent::RevealFailed(reason));
            }
        });
    }

    pub(crate) fn save_as(&self, window: Arc<Window>, source: std::path::PathBuf, image: r9view::save::Image) {
        let emit = self.emit.clone();
        self.runtime.spawn(async move {
            emit(DesktopEvent::Saved(save::run(window, source, image).await));
        });
    }

    pub(crate) fn open(&self, window: Arc<Window>, current: Option<&Path>, remembered: Option<&Path>) {
        let current = current.map(Path::to_owned);
        let remembered = remembered.map(Path::to_owned);
        let emit = self.emit.clone();
        self.runtime.spawn(async move {
            // Raw handles cannot cross an await point in a Send future.
            let parent = tokio::task::spawn_blocking(move || {
                let directory = chooser::directory(current.as_deref(), remembered.as_deref());
                (identifier(window), directory)
            })
            .await;
            let result = match parent {
                Ok((id, directory)) => chooser::open(id, directory).await,
                Err(e) => Err(e.to_string()),
            };
            emit(DesktopEvent::Selected(result));
        });
    }
}

async fn reveal(window: Arc<Window>, path: std::path::PathBuf) -> Result<(), String> {
    // OpenDirectory takes the file itself so the file manager can select it.
    let (file, parent) = tokio::task::spawn_blocking(move || {
        // Revealing a FIFO must not wait for another writer.
        std::fs::File::options()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open(path)
            .map(|file| (file, identifier(window)))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    match OpenDirectoryRequest::default()
        .identifier(parent)
        .send(&file)
        .await
        .and_then(|request| request.response())
    {
        Ok(()) | Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn identifier(window: Arc<Window>) -> Option<WindowIdentifier> {
    let handle = window.window_handle().ok()?;
    let display = window.display_handle().ok()?;
    pollster::block_on(WindowIdentifier::from_raw_handle(
        &handle.as_raw(),
        Some(&display.as_raw()),
    ))
}
