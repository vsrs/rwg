fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    println!("cargo:rerun-if-changed=src/font.c");
    println!("cargo:rerun-if-env-changed=C_INCLUDE_PATH");
    cc::Build::new()
        .file("src/font.c")
        .include("/usr/include/freetype2")
        .include("/usr/include/harfbuzz")
        .compile("rwg_linux_font");
    for lib in ["harfbuzz", "fontconfig", "freetype"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
