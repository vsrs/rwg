fn main() {
    let scenario = std::env::args().nth(1).unwrap_or_default();
    rwg_example_system_dialogs::open(&scenario);
    if let Err(error) = rwg::run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}
