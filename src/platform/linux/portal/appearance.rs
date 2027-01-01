// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use ashpd::desktop::settings::ColorScheme;
use ashpd::desktop::settings::Settings;
use futures_util::StreamExt;
use winit::window::Theme;

fn theme(scheme: ColorScheme) -> Theme {
    match scheme {
        ColorScheme::PreferDark => Theme::Dark,
        _ => Theme::Light,
    }
}

pub(super) async fn watch(emit: impl Fn(Theme) -> bool) -> ashpd::Result<()> {
    let settings = Settings::new().await?;
    // Subscribe before reading to avoid missing a change during startup.
    let changes = settings.receive_color_scheme_changed().await;
    if !emit(theme(settings.color_scheme().await?)) {
        return Ok(());
    }
    let mut changes = std::pin::pin!(changes?);
    while let Some(scheme) = changes.next().await {
        if !emit(theme(scheme)) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_appearance() {
        assert_eq!(theme(ColorScheme::PreferDark), Theme::Dark);
        assert_eq!(theme(ColorScheme::PreferLight), Theme::Light);
        assert_eq!(theme(ColorScheme::NoPreference), Theme::Light);
    }
}
