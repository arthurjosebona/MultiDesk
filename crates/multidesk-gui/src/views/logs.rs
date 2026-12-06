//! Tela de logs.

use egui::{Color32, RichText, Ui};
use tracing::Level;

use crate::app::MultideskApp;
use crate::logs::{CaptureLevel, LogEntry};
use crate::theme;

const LEVELS: [(Level, &str); 5] = [
    (Level::ERROR, "Erros"),
    (Level::WARN, "Avisos e acima"),
    (Level::INFO, "Info e acima"),
    (Level::DEBUG, "Debug e acima"),
    (Level::TRACE, "Tudo"),
];

/// Estado da tela de logs.
#[derive(Debug)]
pub struct LogViewState {
    min_level: Level,
    search: String,
    autoscroll: bool,
    /// Linhas filtradas em cache; recalculadas só quando algo muda.
    cache: Vec<LogEntry>,
    cache_key: Option<(u64, Level, String)>,
}

impl Default for LogViewState {
    fn default() -> Self {
        Self {
            min_level: Level::TRACE,
            search: String::new(),
            autoscroll: true,
            cache: Vec::new(),
            cache_key: None,
        }
    }
}

fn level_color(level: Level) -> Color32 {
    match level {
        Level::ERROR => theme::ERROR,
        Level::WARN => theme::WARN,
        Level::INFO => theme::ACCENT,
        Level::DEBUG => theme::INDIGO,
        Level::TRACE => theme::MUTED,
    }
}

impl MultideskApp {
    pub(crate) fn logs_view(&mut self, ui: &mut Ui) {
        ui.heading(RichText::new("Logs").strong());
        theme::hint(ui, "Eventos do host, do cliente e do áudio. Eventos de teclado nunca aparecem aqui.");
        ui.add_space(4.0);

        // Barra de ferramentas.
        ui.horizontal_wrapped(|ui| {
            ui.label("Mostrar");
            let current = LEVELS.iter().find(|(l, _)| *l == self.log_view.min_level).map_or("", |(_, s)| s);
            egui::ComboBox::from_id_salt("log-filter").selected_text(current).show_ui(ui, |ui| {
                for (level, label) in LEVELS {
                    ui.selectable_value(&mut self.log_view.min_level, level, label);
                }
            });

            ui.label("Capturar");
            let mut capture = self.log_control.level();
            egui::ComboBox::from_id_salt("log-capture").selected_text(capture.label()).show_ui(ui, |ui| {
                for level in CaptureLevel::ALL {
                    ui.selectable_value(&mut capture, level, level.label());
                }
            });
            self.log_control.set_level(capture);

            ui.add(
                egui::TextEdit::singleline(&mut self.log_view.search)
                    .hint_text("🔍 filtrar…")
                    .desired_width(180.0),
            );
            ui.checkbox(&mut self.log_view.autoscroll, "Rolar automaticamente");
        });
        ui.horizontal(|ui| {
            if ui.button("📋 Copiar").on_hover_text("Copia as linhas filtradas").clicked() {
                let text = self.log_view.cache.iter().map(LogEntry::to_line).collect::<Vec<_>>().join("\n");
                ui.ctx().copy_text(text);
                self.notify(format!("{} linhas copiadas.", self.log_view.cache.len()), theme::ACCENT);
            }
            if ui.button("💾 Salvar em arquivo").clicked() {
                self.save_logs();
            }
            if ui.button("🗑 Limpar").clicked() {
                self.logs.clear();
            }
            ui.label(
                RichText::new(format!("{} de {} linhas", self.log_view.cache.len(), self.logs.len()))
                    .color(theme::MUTED),
            );
        });
        ui.add_space(4.0);

        // Atualiza o cache se houver linhas novas ou filtros diferentes.
        let key = (self.logs.generation(), self.log_view.min_level, self.log_view.search.clone());
        if self.log_view.cache_key.as_ref() != Some(&key) {
            self.log_view.cache = self.logs.snapshot(key.1, &key.2);
            self.log_view.cache_key = Some(key);
        }

        theme::card().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let entries = &self.log_view.cache;
            if entries.is_empty() {
                theme::hint(ui, "Nenhuma linha para mostrar.");
                return;
            }
            let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .stick_to_bottom(self.log_view.autoscroll)
                .show_rows(ui, row_height, entries.len(), |ui, range| {
                    for entry in &entries[range] {
                        log_row(ui, entry);
                    }
                });
        });
    }

    fn save_logs(&mut self) {
        let dir = self.config_path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        let file = dir.join(format!("multidesk-log-{}.txt", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        let text = self.log_view.cache.iter().map(LogEntry::to_line).collect::<Vec<_>>().join("\n");
        let result = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, text));
        match result {
            Ok(()) => self.notify(format!("Logs salvos em {}", file.display()), theme::OK),
            Err(e) => self.notify(format!("Não foi possível salvar os logs: {e}"), theme::ERROR),
        }
    }
}

fn log_row(ui: &mut Ui, entry: &LogEntry) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(RichText::new(&entry.time).monospace().color(theme::MUTED));
        let color = level_color(entry.level);
        ui.label(RichText::new(format!("{:<5}", entry.level)).monospace().strong().color(color));
        ui.label(RichText::new(short_target(&entry.target)).monospace().color(theme::MUTED));
        let msg = RichText::new(&entry.message).monospace();
        let msg = if entry.level <= Level::WARN { msg.color(color) } else { msg };
        ui.add(egui::Label::new(msg).extend());
    });
}

/// `multidesk_daemon::session` → `daemon`.
fn short_target(target: &str) -> String {
    let first = target.split("::").next().unwrap_or(target);
    let short = first.strip_prefix("multidesk_").unwrap_or(first);
    format!("{short:<7}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_targets() {
        assert_eq!(short_target("multidesk_daemon::session").trim(), "daemon");
        assert_eq!(short_target("cpal").trim(), "cpal");
    }
}
