//! Tela do host (computador principal).

use egui::{RichText, Ui};

use crate::app::{host_port, MultideskApp, Tab};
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

            ui.columns(2, |cols| {
                theme::section(&mut cols[0], "Identidade e rede", |ui| {
                    self.name_field(ui, "Os clientes veem este nome ao se conectar.");
                    ui.horizontal(|ui| {
                        ui.label("Porta TCP");
                        let mut port = self.config.server.listen.port();
                        if ui.add(egui::DragValue::new(&mut port).range(1..=65535)).changed() {
                            self.config.server.listen.set_port(port);
                        }
                    });
                });
                cols[0].add_space(6.0);
                theme::section(&mut cols[0], "Chave compartilhada", |ui| {
                    self.secret_editor(ui, Role::Host);
                });

                theme::section(&mut cols[1], "Áudio", |ui| {
                    audio_settings(ui, &mut self.config.audio, &mut self.devices, Role::Host);
                });
            });
            ui.add_space(6.0);
            self.connected_clients_card(ui);
        });
    }

    fn host_status_card(&mut self, ui: &mut Ui) {
        let running = self.controller.server_running();
        let client_running = self.controller.client_running();
        theme::section(ui, "Servidor", |ui| {
            ui.horizontal(|ui| {
                if running {
                    if theme::danger_button(ui, "⏹  Parar host").clicked() {
                        self.controller.stop_server();
                        self.notify("Servidor parado.", theme::MUTED);
                    }
                    match self.controller.server_status.listening {
                        Some(addr) => {
                            theme::pill(ui, &format!("Escutando na porta {}", addr.port()), theme::OK)
                        }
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
                        resp.on_disabled_hover_text("Pare o cliente antes de iniciar o host.");
                    } else if resp.clicked() {
                        self.start_server();
                    }
                    theme::pill(ui, "Parado", theme::MUTED);
                }
            });

            if let Some(err) = &self.controller.server_status.last_error {
                ui.label(RichText::new(format!("⚠ {err}")).color(theme::ERROR));
            }

            ui.add_space(4.0);
            ui.label("Nos clientes, conecte em um destes endereços:");
            let port = self.listen_port();
            let all = self.ips.get().to_vec();
            let ips: Vec<String> = crate::net::primary(&all).iter().map(|i| i.ip.to_string()).collect();
            ui.horizontal_wrapped(|ui| {
                if ips.is_empty() {
                    ui.label(RichText::new("nenhuma rede encontrada").color(theme::WARN));
                }
                for ip in ips {
                    let addr = host_port(&ip, port);
                    if ui
                        .button(RichText::new(format!("📋 {addr}")).monospace())
                        .on_hover_text("Copiar endereço")
                        .clicked()
                    {
                        ui.ctx().copy_text(addr.clone());
                        self.notify(format!("{addr} copiado."), theme::ACCENT);
                    }
                }
            });
            theme::hint(
                ui,
                "Libere as portas TCP e UDP no firewall se os clientes não conseguirem conectar.",
            );
        });
    }

    fn connected_clients_card(&mut self, ui: &mut Ui) {
        let status = self.controller.server_status.clone();
        let mut go_to_layout = false;
        theme::section(ui, "Clientes conectados", |ui| {
            if !self.controller.server_running() {
                theme::hint(ui, "Inicie o host para aceitar clientes.");
                return;
            }
            if status.peers.is_empty() {
                theme::hint(ui, "Nenhum cliente conectado ainda.");
                return;
            }
            egui::Grid::new("peers").striped(true).num_columns(6).spacing([18.0, 6.0]).show(ui, |ui| {
                for h in ["Nome", "Endereço", "Resolução", "Posição", "Áudio", "Foco"] {
                    ui.label(RichText::new(h).strong().color(theme::MUTED));
                }
                ui.end_row();
                for (name, peer) in &status.peers {
                    ui.label(RichText::new(name).strong());
                    ui.monospace(peer.addr.to_string());
                    ui.label(format!("{}×{}", peer.screen.width, peer.screen.height));
                    match self.config.server.neighbors.iter().find(|n| &n.name == name) {
                        Some(n) => ui.label(crate::views::layout::edge_label(n.edge)),
                        None => {
                            if ui.link(RichText::new("não posicionado").color(theme::WARN)).clicked() {
                                go_to_layout = true;
                            }
                            ui.label("")
                        }
                    };
                    ui.label(if peer.audio { "🔊 ativo" } else { "—" });
                    ui.label(if status.focus.as_deref() == Some(name) { "🖱 sim" } else { "—" });
                    ui.end_row();
                }
            });
        });
        if go_to_layout {
            self.tab = Tab::Layout;
        }
    }
}
