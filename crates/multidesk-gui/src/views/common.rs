//! Componentes compartilhados entre as telas de host e cliente.

use egui::{RichText, Ui};
use multidesk_core::config::AudioConfig;
use multidesk_core::crypto::SharedKey;

use crate::app::{DeviceCache, MultideskApp};
use crate::theme;

/// Papel para o qual o formulário de áudio é exibido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Client,
}

impl MultideskApp {
    /// Campo de nome do computador.
    pub(crate) fn name_field(&mut self, ui: &mut Ui, help: &str) {
        ui.horizontal(|ui| {
            ui.label("Nome deste computador");
            ui.add(egui::TextEdit::singleline(&mut self.config.name).desired_width(220.0));
        });
        theme::hint(ui, help);
    }

    /// Editor da chave compartilhada.
    pub(crate) fn secret_editor(&mut self, ui: &mut Ui, role: Role) {
        let valid = SharedKey::from_hex(&self.config.secret).is_ok();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.config.secret)
                    .password(!self.show_secret)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(ui.available_width() - 120.0),
            );
            let eye = if self.show_secret { "🙈" } else { "👁" };
            if ui.button(eye).on_hover_text("Mostrar/ocultar").clicked() {
                self.show_secret = !self.show_secret;
            }
            if ui.button("📋").on_hover_text("Copiar chave").clicked() {
                ui.ctx().copy_text(self.config.secret.clone());
                self.notify("Chave copiada. Cole-a no campo de chave do cliente.", theme::ACCENT);
            }
        });
        if !valid {
            ui.label(RichText::new("⚠ A chave deve ter 64 caracteres hexadecimais.").color(theme::ERROR));
        }
        match role {
            Role::Host => {
                theme::hint(
                    ui,
                    "Copie esta chave para cada cliente. Quem tiver a chave pode controlar o cliente.",
                );
                if self.confirm_new_key {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Gerar nova chave? Os clientes precisarão da nova.")
                                .color(theme::WARN),
                        );
                        if ui.button("Sim, gerar").clicked() {
                            self.config.secret = SharedKey::generate().to_hex();
                            self.confirm_new_key = false;
                            self.notify("Nova chave gerada. Salve e copie para os clientes.", theme::WARN);
                        }
                        if ui.button("Cancelar").clicked() {
                            self.confirm_new_key = false;
                        }
                    });
                } else if ui.button("🔑 Gerar nova chave").clicked() {
                    self.confirm_new_key = true;
                }
            }
            Role::Client => {
                theme::hint(ui, "Cole aqui a chave exibida na tela Host do computador principal.");
            }
        }
    }
}

/// Formulário de áudio. Retorna `true` se o usuário pediu para recarregar
/// a lista de dispositivos.
pub fn audio_settings(ui: &mut Ui, audio: &mut AudioConfig, devices: &mut DeviceCache, role: Role) {
    devices.ensure();
    ui.checkbox(&mut audio.enabled, "Encaminhar áudio");
    ui.add_enabled_ui(audio.enabled, |ui| {
        egui::Grid::new(("audio-grid", role as u8)).num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            let (cap_label, play_label) = match role {
                Role::Host => ("Microfone (enviado)", "Fone (áudio do cliente)"),
                Role::Client => ("Som enviado ao host", "Microfone do host toca em"),
            };

            ui.label(cap_label);
            let options = capture_options(devices, role);
            device_combo(ui, "capture", &mut audio.capture, &options);
            ui.end_row();

            ui.label(play_label);
            let options = playback_options(devices);
            device_combo(ui, "playback", &mut audio.playback, &options);
            ui.end_row();

            ui.label("Latência alvo");
            ui.add(egui::Slider::new(&mut audio.target_latency_ms, 10..=200).suffix(" ms"));
            ui.end_row();

            ui.label("Porta UDP");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut audio.port).range(0..=65535));
                if role == Role::Client {
                    theme::hint(ui, "0 = automática");
                }
            });
            ui.end_row();
        });

        ui.horizontal(|ui| {
            if ui.button("🔄 Atualizar dispositivos").clicked() {
                devices.refresh();
            }
            if let Some(err) = &devices.error {
                ui.label(RichText::new(format!("⚠ {err}")).color(theme::ERROR));
            }
        });
        if role == Role::Client {
            theme::hint(
                ui,
                "Para o Discord: toque o microfone do host em um cabo virtual (ex.: \"CABLE Input\") \
                 e escolha \"CABLE Output\" como microfone no Discord.",
            );
        }
    });
}

/// (valor gravado na configuração, rótulo exibido)
type DeviceOption = (String, String);

fn capture_options(devices: &DeviceCache, role: Role) -> Vec<DeviceOption> {
    let mut out = Vec::new();
    if role == Role::Client && cfg!(windows) {
        out.push(("loopback".into(), "🔊 Som do sistema (saída padrão)".into()));
        for d in devices.outputs() {
            out.push((format!("loopback:{}", d.name), format!("🔊 Som de: {}", d.name)));
        }
    }
    out.push(("default".into(), "🎤 Entrada padrão do sistema".into()));
    for d in devices.inputs() {
        out.push((d.name.clone(), format!("🎤 {}", d.name)));
    }
    out
}

fn playback_options(devices: &DeviceCache) -> Vec<DeviceOption> {
    let mut out = vec![("default".to_string(), "🔈 Saída padrão do sistema".to_string())];
    for d in devices.outputs() {
        out.push((d.name.clone(), format!("🔈 {}", d.name)));
    }
    out
}

fn device_combo(ui: &mut Ui, id: &str, value: &mut String, options: &[DeviceOption]) {
    let current = options
        .iter()
        .find(|(v, _)| v.eq_ignore_ascii_case(value))
        .map_or_else(|| format!("“{value}” (personalizado)"), |(_, l)| l.clone());
    egui::ComboBox::from_id_salt(id)
        .selected_text(current)
        .width(ui.available_width().clamp(160.0, 300.0))
        .show_ui(ui, |ui| {
            for (v, label) in options {
                ui.selectable_value(value, v.clone(), label);
            }
        });
}
