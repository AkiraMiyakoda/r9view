// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::path::PathBuf;

use clap::Parser;
use r9view::Result;
use r9view::compare;
use r9view::load;

#[derive(Parser)]
#[command(
    version,
    about = "Compare every RGB pixel of the original image with the screenshot at the specified offset."
)]
struct Args {
    original: PathBuf,
    screenshot: PathBuf,
    x: u32,
    y: u32,
}

fn main() -> Result<()> {
    let Args {
        original,
        screenshot,
        x,
        y,
    } = Args::parse();
    let rgb = |path: PathBuf| -> Result<_> { Ok(image::DynamicImage::ImageRgba8(load(path)?).into_rgb8()) };
    let src = rgb(original)?;
    let shot = rgb(screenshot)?;
    let r = compare(&src, &shot, x, y)?;
    println!(
        "screenshot={:?} compared={} mismatches={}",
        shot.dimensions(),
        r.compared,
        r.mismatches
    );
    if let Some(d) = r.first {
        println!(
            "first=({},{}) screenshot=({},{}) expected={:?} actual={:?}",
            d.x,
            d.y,
            x + d.x,
            y + d.y,
            d.expected,
            d.actual
        );
        return Err("RGB mismatch".into());
    }
    println!("first=none");
    Ok(())
}
