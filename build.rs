//! Incrusta en el .exe el icono, los datos de la app y el manifiesto (solo en Windows).
//! Un programa sin identificar levanta más sospechas en los antivirus.

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings><dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness></windowsSettings>
  </application>
</assembly>"#;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    if let Err(e) = winresource::WindowsResource::new()
        .set_icon("assets/icon.ico")
        .set("ProductName", "MicroMusic")
        .set("FileDescription", "MicroMusic")
        .set("CompanyName", "xodayz")
        .set("LegalCopyright", "xodayz, licencia MIT")
        .set("InternalName", "MicroMusic")
        .set("OriginalFilename", "micromusic.exe")
        .set("Comments", "https://github.com/xodayz/MicroMusic")
        .set_manifest(MANIFEST)
        .compile()
    {
        println!("cargo:warning=No se pudieron incrustar los datos del programa: {e}");
    }
}
