//! Sous Windows, place l'icône et la version dans l'exécutable.

fn main() {
    println!("cargo::rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .set("ProductName", "Parcours")
        .set("FileDescription", "Parcours")
        .set("LegalCopyright", "© 2026 Victor Prouff, GPL-3.0-or-later")
        .compile()
        .expect("ressources Windows");
}
