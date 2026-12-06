//! No Windows, embute no executável:
//! - o ícone do aplicativo;
//! - informações de versão (Propriedades → Detalhes);
//! - um manifesto que declara o processo "DPI aware" (Per-Monitor V2). Sem
//!   isso o Windows escala coordenadas em telas com zoom (125%, 150%...) e a
//!   detecção de bordas e o posicionamento do cursor ficam incorretos.

const ICON: &str = "../../packaging/assets/multidesk.ico";

#[cfg(windows)]
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Multidesk.Cli" version="1.0.0.0" />
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
    </application>
  </compatibility>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Use apenas ASCII: o compilador de recursos não preserva UTF-8.
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ICON)
            .set_manifest(MANIFEST)
            .set("ProductName", "multidesk")
            .set("FileDescription", "multidesk - mouse, keyboard and audio sharing")
            .set("CompanyName", "multidesk contributors")
            .set("LegalCopyright", "Copyright (c) 2026 multidesk contributors. MIT License.");
        res.compile().expect("não foi possível embutir os recursos do Windows");
    }
}
