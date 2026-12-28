fn main() {
    let enabled = |name| std::env::var_os(name).is_some();
    let x11 = enabled("CARGO_FEATURE_X11");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux")
        || !(x11 || enabled("CARGO_FEATURE_WAYLAND"))
    {
        return;
    }
    let mut build = cc::Build::new();
    build.flag_if_supported("-Wno-unused-parameter");
    println!("cargo:rerun-if-changed=src/optional.h");
    println!("cargo:rerun-if-changed=src/desktop.c");
    build.file("src/desktop.c");
    if x11 {
        println!("cargo:rerun-if-changed=src/ime.c");
        build.file("src/ime.c");
    }
    // Only the portal dialogs link GIO. Settings and notifications can
    // use it opportunistically, including on minimal Linux installations.
    let dialogs = x11 && enabled("CARGO_FEATURE_SYSTEM_DIALOGS");
    match pkg_config::Config::new()
        .cargo_metadata(dialogs)
        .probe("gio-2.0")
    {
        Ok(gio) => {
            build
                .includes(gio.include_paths)
                .define("RWG_HAVE_GIO", None);
            if dialogs {
                println!("cargo:rerun-if-changed=src/portal.c");
                build.file("src/portal.c");
            }
        }
        Err(e) if dialogs => panic!("install libglib2.0-dev for system-dialogs: {e}"),
        Err(_) => {}
    }
    build.compile("rwg_linux_native");
}
