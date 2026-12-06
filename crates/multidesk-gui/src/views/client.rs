//! Tela do cliente (computador controlado, ex.: notebook com o Discord).

use egui::{RichText, Ui};

use crate::app::MultideskApp;
use crate::services::ClientState;
use crate::theme;
use crate::views::common::{audio_settings, Role};

impl MultideskApp {
    pub(crate) fn client_view(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading(RichText::new("Cliente — computador controlado").strong());
            theme::hint(
                ui,
                "Use no computador que vai receber o mouse e o teclado do host (ex.: o notebook).",
            );
            ui.add_space(6.0);

            self.client_status_card(ui);
            ui.add_space(6.0);

            ui.columns(2, |cols| {
                theme::section(&mut cols[0], "Conexão", |ui| {
                    ui.label("Endereço do host");
                    let mut server = self.config.client.server.clone().unwrap_or_default();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut server)
                            .hint_text("192.168.0.10:24800")
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY),
                    );
                    if resp.changed() {
                        let trimmed = server.trim();
                        self.config.client.server = (!trimmed.is_empty()).then(|| trimmed.to_string());
                    }
                    theme::hint(ui, "Use um dos IPs mostrados no topo da tela Host do computador principal.");
                    ui.add_space(4.0);
                    self.name_field(ui, "O host usa este nome para posicionar a tela na aba Monitores.");
                    ui.horizontal(|ui| {
                        ui.label("Reconectar a cada");
                        ui.add(
                            egui::DragValue::new(&mut self.config.client.reconnect_secs)
                                .range(1..=300)
                                .suffix(" s"),
                        );
                    });
                });
                cols[0].add_space(6.0);
                theme::section(&mut cols[0], "Chave compartilhada", |ui| {
                    self.secret_editor(ui, Role::Client);
                });

                theme::section(&mut cols[1], "Áudio", |ui| {
                    audio_settings(ui, &mut self.config.audio, &mut self.devices, Role::Client);
                });
            });
        });
    }

    fn client_status_card(&mut self, ui: &mut Ui) {
        let running = self.controller.client_running();
        let server_running = self.controller.server_running();
        let status = self.controller.client_status.clone();
        theme::section(ui, "Status", |ui| {
            ui.horizontal(|ui| {
                if running {
                    if theme::danger_button(ui, "⏹  Desconectar").clicked() {
                        self.controller.stop_client();
                        self.notify("Cliente parado.", theme::MUTED);
                    }
                    match &status.state {
                        ClientState::Connected { server_name, addr } => {
                            theme::pill(ui, &format!("Conectado a {server_name} ({addr})"), theme::OK);
                            if status.focus {
                                theme::pill(ui, "🖱 Recebendo mouse e teclado", theme::INDIGO);
                            }
                            if status.audio {
                                theme::pill(ui, "🔊 Áudio ativo", theme::ACCENT);
                            }
                        }
                        ClientState::Connecting { server } => {
                            ui.spinner();
                            theme::pill(ui, &format!("Conectando a {server}…"), theme::WARN);
                        }
                        ClientState::Retrying { reason } => {
                            ui.spinner();
                            theme::pill(ui, "Reconectando…", theme::WARN);
                            ui.label(RichText::new(reason).color(theme::MUTED));
                        }
                        ClientState::Stopped => theme::pill(ui, "Iniciando…", theme::WARN),
                    }
                } else {
                    let resp = ui
                        .add_enabled_ui(!server_running, |ui| theme::primary_button(ui, "▶  Conectar"))
                        .inner;
                    if server_running {
                        resp.on_disabled_hover_text(
                            "Pare o host antes de usar este computador como cliente.",
                        );
                    } else if resp.clicked() {
                        self.start_client();
                    }
                    theme::pill(ui, "Desconectado", theme::MUTED);
                }
            });
            if let Some(err) = &status.last_error {
                ui.label(RichText::new(format!("⚠ {err}")).color(theme::ERROR));
            }
            theme::hint(
                ui,
                "Quando o cursor do host cruza a borda configurada, ele aparece aqui. \
                 Pressione Scroll Lock no host para trazê-lo de volta.",
            );
        });
    }
}
