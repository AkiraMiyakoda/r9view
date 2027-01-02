// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use ashpd::desktop::file_chooser::Choice;
use ashpd::desktop::file_chooser::SelectedFiles;
use i18n_embed_fl::fl;
use r9view::i18n::LOADER;
use r9view::save::Image;
use r9view::save::Output;
use r9view::save::Target;
use r9view::save::suggest;
use tokio::task::spawn_blocking;
use winit::window::Window;

use super::chooser;
use super::identifier;

fn destination(
    source: &Path, suggested: &Path, mut path: PathBuf, choice: Option<Output>, default: Output,
) -> r9view::Result<Target> {
    let extension = path.extension().and_then(|s| s.to_str());
    let typed = extension.and_then(Output::parse);
    let format = match (choice, typed, extension) {
        (Some(format), _, _) | (_, Some(format), _) => format,
        (_, _, None) => default,
        _ => return Err(fl!(LOADER, "save-extension").into()),
    };
    if path.file_name() == suggested.file_name() && format != default {
        path = suggest(source, path.parent().ok_or("missing directory")?, format)?;
    } else if typed != Some(format) {
        path.set_extension(format.extension());
    }

    Target::inspect(path, format)
}

async fn dialog(
    window: Arc<Window>, path: &Path, overwrite: bool,
) -> Result<Option<(PathBuf, Option<Output>)>, String> {
    let name = path.file_name().ok_or("missing filename")?.to_string_lossy();
    let parent = spawn_blocking(move || identifier(window))
        .await
        .map_err(|e| e.to_string())?;
    let request = SelectedFiles::save_file()
        .identifier(parent)
        .modal(true)
        .current_folder::<&Path>(path.parent())
        .map_err(|e| e.to_string())?
        .current_name(name.as_ref());
    let request = if overwrite {
        request
            .title(fl!(LOADER, "save-confirm", name = name.to_string()).as_str())
            .accept_label(fl!(LOADER, "save-overwrite").as_str())
    } else {
        request.title(fl!(LOADER, "save-title").as_str()).choice(
            Choice::new("format", &fl!(LOADER, "save-format"), "auto")
                .insert("auto", &fl!(LOADER, "save-auto"))
                .insert("png", "PNG")
                .insert("jpg", "JPEG")
                .insert("webp", "WebP"),
        )
    };
    let files = match request.send().await.and_then(|r| r.response()) {
        Ok(files) => files,
        Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let format = files
        .choices()
        .iter()
        .find(|(key, _)| key == "format")
        .and_then(|(_, s)| Output::parse(s));
    Ok(chooser::selection(Ok(files.uris()))?.map(|path| (path, format)))
}

pub(super) async fn run(window: Arc<Window>, source: PathBuf, image: Image) -> Result<Option<PathBuf>, String> {
    let default = image.default_format;
    let directory = chooser::directory(Some(&source), None).ok_or("missing directory")?;
    let (source, suggested) = spawn_blocking(move || suggest(&source, &directory, default).map(|path| (source, path)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let Some((path, choice)) = dialog(window.clone(), &suggested, false).await? else {
        return Ok(None);
    };
    let target =
        spawn_blocking(move || destination(&source, &suggested, path, choice, default).map_err(|e| e.to_string()))
            .await
            .map_err(|e| e.to_string())??;
    let path = target.path().to_owned();
    let overwrite = if target.exists() {
        let Some((confirmed, _)) = dialog(window, &path, true).await? else {
            return Ok(None);
        };
        if confirmed != path {
            return Err(fl!(LOADER, "save-mismatch"));
        }
        true
    } else {
        false
    };
    spawn_blocking(move || target.write(image, overwrite).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_jpeg_names_with_the_suggested_stem_are_preserved() -> r9view::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cat.png");
        let suggested = suggest(&source, dir.path(), Output::Png)?;
        std::fs::write(dir.path().join("cat-edited.jpg"), b"existing")?;

        for choice in [None, Some(Output::Jpeg)] {
            for name in ["cat-edited.jpeg", "cat-edited.JPEG", "cat-edited.jpg"] {
                let path = dir.path().join(name);
                let target = destination(&source, &suggested, path.clone(), choice, Output::Png)?;
                assert_eq!(target.path(), path);
                assert_eq!(target.exists(), name == "cat-edited.jpg");
            }
        }
        Ok(())
    }

    #[test]
    fn format_change_checks_new_extension_and_preserves_custom_names() -> r9view::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("cat.png");
        let default = Output::Png;
        let proposed = suggest(&source, dir.path(), default)?;
        let select = |name: &str, choice| destination(&source, &proposed, dir.path().join(name), choice, default);
        std::fs::write(dir.path().join("cat-edited.jpg"), b"existing")?;
        let target = select("cat-edited.png", Some(Output::Jpeg))?;
        assert_eq!(target.path(), dir.path().join("cat-edited (1).jpg"));
        assert_eq!(select("custom.JPEG", None)?.path(), dir.path().join("custom.JPEG"));
        assert_eq!(select("custom", None)?.path(), dir.path().join("custom.png"));
        assert_eq!(
            select("custom.png", Some(Output::WebP))?.path(),
            dir.path().join("custom.webp")
        );
        assert!(select("custom.gif", None).is_err());
        Ok(())
    }
}
