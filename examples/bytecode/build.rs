fn main() {
    let mut assets = rwg_js_compiler::Assets::new("assets")
        .modules("modules/**/*.js")
        .scripts("scripts/**/*.js")
        .include("**/*.html")
        .include("**/*.css")
        .include("*.png")
        .exclude("**/*.bak");
    let bytecode = std::env::var_os("CARGO_FEATURE_BYTECODE").is_some();
    let source = std::env::var_os("CARGO_FEATURE_SOURCE").is_some();
    if bytecode {
        assets = assets.bytecode(true);
    }
    if source {
        assets = assets.bytecode(false);
    }
    assets.prepare("EXAMPLE_UI").unwrap();
}
