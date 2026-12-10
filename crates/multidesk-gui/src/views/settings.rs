//! Tela de configurações, com as opções de rede escondidas em "Avançado".

use egui::{RichText, Ui};
use multidesk_core::{DEFAULT_CONTROL_PORT, DEFAULT_DISCOVERY_PORT};

use crate::app::MultideskApp;
use crate::theme;

impl MultideskApp {
    pub(crate) fn settings_view(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading(RichText::new("Configurações").strong());
            theme::hint(ui, "Clique em 💾 Salvar na barra inferior para gravar as mudanças.");
            ui.add_space(6.0);

            theme::section(ui, "Este computador", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Nome");
                    ui.add(egui::TextEdit::singleline(&mut self.config.name).desired_width(240.0));
                });
                theme::hint(ui, "É o nome que os outros computadores veem na busca e na aba Monitores.");
                ui.add_space(4.0);
                ui.checkbox(&mut self.config.server.autostart, "Iniciar o host ao abrir o multidesk");
                ui.checkbox(
                    &mut self.config.client.autostart,
                    "Conectar ao host pareado ao abrir o multidesk (modo cliente)",
                );
                ui.checkbox(
                    &mut self.config.clipboard.enabled,
                    "Compartilhar a área de transferência (texto e imagens) entre os computadores",
                );
            });
            ui.add_space(6.0);
            self.background_card(ui, None);
            ui.add_space(6.0);

            theme::section(ui, "Avançado", |ui| {
                egui::CollapsingHeader::new("Rede e portas").default_open(false).show(ui, |ui| {
                    theme::hint(
                        ui,
                        "Normalmente nada aqui precisa mudar: as portas são escolhidas sozinhas e o \
                         host é encontrado pela busca automática.",
                    );
                    ui.add_space(4.0);
                    egui::Grid::new("advanced").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                        ui.label("Porta TCP do host");
                        ui.horizontal(|ui| {
                            let mut port = self.config.server.listen.port();
                            if ui.add(egui::DragValue::new(&mut port).range(1..=65535)).changed() {
                                self.config.server.listen.set_port(port);
                            }
                            theme::hint(ui, "se ocupada, usa a próxima livre");
                        });
                        ui.end_row();

                        ui.label("Porta UDP do áudio");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut self.config.audio.port).range(0..=65535));
                            theme::hint(ui, "0 = automática");
                        });
                        ui.end_row();

                        ui.label("Busca automática");
                        ui.checkbox(&mut self.config.network.discovery, "encontrar hosts na rede local");
                        ui.end_row();

                        ui.label("Porta UDP da busca");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut self.config.network.discovery_port)
                                    .range(1..=65535),
                            );
                            theme::hint(ui, "igual em todos os computadores");
                        });
                        ui.end_row();

                        ui.label("Endereço fixo do host");
                        let mut server = self.config.client.server.clone().unwrap_or_default();
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut server)
                                .hint_text("vazio = encontrar sozinho")
                                .font(egui::TextStyle::Monospace)
                                .desired_width(220.0),
                        );
                        if resp.changed() {
                            let trimmed = server.trim();
                            self.config.client.server = (!trimmed.is_empty()).then(|| trimmed.to_string());
                        }
                        ui.end_row();

                        ui.label("Reconectar a cada");
                        ui.add(
                            egui::DragValue::new(&mut self.config.client.reconnect_secs)
                                .range(1..=300)
                                .suffix(" s"),
                        );
                        ui.end_row();
                    });
                    ui.add_space(4.0);
                    if ui.button("Restaurar padrões de rede").clicked() {
                        self.config.server.listen.set_port(DEFAULT_CONTROL_PORT);
                        self.config.audio.port = 0;
                        self.config.network.discovery = true;
                        self.config.network.discovery_port = DEFAULT_DISCOVERY_PORT;
                        self.config.client.server = None;
                    }
                    theme::hint(
                        ui,
                        "Se o firewall bloquear, libere o multidesk (TCP e UDP) para redes privadas.",
                    );
                });

                egui::CollapsingHeader::new("Áudio").default_open(false).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Latência alvo");
                        ui.add(
                            egui::Slider::new(&mut self.config.audio.target_latency_ms, 10..=200)
                                .suffix(" ms"),
                        );
                    });
                    theme::hint(ui, "Valores maiores evitam cortes em redes Wi-Fi instáveis.");
                });

                egui::CollapsingHeader::new("Arquivo de configuração").default_open(false).show(ui, |ui| {
                    ui.monospace(self.config_path.display().to_string());
                    if !self.config.id.is_empty() {
                        ui.label(
                            RichText::new(format!("ID do dispositivo: {}", self.config.id))
                                .color(theme::MUTED),
                        );
                    }
                });
            });
        });
    }
}
