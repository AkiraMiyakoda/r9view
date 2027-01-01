// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Arc;

use ab_glyph::Font;
use ab_glyph::FontRef;
use egui::FontData;
use egui::FontDefinitions;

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
    let Some(em) = face.units_per_em() else { return 0. };
    let height = face.height_unscaled();
    if height <= 0. {
        return 0.;
    }

    // egui centers each fallback's line box in the primary font's line box.
    // Compare baselines relative to those centers in em, then convert the
    // difference to a fraction of the fallback's scaled height for FontTweak.
    let center = (height + face.line_gap_unscaled()) * 0.5;
    let baseline = (face.ascent_unscaled() - center) / em;
    let target = *primary.get_or_insert(baseline);
    (target - baseline) * em / height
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
        let Ok(face) = FontRef::try_from_slice_and_index(&data.font, index) else {
            fonts.font_data.remove(&name);
            continue;
        };
        let before = missing.len();
        missing.retain(|&code| char::from_u32(code).is_none_or(|c| face.glyph_id(c).0 == 0));
        if missing.len() < before {
            let offset = baseline_offset(&face, &mut primary_baseline);
            if !cached {
                Arc::make_mut(data).tweak.baseline_offset_factor = offset;
            } else if data.tweak.baseline_offset_factor != offset {
                // Regular and bold can share a fallback but have different baselines.
                let mut adjusted = data.as_ref().clone();
                adjusted.tweak.baseline_offset_factor = offset;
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
