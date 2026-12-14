fn main() {
    rwg_example_drag_drop::open();
    if let Err(error) = rwg::run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
