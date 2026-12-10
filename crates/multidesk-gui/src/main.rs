//! `multidesk-gui`: painel gráfico do multidesk.
//!
//! Reúne em uma janela o host (servidor), o cliente, o editor de posição dos
//! monitores e os logs. Usa os mesmos crates da CLI e o mesmo arquivo de
//! configuração. Depois de configurado, o computador pode rodar sem a
//! janela: o botão "Rodar em segundo plano" entrega o serviço à CLI.

// Em release, não abre um console junto com a janela no Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod background;
mod logs;
mod net;
mod services;
mod theme;
mod views;

/// Ícone do aplicativo (janela, barra de tarefas e topo da interface).
pub const ICON_PNG: &[u8] = include_bytes!("../../../packaging/assets/multidesk-256.png");

fn main() -> eframe::Result<()> {
    let (buffer, control) = logs::init();
    tracing::info!(versão = env!("CARGO_PKG_VERSION"), "multidesk-gui iniciado");

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("multidesk")
        .with_app_id("multidesk")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([920.0, 620.0])
        .with_maximized(false)
        .with_fullscreen(false);
    if let Ok(img) = image::load_from_memory(ICON_PNG) {
        let img = img.to_rgba8();
        let (width, height) = img.dimensions();
        viewport = viewport.with_icon(egui::IconData { rgba: img.into_raw(), width, height });
    }

    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native(
        "multidesk",
        options,
        Box::new(move |cc| Ok(Box::new(app::MultideskApp::new(cc, buffer, control)))),
    )
}
