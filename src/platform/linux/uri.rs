// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Local file URIs shared by drag and drop and the desktop portal.
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::path::PathBuf;

use percent_encoding::NON_ALPHANUMERIC;
use percent_encoding::percent_encode;

pub(super) fn uri_list(path: &Path) -> std::io::Result<String> {
    let path = std::path::absolute(path)?;
    const ESCAPE: percent_encoding::AsciiSet = NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    let encoded = percent_encode(path.as_os_str().as_encoded_bytes(), &ESCAPE);
    Ok(format!("file://{encoded}\r\n"))
}

pub(super) fn local_path(line: &[u8]) -> Option<PathBuf> {
    let uri = line.strip_prefix(b"file:")?;
    let path = uri
        .strip_prefix(b"//localhost")
        .or_else(|| uri.strip_prefix(b"//"))
        .unwrap_or(uri);
    if !path.starts_with(b"/") || path.contains(&b'?') || path.contains(&b'#') {
        return None;
    }
    let decoded: Vec<_> = percent_encoding::percent_decode(path).collect();
    (!decoded.contains(&0)).then(|| PathBuf::from(OsString::from_vec(decoded)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_preserves_unix_path_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/a b/#?%\n\xff.jpg"));
        assert_eq!(uri_list(path).unwrap(), "file:///a%20b/%23%3F%25%0A%FF.jpg\r\n");
        assert!(
            uri_list(Path::new("画像.png"))
                .unwrap()
                .ends_with("/%E7%94%BB%E5%83%8F.png\r\n")
        );
    }
}
