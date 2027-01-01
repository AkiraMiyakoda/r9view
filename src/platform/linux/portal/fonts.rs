// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use ashpd::desktop::settings::Settings;
use futures_util::StreamExt;
use r9view::fonts::Fonts;

const INTERFACE: &str = "org.gnome.desktop.interface";
const GENERAL: &str = "org.kde.kdeglobals.General";

#[derive(Debug, PartialEq)]
struct Preference {
    family: String,
    px: f32,
}

fn positive(value: &str) -> Option<f32> {
    value.parse::<f32>().ok().filter(|n| n.is_finite() && *n > 0.)
}

fn pango(description: &str) -> Option<Preference> {
    let (family, size) = description.trim().rsplit_once(char::is_whitespace)?;
    let family = family.trim_end_matches(" Regular").trim();
    let px = match size.strip_suffix("px") {
        Some(size) => positive(size)?,
        None => positive(size)? * 96. / 72.,
    };
    (!family.is_empty()).then(|| Preference {
        family: family.into(),
        px,
    })
}

fn qt(description: &str) -> Option<Preference> {
    let mut fields = description.split(',');
    let family = fields.next()?.trim();
    let px = positive(fields.next()?)
        .map(|pt| pt * 96. / 72.)
        .or_else(|| positive(fields.next()?))?;
    (!family.is_empty()).then(|| Preference {
        family: family.into(),
        px,
    })
}

async fn read(settings: &Settings) -> Preference {
    if let Ok(value) = settings.read::<String>(GENERAL, "font").await
        && let Some(font) = qt(&value)
    {
        return font;
    }

    let mut font = settings
        .read::<String>(INTERFACE, "font-name")
        .await
        .ok()
        .and_then(|value| pango(&value))
        .unwrap_or_else(|| Preference {
            family: "sans-serif".into(),
            px: 14.,
        });
    if let Ok(factor) = settings.read::<f64>(INTERFACE, "text-scaling-factor").await
        && factor.is_finite()
        && factor > 0.
    {
        font.px *= factor as f32;
    }
    font
}

pub(super) async fn watch(emit: impl Fn(Fonts) -> bool) -> ashpd::Result<()> {
    let settings = Settings::new().await?;
    // Subscribe before reading so a change during font matching isn't lost.
    let changes = settings.receive_setting_changed().await;
    let mut last = read(&settings).await;
    if !publish(&last, &emit).await {
        return Ok(());
    }
    let mut changes = std::pin::pin!(changes?);
    while let Some(change) = changes.next().await {
        if !matches!(
            (change.namespace(), change.key()),
            (INTERFACE, "font-name" | "text-scaling-factor") | (GENERAL, "font")
        ) {
            continue;
        }
        let font = read(&settings).await;
        if font != last {
            if !publish(&font, &emit).await {
                break;
            }
            last = font;
        }
    }
    Ok(())
}

async fn publish(font: &Preference, emit: &impl Fn(Fonts) -> bool) -> bool {
    let family = font.family.clone();
    let px = font.px;
    tokio::task::spawn_blocking(move || Fonts::load(&family, px))
        .await
        .is_ok_and(emit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_font_descriptions() {
        let expected = Some(Preference {
            family: "Example Sans".into(),
            px: 16.,
        });
        assert_eq!(pango("Example Sans 12"), expected);
        assert_eq!(pango("Example Sans Regular 16px"), expected);
        assert_eq!(qt("Example Sans,12,-1,5,50,0,0,0,0,0"), expected);
        assert_eq!(qt("Example Sans,-1,16"), expected);
        for invalid in ["", "Sans NaN", "Sans -1", "Sans 0", "12"] {
            assert_eq!(pango(invalid), None);
        }
    }
}
