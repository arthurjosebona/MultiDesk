//! Componentes compartilhados entre as telas.

use egui::{RichText, Ui};
use multidesk_core::config::{virtual_cable, AudioConfig};

use crate::app::DeviceCache;
use crate::theme;

/// Papel para o qual o formulário de áudio é exibido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Client,
}

/// Formulário de áudio: só a escolha de dispositivos. Latência e portas
/// ficam em Configurações → Avançado.
pub fn audio_settings(ui: &mut Ui, audio: &mut AudioConfig, devices: &mut DeviceCache, role: Role) {
    devices.ensure();
    ui.checkbox(&mut audio.enabled, "Encaminhar áudio");
    ui.add_enabled_ui(audio.enabled, |ui| {
        let (capture, playback) = match role {
            Role::Host => (&mut audio.capture, &mut audio.playback),
            Role::Client => (&mut audio.client_capture, &mut audio.client_playback),
        };
        egui::Grid::new(("audio-grid", role as u8)).num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            let (cap_label, play_label) = match role {
                Role::Host => ("Microfone (enviado)", "Fone (áudio do cliente)"),
                Role::Client => ("Som enviado ao host", "Microfone do host toca em"),
            };

            ui.label(cap_label);
            let options = capture_options(devices, role);
            device_combo(ui, egui::IdSalt::new(("capture", role as u8)), capture, &options);
            ui.end_row();

            ui.label(play_label);
            let options = playback_options(devices, role);
            device_combo(ui, egui::IdSalt::new(("playback", role as u8)), playback, &options);
            ui.end_row();
        });

        if role == Role::Client && playback.eq_ignore_ascii_case("auto") && devices.error.is_none() {
            match virtual_cable(devices.outputs().map(|d| d.name.as_str())) {
                Some(cable) => theme::hint(
                    ui,
                    &format!(
                        "O microfone do host toca em \"{cable}\". No Discord, escolha a entrada correspondente (ex.: \"CABLE Output\") como microfone."
                    ),
                ),
                None => {
                    ui.label(
                        RichText::new(
                            "⚠ Nenhum cabo de áudio virtual encontrado: o microfone do host não será reproduzido neste computador.",
                        )
                        .color(theme::WARN),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Para usá-lo no Discord, instale o").color(theme::MUTED));
                        ui.hyperlink_to("VB-Audio Virtual Cable", "https://vb-audio.com/Cable/");
                        ui.label(RichText::new("e clique em Atualizar dispositivos.").color(theme::MUTED));
                    });
                }
            }
        }

        ui.horizontal(|ui| {
            if ui.button("🔄 Atualizar dispositivos").clicked() {
                devices.refresh();
            }
            if let Some(err) = &devices.error {
                ui.label(RichText::new(format!("⚠ {err}")).color(theme::ERROR));
            }
        });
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
    out.push(("none".into(), "🔇 Não enviar".into()));
    out
}

fn playback_options(devices: &DeviceCache, role: Role) -> Vec<DeviceOption> {
    let mut out = Vec::new();
    if role == Role::Client {
        out.push(("auto".to_string(), "🔌 Automático: cabo virtual (recomendado)".to_string()));
    }
    out.push(("default".to_string(), "🔈 Saída padrão do sistema".to_string()));
    for d in devices.outputs() {
        out.push((d.name.clone(), format!("🔈 {}", d.name)));
    }
    out.push(("none".to_string(), "🔇 Não reproduzir".to_string()));
    out
}

fn device_combo(ui: &mut Ui, id: egui::IdSalt, value: &mut String, options: &[DeviceOption]) {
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
