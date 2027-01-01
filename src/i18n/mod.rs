// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

//! Embedded Fluent catalogs. Library users and verification tools start in English.
use std::sync::LazyLock;

use i18n_embed::DesktopLanguageRequester;
use i18n_embed::LanguageLoader;
use i18n_embed::fluent::FluentLanguageLoader;
use i18n_embed::fluent::fluent_language_loader;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "i18n"]
pub(crate) struct Catalogs;

fn fallback() -> FluentLanguageLoader {
    let loader: FluentLanguageLoader = fluent_language_loader!();
    loader
        .load_fallback_language(&Catalogs)
        .expect("missing embedded English catalog");
    loader.set_use_isolating(false);
    loader
}

pub static LOADER: LazyLock<FluentLanguageLoader> = LazyLock::new(fallback);

pub(crate) fn supported(language: &str) -> bool {
    Catalogs::iter().any(|p| p.split_once('/').is_some_and(|(locale, _)| locale == language))
}

pub fn use_desktop_language() -> crate::Result<()> {
    let languages = match crate::config::get().general.language.as_str() {
        "auto" => DesktopLanguageRequester::requested_languages(),
        locale => vec![locale.parse()?],
    };
    i18n_embed::select(&*LOADER, &Catalogs, &languages)?;
    LOADER.set_use_isolating(false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use i18n_embed_fl::fl;

    use super::*;

    #[test]
    fn regional_language_and_fallback() {
        let loader = fallback();
        for (locale, open, copy) in [("ja-JP", "開く", "コピー"), ("zz-ZZ", "Open", "Copy")] {
            i18n_embed::select(&loader, &Catalogs, &[locale.parse().unwrap()]).unwrap();
            assert_eq!(fl!(loader, "menu-open"), open);
            assert_eq!(fl!(loader, "menu-copy"), copy);
        }
    }

    #[test]
    fn japanese_arguments() {
        let loader = fallback();
        i18n_embed::select(&loader, &Catalogs, &["ja".parse().unwrap()]).unwrap();
        loader.set_use_isolating(false);
        assert_eq!(
            fl!(loader, "status-extension", label = "PNG", extension = "jpg"),
            "PNG ⚠ 拡張子 .jpg"
        );
        assert_eq!(
            fl!(loader, "error-open", reason = fl!(loader, "error-unsupported")),
            "画像を開けません: 未対応の形式です"
        );
    }
}
