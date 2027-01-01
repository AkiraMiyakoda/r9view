// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::path::PathBuf;

fn main() {
    let avif = pkg_config::Config::new()
        .atleast_version("1.3")
        .statik(false)
        .probe("libavif")
        .expect("install libavif development files with dav1d support");

    bindgen::Builder::default()
        .header_contents("avif.h", "#include <avif/avif.h>")
        .clang_args(avif.include_paths.iter().map(|dir| format!("-I{}", dir.display())))
        .allowlist_function("avif(CodecName|Decoder(Create|Destroy|SetIO|Parse|SetSource|NextImage)|ResultToString|CropRectFromCleanApertureBox|RGBImageSetDefaults|ImageYUVToRGB)")
        .allowlist_type("avif(TransformFlag|CodecFlag)")
        .allowlist_var("AVIF_REPETITION_COUNT_.*")
        .prepend_enum_name(false)
        .derive_default(true)
        .layout_tests(false)
        .generate_comments(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("generate libavif bindings")
        .write_to_file(PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("avif.rs"))
        .expect("write libavif bindings");
}
