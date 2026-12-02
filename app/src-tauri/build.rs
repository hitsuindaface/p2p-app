fn main() {
    // tauri::generate_context! fails to compile when the built frontend (../dist) is missing.
    // Cargo-only runs such as `cargo xtask check` and CI never build the frontend, so make
    // sure the folder exists. `npm run tauri dev` and `npm run tauri build` fill it for real.
    let _ = std::fs::create_dir_all("../dist");
    tauri_build::build()
}
