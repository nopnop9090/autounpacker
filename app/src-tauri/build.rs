fn main() {
    // `tauri::generate_context!` verlangt, dass `frontendDist` existiert. Für
    // `cargo check/clippy/test` ohne vorherigen Frontend-Build legen wir den
    // Ordner (leer) an; `tauri build` baut das Frontend vorher selbst.
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../dist");
    if !dist.exists() {
        let _ = std::fs::create_dir_all(&dist);
    }
    tauri_build::build();
}
