//! Incrusta el icono en el .exe (solo en Windows).
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if let Err(e) = winresource::WindowsResource::new().set_icon("assets/icon.ico").compile() {
        println!("cargo:warning=No se pudo incrustar el icono: {e}");
    }
}
