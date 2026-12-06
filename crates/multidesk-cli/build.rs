//! No Windows, embute um manifesto declarando o processo como "DPI aware".
//! Sem isso o Windows escala coordenadas em telas com zoom (125%, 150%...) e
//! a detecção de bordas e o posicionamento do cursor ficam incorretos.

fn main() {
    #[cfg(windows)]
    {
        use embed_manifest::manifest::DpiAwareness;
        use embed_manifest::{embed_manifest, new_manifest};

        if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
            embed_manifest(new_manifest("Multidesk.Cli").dpi_awareness(DpiAwareness::PerMonitorV2))
                .expect("não foi possível embutir o manifesto do Windows");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
