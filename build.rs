// Copyright © 2027 Akira Miyakoda
//
// This software is released under the MIT License.
// https://opensource.org/licenses/MIT

use std::path::PathBuf;

fn main() {
    let avif = bindings("libavif", "1.3", "#include <avif/avif.h>")
        .allowlist_function("avif(CodecName|Decoder(Create|Destroy|SetIO|Parse|SetSource|NextImage)|ResultToString)")
        .allowlist_function("avif(CropRectFromCleanApertureBox|RGBImageSetDefaults|ImageYUVToRGB)")
        .allowlist_type("avif(TransformFlag|CodecFlag)")
        .allowlist_var("AVIF_REPETITION_COUNT_.*");
    generate(avif, "avif.rs");

    let heif = bindings(
        "libheif",
        "1.21",
        "#include <libheif/heif.h>\n#include <libheif/heif_sequences.h>",
    )
    .allowlist_type("heif_reader")
    .allowlist_function("heif_(init|deinit|decode_image|decoding_options_alloc|decoding_options_free)")
    .allowlist_function("heif_context_(alloc|free|get_security_limits|read_from_reader|get_primary_image_handle)")
    .allowlist_function("heif_context_(has_sequence|get_track|get_number_of_top_level_images)")
    .allowlist_function("heif_track_(release|get_image_resolution|decode_next_image)")
    .allowlist_function("heif_image_handle_(release|get_width|get_height)")
    .allowlist_function(
        "heif_image_(release|get_primary_width|get_primary_height|get_plane_readonly2|is_premultiplied_alpha)",
    );
    generate(heif, "heif.rs");
}

fn bindings(name: &str, version: &str, headers: &str) -> bindgen::Builder {
    let lib = pkg_config::Config::new()
        .atleast_version(version)
        .statik(false)
        .probe(name)
        .unwrap_or_else(|err| panic!("install {name} development files ({version} or newer): {err}"));

    bindgen::Builder::default()
        .header_contents(&format!("{name}.h"), headers)
        .clang_args(lib.include_paths.iter().map(|dir| format!("-I{}", dir.display())))
        .prepend_enum_name(false)
        .derive_default(true)
        .layout_tests(false)
        .generate_comments(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
}

fn generate(builder: bindgen::Builder, file: &str) {
    builder
        .generate()
        .expect("generate codec bindings")
        .write_to_file(PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join(file))
        .expect("write codec bindings");
}
