//! Cartão "Segundo plano": rodar o host ou o cliente sem a janela aberta.

use egui::{RichText, Ui};
use multidesk_core::config::Role;

use crate::app::MultideskApp;
use crate::background::cli_exe;
use crate::theme;

impl MultideskApp {
    /// Mostra o estado do serviço em segundo plano e as ações dele.
    /// `fixed_role` vem das abas Host/Cliente; em Configurações, o papel é
    /// escolhido no próprio cartão.
    pub(crate) fn background_card(&mut self, ui: &mut Ui, fixed_role: Option<Role>) {
        let state = self.background.state();
        let busy = state.busy.is_some();
        let login = if cfg!(windows) { "ao entrar no Windows" } else { "ao entrar na sessão" };
        theme::section(ui, "Segundo plano (sem janela)", |ui| {
            match state.status {
                Some(s) => theme::status_line(
                    ui,
                    &format!("Rodando em segundo plano como {} (PID {})", s.role.label(), s.pid),
                    theme::OK,
                    true,
                ),
                None if !state.checked => theme::status_line(ui, "Verificando…", theme::MUTED, false),
                None => theme::status_line(ui, "Não está rodando em segundo plano", theme::MUTED, false),
            }
            ui.add_space(4.0);

            if cli_exe().is_none() {
                ui.label(
                    RichText::new(format!(
                        "⚠ O executável \"multidesk{}\" não está na pasta da interface; \
                         reinstale o multidesk para usar o segundo plano.",
                        std::env::consts::EXE_SUFFIX
                    ))
                    .color(theme::WARN),
                );
                return;
            }

            let role = match fixed_role {
                Some(role) => Some(role),
                None => {
                    ui.horizontal(|ui| {
                        ui.label("Papel deste computador:");
                        ui.radio_value(&mut self.config.role, Some(Role::Host), "Host (principal)");
                        ui.radio_value(&mut self.config.role, Some(Role::Client), "Cliente");
                    });
                    self.config.role
                }
            };
            let needs_pairing = role == Some(Role::Client) && self.config.client.host.is_none();

            ui.horizontal(|ui| {
                let label = match role {
                    Some(r) if state.status.is_some_and(|s| s.role == r) => {
                        "🌙  Fechar a janela (continua rodando)".to_string()
                    }
                    Some(r) => format!("🌙  Rodar {} em segundo plano e fechar", r.label()),
                    None => "🌙  Rodar em segundo plano e fechar".to_string(),
                };
                let enabled = !busy && role.is_some() && !needs_pairing;
                let resp = ui.add_enabled_ui(enabled, |ui| theme::primary_button(ui, &label)).inner;
                if needs_pairing {
                    resp.on_disabled_hover_text("Pareie com um host primeiro (aba Cliente).");
                } else if role.is_none() {
                    resp.on_disabled_hover_text("Escolha o papel deste computador.");
                } else if let (true, Some(role)) = (resp.clicked(), role) {
                    self.run_in_background(role);
                }
                if state.status.is_some()
                    && ui.add_enabled(!busy, egui::Button::new("⏹  Parar segundo plano")).clicked()
                {
                    self.background.stop();
                }
                if let Some(text) = state.busy {
                    ui.spinner();
                    ui.label(RichText::new(text).color(theme::MUTED));
                }
            });

            let mut on = state.autostart.unwrap_or(false);
            let resp = ui.add_enabled(
                state.autostart.is_some() && !busy,
                egui::Checkbox::new(&mut on, format!("Iniciar em segundo plano {login}")),
            );
            if resp.changed() {
                self.background.set_autostart(on);
            }
            theme::hint(
                ui,
                "A janela só é necessária para configurar. Depois, abra o \"multidesk\" (terminal) \
                 com um duplo clique — ou ligue o início automático — e ele roda sozinho, lembrando \
                 papel, pareamento, monitores e áudio. O que for salvo aqui é aplicado ao \
                 serviço automaticamente. Para parar: multidesk stop.",
            );
        });
    }
}
