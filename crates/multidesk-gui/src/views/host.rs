//! Tela do host (computador principal).

use egui::{RichText, Ui};
use multidesk_core::pairing::display_code;

use crate::app::{MultideskApp, Tab};
use crate::theme;
use crate::views::common::{audio_settings, Role};

impl MultideskApp {
    pub(crate) fn host_view(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading(RichText::new("Host — computador principal").strong());
            theme::hint(ui, "Use no computador que tem o teclado, o mouse e o headset físicos.");
            ui.add_space(6.0);

            self.host_status_card(ui);
            ui.add_space(6.0);
            self.background_card(ui, Some(multidesk_core::config::Role::Host));
            ui.add_space(6.0);

            ui.columns(2, |cols| {
                self.paired_clients_card(&mut cols[0]);
                theme::section(&mut cols[1], "Áudio", |ui| {
                    let levels =
                        self.controller.server_status.peers.values().find(|p| p.audio).map(|p| p.levels);
                    if levels.is_some() {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    audio_settings(ui, &mut self.config.audio, &mut self.devices, Role::Host, levels);
                });
            });
        });
    }

    fn host_status_card(&mut self, ui: &mut Ui) {
        let running = self.controller.server_running();
        let client_running = self.controller.client_running();
        theme::section(ui, "Host", |ui| {
            ui.horizontal(|ui| {
                if running {
                    if theme::danger_button(ui, "⏹  Parar host").clicked() {
                        self.controller.stop_server();
                        self.notify("Host parado.", theme::MUTED);
                    }
                    match self.controller.server_status.listening {
                        Some(_) => theme::pill(ui, "Ativo — visível na rede", theme::OK),
                        None => theme::pill(ui, "Iniciando…", theme::WARN),
                    }
                    if let Some(peer) = &self.controller.server_status.focus {
                        theme::pill(ui, &format!("Controlando {peer}"), theme::INDIGO);
                    }
                } else {
                    let resp = ui
                        .add_enabled_ui(!client_running, |ui| theme::primary_button(ui, "▶  Iniciar host"))
                        .inner;
                    if client_running {
                        resp.on_disabled_hover_text("Desconecte o cliente antes de iniciar o host.");
                    } else if resp.clicked() {
                        self.start_server();
                    }
                    theme::pill(ui, "Parado", theme::MUTED);
                }
            });

            if let Some(err) = &self.controller.server_status.last_error {
                ui.label(RichText::new(format!("⚠ {err}")).color(theme::ERROR));
            }

            ui.add_space(6.0);
            let code = self.controller.server_status.pairing_code.clone();
            match (code, running) {
                (Some(code), true) => {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Código de pareamento").color(theme::MUTED));
                            ui.label(
                                RichText::new(display_code(&code))
                                    .monospace()
                                    .size(40.0)
                                    .strong()
                                    .color(theme::ACCENT),
                            );
                        });
                        ui.add_space(20.0);
                        ui.vertical(|ui| {
                            ui.add_space(8.0);
                            ui.label(format!(
                                "No outro computador, abra o multidesk → Cliente,\n\
                                 escolha \"{}\" e digite este código.",
                                self.config.name
                            ));
                            theme::hint(
                                ui,
                                "Só é preciso parear uma vez. O código muda a cada pareamento \
                                 e após 3 tentativas erradas.",
                            );
                        });
                    });
                    if let Some(name) = &self.controller.server_status.last_pairing_failure {
                        ui.label(
                            RichText::new(format!("⚠ \"{name}\" digitou um código errado."))
                                .color(theme::WARN),
                        );
                    }
                }
                (None, true) => theme::hint(ui, "Preparando o código de pareamento…"),
                _ => theme::hint(
                    ui,
                    "Inicie o host para que os outros computadores o encontrem na rede e possam parear.",
                ),
            }
        });
    }

    fn paired_clients_card(&mut self, ui: &mut Ui) {
        let status = self.controller.server_status.clone();
        let running = self.controller.server_running();
        let mut go_to_layout = false;
        let mut forget: Option<String> = None;
        theme::section(ui, "Computadores pareados", |ui| {
            if self.config.server.paired.is_empty() {
                theme::hint(
                    ui,
                    "Nenhum computador pareado ainda. Inicie o host e digite o código no outro computador.",
                );
                return;
            }
            let paired = self.config.server.paired.clone();
            egui::Grid::new("paired").striped(true).num_columns(4).spacing([14.0, 8.0]).show(ui, |ui| {
                for p in &paired {
                    let peer = status.peers.get(&p.name);
                    let color = if peer.is_some() { theme::OK } else { theme::MUTED };
                    theme::status_line(ui, &p.name, color, peer.is_some());

                    let state = match (peer, running) {
                        (Some(info), _) => {
                            let mut text =
                                format!("conectado · {}×{}", info.screen.width, info.screen.height);
                            if let Some(ms) = info.latency_ms {
                                text.push_str(&format!(" · {ms} ms"));
                            }
                            if info.audio {
                                text.push_str(" · 🔊");
                            }
                            if status.focus.as_deref() == Some(p.name.as_str()) {
                                text.push_str(" · 🖱");
                            }
                            text
                        }
                        (None, true) => "aguardando conexão".to_string(),
                        (None, false) => "—".to_string(),
                    };
                    let resp = ui.label(state);
                    if let Some(info) = peer {
                        resp.on_hover_text(format!("Endereço: {}", info.addr.ip()));
                    }

                    match self.config.server.neighbors.iter().find(|n| n.name == p.name) {
                        Some(n) => {
                            ui.label(crate::views::layout::edge_label(n.edge));
                        }
                        None => {
                            if ui.link(RichText::new("posicionar").color(theme::WARN)).clicked() {
                                go_to_layout = true;
                            }
                        }
                    }

                    if self.confirm_forget.as_deref() == Some(p.id.as_str()) {
                        ui.horizontal(|ui| {
                            if ui.button(RichText::new("Esquecer").color(theme::ERROR)).clicked() {
                                forget = Some(p.id.clone());
                            }
                            if ui.button("Cancelar").clicked() {
                                self.confirm_forget = None;
                            }
                        });
                    } else if ui.button("🗑").on_hover_text("Esquecer este computador").clicked() {
                        self.confirm_forget = Some(p.id.clone());
                    }
                    ui.end_row();
                }
            });
            theme::hint(ui, "Um computador esquecido precisa parear de novo com o código para conectar.");
        });
        if let Some(id) = forget {
            self.confirm_forget = None;
            self.persist(|c| c.server.paired.retain(|p| p.id != id));
            self.controller.update_paired(self.config.server.paired.clone());
            self.notify("Computador esquecido.", theme::MUTED);
        }
        if go_to_layout {
            self.tab = Tab::Layout;
        }
    }
}
