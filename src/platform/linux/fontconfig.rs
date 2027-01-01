// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Arc;

use egui::FontData;
use egui::FontDefinitions;
use skrifa::FontRef;
use skrifa::MetadataProvider;
use skrifa::instance::LocationRef;
use skrifa::instance::Size;

// FcCharSet is a space-separated list of hexadecimal codepoints and ranges.
fn intersects(charset: &str, missing: &BTreeSet<u32>) -> bool {
    charset.split_ascii_whitespace().any(|range| {
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        match (u32::from_str_radix(first, 16), u32::from_str_radix(last, 16)) {
            (Ok(lo), Ok(hi)) if lo <= hi => missing.range(lo..=hi).next().is_some(),
            _ => false,
        }
    })
}

fn baseline_offset(face: &FontRef<'_>, primary: &mut Option<f32>) -> f32 {
    let metrics = face.metrics(Size::unscaled(), LocationRef::default());
    let em = f32::from(metrics.units_per_em);
    if em == 0. {
        return 0.;
    }

    // egui centers each fallback line box. FontTweak offsets are in em.
    let height = metrics.ascent - metrics.descent + metrics.leading;
    let baseline = (metrics.ascent - height * 0.5) / em;
    *primary.get_or_insert(baseline) - baseline
}

pub(crate) fn resolve(
    fonts: &mut FontDefinitions, family: &str, weight: &str, mut missing: BTreeSet<u32>,
) -> Vec<String> {
    let mut names = Vec::new();
    let family = family
        .replace('\\', "\\\\")
        .replace('-', "\\-")
        .replace(':', "\\:")
        .replace(',', "\\,");
    let output = Command::new("fc-match")
        .args(["--sort", "--format=%{file}\t%{index}\t%{charset}\n", "--"])
        .arg(format!("{family}:weight={weight}"))
        .output();
    let Ok(output) = output else { return names };
    if !output.status.success() {
        return names;
    }

    let mut primary_baseline = None;
    let mut needs_japanese_fallback = false;
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.splitn(3, '\t');
        let (Some(path), Some(index), Some(charset)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        if !intersects(charset, &missing) {
            continue;
        }
        // FreeType stores the named variation in the high bits. egui
        // accepts only the face index within the font collection.
        let Ok(index) = index.parse::<u32>() else { continue };
        let index = index & 0xffff;
        let mut name = format!("{path}#{index}");
        let cached = fonts.font_data.contains_key(&name);
        if !cached {
            let Ok(bytes) = std::fs::read(path) else { continue };
            let mut data = FontData::from_owned(bytes);
            data.index = index;
            fonts.font_data.insert(name.clone(), data.into());
        }
        let data = fonts.font_data.get_mut(&name).unwrap();
        let Ok(face) = FontRef::from_index(&data.font, index) else {
            fonts.font_data.remove(&name);
            continue;
        };
        let before = missing.len();
        let cmap = face.charmap();
        missing.retain(|&code| cmap.map(code).is_none_or(|id| id.to_u32() == 0));
        if missing.len() < before {
            let has_kana = cmap.map('あ').is_some();
            if names.is_empty() {
                needs_japanese_fallback = !has_kana && cmap.map('A').is_some();
            }

            let mut tweak = data.tweak.clone();
            tweak.y_offset_factor = baseline_offset(&face, &mut primary_baseline);
            // A shared alphabetic baseline leaves Japanese fallback glyphs
            // slightly low next to Latin text. Lift them in logical points
            // so the correction does not grow with the heading size.
            tweak.y_offset = if needs_japanese_fallback && has_kana { -0.5 } else { 0. };
            if !cached {
                Arc::make_mut(data).tweak = tweak;
            } else if data.tweak != tweak {
                // Regular and bold can share a fallback but have different baselines.
                let mut adjusted = data.as_ref().clone();
                adjusted.tweak = tweak;
                name.push_str(weight);
                fonts.font_data.insert(name.clone(), adjusted.into());
            }

            names.push(name);
        }

        if missing.is_empty() {
            break;
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fontconfig_coverage() {
        let needed = BTreeSet::from([0x65e5, 0x672c]);
        assert!(intersects("20-7e 4e00-9fff", &needed));
        assert!(intersects("20-7e 672c", &needed));
        assert!(!intersects("20-7e 7000-3000 unknown", &needed));
    }
}
