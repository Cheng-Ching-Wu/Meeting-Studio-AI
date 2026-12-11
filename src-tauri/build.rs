fn main() {
    // tauri-build embeds icons/icon.ico into the Windows executable but does
    // not watch the icon files, so a regenerated icon would keep the old one.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build()
}
