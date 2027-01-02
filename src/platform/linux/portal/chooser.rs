// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::path::Path;
use std::path::PathBuf;

use ashpd::Uri;
use ashpd::WindowIdentifier;
use ashpd::desktop::ResponseError;
use ashpd::desktop::file_chooser::FileFilter;
use ashpd::desktop::file_chooser::SelectedFiles;
use i18n_embed_fl::fl;
use r9view::i18n::LOADER;

use crate::platform::linux::uri::local_path;

pub(super) fn directory(current: Option<&Path>, remembered: Option<&Path>) -> Option<PathBuf> {
    match current {
        Some(path) => std::path::absolute(path).ok()?.parent().map(Path::to_owned),
        None => remembered
            .filter(|dir| dir.is_dir())
            .map(Path::to_owned)
            .or_else(|| std::env::current_dir().ok()),
    }
}

fn images() -> FileFilter {
    r9view::formats::extensions().fold(FileFilter::new(&fl!(LOADER, "chooser-images")), |filter, ext| {
        filter
            .glob(&format!("*.{ext}"))
            .glob(&format!("*.{}", ext.to_ascii_uppercase()))
    })
}

async fn request(parent: Option<WindowIdentifier>, directory: Option<PathBuf>) -> ashpd::Result<SelectedFiles> {
    SelectedFiles::open_file()
        .identifier(parent)
        .title(fl!(LOADER, "chooser-title").as_str())
        .modal(true)
        .multiple(false)
        .directory(false)
        .current_folder::<PathBuf>(directory)?
        .filter(images())
        .filter(FileFilter::new(&fl!(LOADER, "chooser-all")).glob("*"))
        .send()
        .await?
        .response()
}

pub(super) fn selection(result: ashpd::Result<&[Uri]>) -> Result<Option<PathBuf>, String> {
    match result {
        Ok([]) | Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Ok([uri, ..]) => local_path(uri.as_str().as_bytes())
            .map(Some)
            .ok_or_else(|| fl!(LOADER, "chooser-local")),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) async fn open(
    parent: Option<WindowIdentifier>, directory: Option<PathBuf>,
) -> Result<Option<PathBuf>, String> {
    match request(parent, directory).await {
        Ok(files) => selection(Ok(files.uris())),
        Err(e) => selection(Err(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_directory() {
        assert_eq!(directory(None, Some(Path::new("/"))), Some("/".into()));
        assert_eq!(
            directory(None, Some(Path::new("/dev/null"))),
            std::env::current_dir().ok()
        );
        assert_eq!(directory(None, None), std::env::current_dir().ok());
        assert_eq!(
            directory(Some(Path::new("/tmp/a b/img.png")), Some(Path::new("/"))),
            Some("/tmp/a b".into())
        );
    }

    #[test]
    fn image_filter() {
        let filter = images();
        let patterns = filter.pattern_filters();
        for ext in r9view::formats::extensions() {
            assert!(patterns.contains(&format!("*.{ext}").as_str()));
            assert!(patterns.contains(&format!("*.{}", ext.to_ascii_uppercase()).as_str()));
        }
    }

    #[test]
    fn selection_and_cancel() {
        assert_eq!(selection(Ok(&[])), Ok(None));
        assert_eq!(
            selection(Err(ashpd::Error::Response(ResponseError::Cancelled))),
            Ok(None)
        );
        assert!(selection(Err(ashpd::Error::NoResponse)).is_err());
        assert!(selection(Ok(&[Uri::parse("https://example.org/a").unwrap()])).is_err());
    }

    #[test]
    fn encoded_paths() {
        let uri = Uri::parse("file:///tmp/%E7%94%BB%E5%83%8F%20%23%FF.png").unwrap();
        let path = selection(Ok(&[uri])).unwrap().unwrap();
        assert_eq!(
            path.as_os_str().as_encoded_bytes(),
            b"/tmp/\xe7\x94\xbb\xe5\x83\x8f #\xff.png"
        );
    }
}
