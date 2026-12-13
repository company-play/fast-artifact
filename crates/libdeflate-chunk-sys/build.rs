//! Compiles the vendored libdeflate (third_party/libdeflate) into this crate.

use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third_party/libdeflate");
    let lib = root.join("lib");
    let sources = [
        "adler32.c",
        "crc32.c",
        "deflate_compress.c",
        "deflate_decompress.c",
        "utils.c",
        "x86/cpu_features.c",
        "arm/cpu_features.c",
    ];
    let mut build = cc::Build::new();
    for source in sources {
        build.file(lib.join(source));
    }
    build
        .include(&root)
        .opt_level(3)
        .warnings(false)
        .define("NDEBUG", None)
        .compile("deflate_chunk");
    println!("cargo:rerun-if-changed={}", root.display());
}
