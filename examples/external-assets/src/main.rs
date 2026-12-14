fn main() {
    rwg_example_external_assets::install();
    if std::env::args().any(|arg| arg == "--modules") {
        rwg_example_external_assets::open_modules();
    } else if std::env::args().any(|arg| arg == "--lifecycle") {
        rwg_example_external_assets::open_lifecycle();
    } else {
        rwg_example_external_assets::open(false);
        rwg_example_external_assets::open(true);
    }
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
