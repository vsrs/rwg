fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    let mut build = cc::Build::new();
    println!("cargo:rerun-if-changed=src/ime.c");
    build
        .flag_if_supported("-Wno-unused-parameter")
        .file("src/ime.c");
    println!("cargo:rustc-link-lib=X11");
    let desktop = std::env::var_os("CARGO_FEATURE_DESKTOP").is_some();
    let dialogs = std::env::var_os("CARGO_FEATURE_SYSTEM_DIALOGS").is_some();
    if desktop || dialogs {
        let gio = pkg_config::Config::new()
            .probe("gio-2.0")
            .expect("install libglib2.0-dev for desktop services");
        println!("cargo:rerun-if-changed=src/portal.c");
        build.includes(gio.include_paths);
        if dialogs {
            build.file("src/portal.c");
        }
        if desktop {
            println!("cargo:rerun-if-changed=src/desktop.c");
            build.file("src/desktop.c");
        }
    }
    build.compile("rwg_linux_native");
}
