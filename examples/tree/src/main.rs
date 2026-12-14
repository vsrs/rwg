fn main() {
    #[cfg(feature = "script")]
    if std::env::args().any(|a| a == "--js") {
        rwg_example_tree::open_script();
        rwg::run().unwrap();
        return;
    }
    rwg_example_tree::open();
    rwg::run().unwrap();
}
