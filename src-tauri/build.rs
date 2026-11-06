fn main() {
    // Tauri codegen is only needed for the GUI build (`--no-default-features`
    // builds the headless core/supervisor without WebView dependencies).
    if std::env::var_os("CARGO_FEATURE_GUI").is_some() {
        tauri_build::build()
    }
}
