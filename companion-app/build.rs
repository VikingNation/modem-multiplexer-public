fn main() {
    // Listing the commands puts them under Tauri's permission check. Without this, Tauri lets
    // every page in the window call the app's own commands.
    let manifest = tauri_build::AppManifest::new().commands(&["start_info", "connect"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest)).expect("tauri build");
}
