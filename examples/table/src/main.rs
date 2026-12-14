fn main() {
    #[cfg(feature = "script")]
    if std::env::args().any(|arg| arg == "--js") {
        rwg_example_table::open_script();
        rwg::run().unwrap();
        return;
    }
    rwg_example_table::open();
    rwg::run().unwrap();
}
