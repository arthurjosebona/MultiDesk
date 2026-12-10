//! Tela do cliente (computador controlado, ex.: notebook com o Discord).

use std::time::Duration;

use egui::{RichText, Ui};
use multidesk_core::pairing::{normalize_code, CODE_LEN};

use crate::app::MultideskApp;
use crate::services::{ClientState, PairingState};
use crate::theme;
use crate::views::common::{audio_settings, Role};

/// Intervalo entre buscas automáticas de hosts enquanto a tela de
/// pareamento está aberta.
const REFRESH_EVERY: Duration = Duration::from_secs(4);

/// Estado da tela do cliente que não vai para a configuração.
#[derive(Debug, Default)]
pub struct ClientUi {
    /// Host escolhido para parear: (nome, endereço).
    target: Option<(String, String)>,
    code: String,
    manual: String,
    /// Mostrar o pareamento mesmo já estando pareado (trocar de host).
    repair: bool,
}

impl MultideskApp {
    pub(crate) fn client_view(&mut self, ui: &mut Ui) {
        self.finish_pairing();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading(RichText::new("Cliente — computador controlado").strong());
            theme::hint(
                ui,
                "Use no computador que vai receber o mouse e o teclado do host (ex.: o notebook).",
            );
            ui.add_space(6.0);

            if self.config.client.host.is_some() && !self.client_ui.repair {
                self.client_status_card(ui);
                ui.add_space(6.0);
                self.background_card(ui, Some(multidesk_core::config::Role::Client));
            } else {
                self.pairing_card(ui);
            }
            ui.add_space(6.0);
            theme::section(ui, "Áudio", |ui| {
                let status = &self.controller.client_status;
                let levels = status.audio.then_some(status.levels);
                if levels.is_some() {
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                }
                audio_settings(ui, &mut self.config.audio, &mut self.devices, Role::Client, levels);
            });
        });
    }

    /// Grava o host recém-pareado e conecta.
    fn finish_pairing(&mut self) {
        let PairingState::Done(host) = self.controller.pairing() else { return };
        self.controller.reset_pairing();
        let name = host.name.clone();
        if self.controller.client_running() {
            self.controller.stop_client();
        }
        self.persist(|c| c.client.host = Some(host.clone()));
        self.client_ui = ClientUi::default();
        self.controller.client_status.not_paired = false;
        self.notify(format!("Pareado com \"{name}\"!"), theme::OK);
        if !self.controller.server_running() {
            self.start_client();
        }
    }

    fn client_status_card(&mut self, ui: &mut Ui) {
        let running = self.controller.client_running();
        let server_running = self.controller.server_running();
        let status = self.controller.client_status.clone();
        let host_name = self.config.client.host.as_ref().map(|h| h.name.clone()).unwrap_or_default();
        theme::section(ui, &format!("Host pareado: {host_name}"), |ui| {
            ui.horizontal(|ui| {
                if running {
                    if theme::danger_button(ui, "⏹  Desconectar").clicked() {
                        self.controller.stop_client();
                        self.notify("Cliente parado.", theme::MUTED);
                    }
                    match &status.state {
                        ClientState::Connected { server_name, .. } => {
                            let text = match status.latency_ms {
                                Some(ms) => format!("Conectado a {server_name} · {ms} ms"),
                                None => format!("Conectado a {server_name}"),
                            };
                            let color =
                                if status.latency_ms.is_some_and(|ms| ms > multidesk_core::LATENCY_WARN_MS) {
                                    theme::WARN
                                } else {
                                    theme::OK
                                };
                            theme::pill(ui, &text, color);
                            if status.focus {
                                theme::pill(ui, "🖱 Recebendo mouse e teclado", theme::INDIGO);
                            }
                            if status.audio {
                                theme::pill(ui, "🔊 Áudio ativo", theme::ACCENT);
                            }
                        }
                        ClientState::Connecting { .. } => {
                            ui.spinner();
                            theme::pill(ui, &format!("Procurando {host_name}…"), theme::WARN);
                        }
                        ClientState::Retrying { reason } => {
                            ui.spinner();
                            theme::pill(ui, "Tentando de novo…", theme::WARN);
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

            if status.not_paired {
                ui.label(
                    RichText::new("⚠ O host não reconhece mais este computador. Pareie de novo.")
                        .color(theme::ERROR),
                );
            } else if let Some(err) = &status.last_error {
                ui.label(RichText::new(format!("⚠ {err}")).color(theme::ERROR));
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("🔗 Parear com outro host").clicked() {
                    self.client_ui.repair = true;
                }
                if ui.button("Desparear").on_hover_text("Esquece o host pareado").clicked() {
                    if self.controller.client_running() {
                        self.controller.stop_client();
                    }
                    self.persist(|c| c.client.host = None);
                    self.notify("Host esquecido.", theme::MUTED);
                }
            });
            theme::hint(
                ui,
                "O host é encontrado sozinho na rede, mesmo que o IP dele mude. \
                 Pressione Scroll Lock no host para trazer o mouse de volta.",
            );
        });
    }

    fn pairing_card(&mut self, ui: &mut Ui) {
        let pairing = self.controller.pairing();
        let busy = matches!(pairing, PairingState::Running);
        let discovery = self.controller.discovery();
        if self.config.network.discovery
            && !busy
            && !discovery.searching
            && discovery.last.is_none_or(|t| t.elapsed() >= REFRESH_EVERY)
        {
            self.controller.refresh_hosts(self.config.network.discovery_port);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));

        theme::section(ui, "Parear com um host", |ui| {
            theme::hint(
                ui,
                "Inicie o host no computador principal. Ele aparece abaixo; escolha-o e digite o \
                 código de 6 dígitos exibido na tela dele.",
            );
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Hosts na rede").strong());
                if discovery.searching {
                    ui.spinner();
                }
            });
            let hosts = discovery.hosts.clone();
            if hosts.is_empty() {
                let text = if !self.config.network.discovery {
                    "Busca automática desligada (Configurações → Avançado). Use o IP abaixo."
                } else if discovery.last.is_none() {
                    "Procurando…"
                } else {
                    "Nenhum host encontrado ainda. Confira se o host está iniciado e na mesma rede."
                };
                theme::hint(ui, text);
            }
            for h in &hosts {
                let addr = h.addr.to_string();
                let selected = self.client_ui.target.as_ref().is_some_and(|(_, a)| *a == addr);
                ui.horizontal(|ui| {
                    let label = format!("🖥  {}", h.info.name);
                    if h.compatible() {
                        if ui.selectable_label(selected, RichText::new(label).strong()).clicked() {
                            self.client_ui.target = Some((h.info.name.clone(), addr.clone()));
                        }
                        ui.label(RichText::new(h.addr.ip().to_string()).monospace().color(theme::MUTED));
                    } else {
                        ui.label(RichText::new(label).color(theme::MUTED));
                        ui.label(RichText::new("versão diferente — atualize os dois").color(theme::WARN));
                    }
                });
            }
            if hosts.len() == 1 && self.client_ui.target.is_none() && hosts[0].compatible() {
                self.client_ui.target = Some((hosts[0].info.name.clone(), hosts[0].addr.to_string()));
            }

            ui.add_space(2.0);
            egui::CollapsingHeader::new("Não aparece? Informe o IP do host").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.client_ui.manual)
                            .hint_text("192.168.0.10")
                            .font(egui::TextStyle::Monospace)
                            .desired_width(180.0),
                    );
                    let ip = self.client_ui.manual.trim().to_string();
                    if ui.add_enabled(!ip.is_empty(), egui::Button::new("Usar este IP")).clicked() {
                        self.client_ui.target = Some((ip.clone(), ip));
                    }
                });
                theme::hint(ui, "Os IPs do host aparecem no topo da janela do multidesk nele.");
            });

            ui.add_space(6.0);
            ui.separator();
            let Some((name, address)) = self.client_ui.target.clone() else {
                theme::hint(ui, "Escolha um host para continuar.");
                return;
            };
            ui.label(format!("Código exibido em \"{name}\":"));
            let mut submit = false;
            ui.horizontal(|ui| {
                let resp = ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut self.client_ui.code)
                        .hint_text("000 000")
                        .char_limit(CODE_LEN + 1)
                        .font(egui::FontId::monospace(26.0))
                        .desired_width(150.0),
                );
                let valid = normalize_code(&self.client_ui.code).is_some();
                submit |= valid && resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let clicked = ui
                    .add_enabled_ui(valid && !busy, |ui| theme::primary_button(ui, "🔗  Parear"))
                    .inner
                    .clicked();
                submit |= clicked;
                if busy {
                    ui.spinner();
                    ui.label("Pareando…");
                }
            });
            if let PairingState::Failed(err) = &pairing {
                ui.label(RichText::new(format!("⚠ {err}")).color(theme::ERROR));
            }
            if submit && !busy {
                let code = std::mem::take(&mut self.client_ui.code);
                self.controller.pair(self.config.clone(), address, code);
            }

            if self.config.client.host.is_some() && ui.button("Cancelar").clicked() {
                self.client_ui = ClientUi::default();
                self.controller.reset_pairing();
            }
        });
    }
}
