fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    println!("cargo:rerun-if-changed=src/font.c");
    println!("cargo:rerun-if-env-changed=C_INCLUDE_PATH");
    let mut build = cc::Build::new();
    build.file("src/font.c");
    for lib in ["harfbuzz", "fontconfig", "freetype2"] {
        let font = pkg_config::Config::new()
            .probe(lib)
            .unwrap_or_else(|e| panic!("install {lib} development files: {e}"));
        build.includes(font.include_paths);
    }
    build.compile("rwg_linux_font");
}
