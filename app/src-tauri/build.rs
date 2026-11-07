fn main() {
    // The icons are embedded into the executable at build time. Without this,
    // Cargo reuses the old embedded icon after the files in icons/ change.
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    tauri_build::build()
}
