//! Componentes compartilhados entre as telas.

use egui::{RichText, Ui};
use multidesk_core::config::{cable_recording_side, virtual_cable, AudioConfig};

use crate::app::DeviceCache;
use crate::services::AudioLevels;
use crate::theme;

/// Papel para o qual o formulário de áudio é exibido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Client,
}

/// Formulário de áudio: só a escolha de dispositivos. Latência e portas
/// ficam em Configurações → Avançado.
pub fn audio_settings(
    ui: &mut Ui,
    audio: &mut AudioConfig,
    devices: &mut DeviceCache,
    role: Role,
    levels: Option<AudioLevels>,
) {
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

        if role == Role::Client && devices.error.is_none() {
            cable_hints(ui, playback, devices);
        }

        if let Some(levels) = levels {
            ui.add_space(4.0);
            let (sent, received) = match role {
                Role::Host => ("Microfone enviado", "Som do cliente recebido"),
                Role::Client => ("Som enviado ao host", "Microfone do host recebido"),
            };
            theme::level_meter(ui, sent, levels.sent);
            theme::level_meter(ui, received, levels.received);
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

/// Explica onde o microfone do host vai parar no cliente e confere se o
/// lado de gravação do cabo é o microfone padrão do Windows (apps como o
/// WhatsApp não deixam escolher e usam sempre o padrão).
fn cable_hints(ui: &mut Ui, playback: &str, devices: &DeviceCache) {
    let outputs: Vec<&str> = devices.outputs().map(|d| d.name.as_str()).collect();
    let target = if playback.eq_ignore_ascii_case("auto") {
        match virtual_cable(outputs.iter().copied()) {
            Some(cable) => cable.to_string(),
            None => {
                ui.label(
                    RichText::new(
                        "⚠ Nenhum cabo de áudio virtual encontrado: o microfone do host não será reproduzido                          neste computador.",
                    )
                    .color(theme::WARN),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Para usá-lo como microfone aqui, instale o").color(theme::MUTED));
                    ui.hyperlink_to("VB-Audio Virtual Cable", "https://vb-audio.com/Cable/");
                    ui.label(RichText::new("e clique em Atualizar dispositivos.").color(theme::MUTED));
                });
                return;
            }
        }
    } else {
        let wanted = playback.to_lowercase();
        match outputs.iter().find(|n| n.to_lowercase().contains(&wanted)) {
            Some(name) if virtual_cable([*name]).is_some() => name.to_string(),
            _ => return,
        }
    };

    let mic = cable_recording_side(&target);
    let input = devices.inputs().find(|d| d.name.eq_ignore_ascii_case(&mic));
    theme::hint(ui, &format!("O microfone do host toca em \"{target}\" e aparece aqui como \"{mic}\"."));
    match input {
        Some(d) if d.is_default => {
            ui.label(
                RichText::new(format!(
                    "✔ \"{mic}\" é o microfone padrão do Windows: WhatsApp, Discord e outros apps o usam."
                ))
                .color(theme::OK),
            );
        }
        Some(_) => {
            ui.label(
                RichText::new(format!(
                    "⚠ \"{mic}\" não é o microfone padrão do Windows. Apps que não deixam escolher o microfone                      (como o WhatsApp) não vão ouvir o host."
                ))
                .color(theme::WARN),
            );
            ui.horizontal_wrapped(|ui| {
                theme::hint(
                    ui,
                    "Defina-o como padrão em Som → Gravação, ou escolha-o nas configurações de cada app.",
                );
                if cfg!(windows) && ui.button("🔧 Abrir configurações de gravação").clicked() {
                    open_recording_settings();
                }
            });
        }
        None => {
            theme::hint(ui, &format!("Em cada app (Discord, WhatsApp…), escolha \"{mic}\" como microfone."))
        }
    }
}

/// Abre a aba Gravação do painel de som do Windows.
fn open_recording_settings() {
    if let Err(e) = std::process::Command::new("control.exe").arg("mmsys.cpl,,1").spawn() {
        tracing::warn!(%e, "não foi possível abrir as configurações de som");
    }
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
