//! Estrutura principal da interface: barra de IPs, navegação e telas.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align, Color32, Layout, RichText, TextureHandle};
use multidesk_audio::DeviceInfo;
use multidesk_core::config::{default_name, Config, Role};
use multidesk_core::input::ScreenSize;

use crate::background::{Background, Outcome};
use crate::logs::{LogBuffer, LogControl};
use crate::net::LocalIps;
use crate::services::{ClientState, Controller};
use crate::theme;
use crate::views::client::ClientUi;
use crate::views::layout::LayoutEditor;
use crate::views::logs::LogViewState;

/// Telas da interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Host,
    Client,
    Layout,
    Logs,
    Settings,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Host, Tab::Client, Tab::Layout, Tab::Logs, Tab::Settings];

    fn label(self) -> &'static str {
        match self {
            Tab::Host => "🖥  Host",
            Tab::Client => "💻  Cliente",
            Tab::Layout => "🗺  Monitores",
            Tab::Logs => "📜  Logs",
            Tab::Settings => "⚙  Configurações",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Tab::Host => "host",
            Tab::Client => "cliente",
            Tab::Layout => "monitores",
            Tab::Logs => "logs",
            Tab::Settings => "configuracoes",
        }
    }
}

/// Dispositivos de áudio carregados sob demanda.
#[derive(Debug, Default)]
pub struct DeviceCache {
    pub list: Vec<DeviceInfo>,
    pub error: Option<String>,
    loaded: bool,
}

impl DeviceCache {
    pub fn ensure(&mut self) {
        if !self.loaded {
            self.refresh();
        }
    }

    pub fn refresh(&mut self) {
        self.loaded = true;
        match multidesk_audio::list_devices() {
            Ok(list) => {
                self.list = list;
                self.error = None;
            }
            Err(e) => {
                self.list.clear();
                self.error = Some(e.to_string());
            }
        }
    }

    pub fn inputs(&self) -> impl Iterator<Item = &DeviceInfo> {
        self.list.iter().filter(|d| d.is_input)
    }

    pub fn outputs(&self) -> impl Iterator<Item = &DeviceInfo> {
        self.list.iter().filter(|d| d.is_output)
    }
}

/// Modo de captura automática de telas (`MULTIDESK_GUI_SNAPSHOT=<pasta>`),
/// usado para documentação e verificação visual: percorre as telas, salva
/// um PNG de cada e fecha a janela.
#[derive(Debug)]
struct Snapshot {
    dir: PathBuf,
    step: usize,
    frames: u32,
    /// Início da exibição da tela atual (tarefas em segundo plano, como a
    /// busca de hosts, precisam de um tempo para aparecer).
    since: Option<Instant>,
    pending: Arc<AtomicBool>,
}

/// Aplicação.
pub struct MultideskApp {
    pub(crate) config: Config,
    pub(crate) config_path: PathBuf,
    saved: Config,
    pub(crate) tab: Tab,
    pub(crate) controller: Controller,
    pub(crate) ips: LocalIps,
    pub(crate) logs: LogBuffer,
    pub(crate) log_control: LogControl,
    pub(crate) log_view: LogViewState,
    pub(crate) devices: DeviceCache,
    pub(crate) client_ui: ClientUi,
    /// Cliente pareado aguardando confirmação para ser esquecido.
    pub(crate) confirm_forget: Option<String>,
    pub(crate) layout: LayoutEditor,
    pub(crate) detected_screen: Option<ScreenSize>,
    /// Serviço em segundo plano (CLI) desta mesma configuração.
    pub(crate) background: Background,
    /// Início automático da interface aguardando a primeira consulta ao
    /// segundo plano (para não rodar host/cliente duas vezes).
    pending_autostart: bool,
    /// Papel a iniciar aqui assim que o segundo plano terminar de parar.
    pending_start: Option<Role>,
    /// Fechar a janela quando o segundo plano confirmar o início.
    close_after_start: bool,
    toast: Option<(String, Color32, Instant)>,
    logo: Option<TextureHandle>,
    snapshot: Option<Snapshot>,
}

impl MultideskApp {
    pub fn new(cc: &eframe::CreationContext<'_>, logs: LogBuffer, log_control: LogControl) -> Self {
        theme::apply(&cc.egui_ctx);

        let config_path = std::env::var_os("MULTIDESK_CONFIG")
            .map(PathBuf::from)
            .or_else(|| Config::default_path().ok())
            .unwrap_or_else(|| PathBuf::from("multidesk.toml"));
        let (mut config, first_run) = match Config::load(&config_path) {
            Ok(c) => (c, false),
            Err(e) => {
                if config_path.exists() {
                    tracing::error!(%e, "configuração inválida; usando valores padrão");
                }
                (Config::new(&default_name()), true)
            }
        };
        // Arquivos antigos ganham identificador; gravado sem perguntar.
        let upgraded = config.ensure_id() && !first_run;
        if upgraded {
            if let Err(e) = config.save(&config_path) {
                tracing::warn!(%e, "não foi possível atualizar a configuração");
            }
        }
        tracing::info!(arquivo = %config_path.display(), "configuração carregada");

        let detected_screen = multidesk_input::screen_size().ok();
        let snapshot = std::env::var_os("MULTIDESK_GUI_SNAPSHOT").map(|dir| Snapshot {
            dir: PathBuf::from(dir),
            step: 0,
            frames: 0,
            since: None,
            pending: Arc::new(AtomicBool::new(false)),
        });

        let background = Background::new(config_path.clone());
        let mut app = Self {
            saved: if first_run { Config { name: String::new(), ..config.clone() } } else { config.clone() },
            config,
            config_path,
            tab: Tab::Host,
            controller: Controller::default(),
            ips: LocalIps::default(),
            logs,
            log_control,
            log_view: LogViewState::default(),
            devices: DeviceCache::default(),
            client_ui: ClientUi::default(),
            confirm_forget: None,
            layout: LayoutEditor::default(),
            detected_screen,
            background,
            pending_autostart: false,
            pending_start: None,
            close_after_start: false,
            toast: None,
            logo: load_logo(&cc.egui_ctx),
            snapshot,
        };
        if first_run {
            // Uma configuração nova já nasce gravada: não há nada a revisar.
            app.save_config();
            app.notify(
                "Bem-vindo! Escolha Host neste computador principal ou Cliente no outro.",
                theme::ACCENT,
            );
        }
        // O início automático espera a primeira consulta ao segundo plano.
        app.pending_autostart = app.snapshot.is_none();
        app
    }

    /// Acompanha o serviço em segundo plano e conclui ações pendentes.
    fn poll_background(&mut self, ctx: &egui::Context) {
        if self.pending_autostart && self.background.state().checked {
            self.pending_autostart = false;
            if let Some(s) = self.background.running() {
                if s.role == Role::Client {
                    self.tab = Tab::Client;
                }
                self.notify(
                    format!(
                        "O multidesk já está rodando em segundo plano como {}. Iniciar aqui o interrompe.",
                        s.role.label()
                    ),
                    theme::ACCENT,
                );
            } else if self.config.server.autostart {
                self.start_server();
            } else if self.config.client.autostart && self.config.client.host.is_some() {
                self.tab = Tab::Client;
                self.start_client();
            }
        }
        match self.background.take_outcome() {
            Some(Outcome::Started) => {
                if std::mem::take(&mut self.close_after_start) {
                    tracing::info!("serviço entregue ao segundo plano; fechando a janela");
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.notify("Rodando em segundo plano.", theme::OK);
                }
            }
            Some(Outcome::Stopped) => match self.pending_start.take() {
                Some(Role::Host) => self.start_server(),
                Some(Role::Client) => self.start_client(),
                None => self.notify("Segundo plano parado.", theme::MUTED),
            },
            Some(Outcome::Failed(e)) => {
                self.pending_start = None;
                self.close_after_start = false;
                self.notify(e, theme::ERROR);
            }
            None => {}
        }
    }

    /// Para o serviço em segundo plano, se houver, antes de iniciar `role`
    /// nesta janela. Retorna `true` se é preciso esperar.
    fn defer_until_background_stops(&mut self, role: Role) -> bool {
        if self.background.running().is_none() {
            return false;
        }
        self.pending_start = Some(role);
        self.background.stop();
        self.notify("Parando o multidesk em segundo plano para iniciar aqui…", theme::ACCENT);
        true
    }

    /// Grava o papel, entrega o serviço à CLI em segundo plano e fecha a
    /// janela quando ele confirmar.
    pub(crate) fn run_in_background(&mut self, role: Role) {
        if role == Role::Client && self.config.client.host.is_none() {
            self.notify("Pareie com um host antes de rodar o cliente em segundo plano.", theme::WARN);
            return;
        }
        self.config.role = Some(role);
        if !self.save_config() {
            return;
        }
        // Libera portas e dispositivos de áudio para o processo em segundo plano.
        self.controller.stop_server();
        self.controller.stop_client();
        self.close_after_start = true;
        self.background.start();
    }

    /// Aplica uma mudança que deve ir direto para o disco (pareamentos),
    /// sem gravar junto outras edições ainda não salvas.
    pub(crate) fn persist(&mut self, change: impl Fn(&mut Config)) {
        change(&mut self.config);
        change(&mut self.saved);
        if let Err(e) = self.saved.save(&self.config_path) {
            self.notify(format!("Não foi possível salvar: {e}"), theme::ERROR);
        }
    }

    /// Mostra uma mensagem temporária na barra inferior.
    pub(crate) fn notify(&mut self, text: impl Into<String>, color: Color32) {
        self.toast = Some((text.into(), color, Instant::now()));
    }

    pub(crate) fn has_unsaved_changes(&self) -> bool {
        self.config != self.saved
    }

    /// Valida e grava a configuração. Retorna `false` em caso de erro.
    pub(crate) fn save_config(&mut self) -> bool {
        match self.config.save(&self.config_path) {
            Ok(()) => {
                self.saved = self.config.clone();
                tracing::info!(arquivo = %self.config_path.display(), "configuração salva");
                true
            }
            Err(e) => {
                self.notify(format!("Não foi possível salvar: {e}"), theme::ERROR);
                false
            }
        }
    }

    pub(crate) fn start_server(&mut self) {
        if self.defer_until_background_stops(Role::Host) {
            return;
        }
        // O último papel usado é o que roda em segundo plano depois.
        self.config.role = Some(Role::Host);
        if !self.save_config() {
            return;
        }
        match self.controller.start_server(self.config.clone()) {
            Ok(()) => self.notify("Servidor iniciado.", theme::OK),
            Err(e) => self.notify(format!("Falha ao iniciar o servidor: {e:#}"), theme::ERROR),
        }
    }

    pub(crate) fn start_client(&mut self) {
        if self.config.client.host.is_none() {
            self.notify("Pareie com um host antes de conectar.", theme::WARN);
            return;
        }
        if self.defer_until_background_stops(Role::Client) {
            return;
        }
        self.config.role = Some(Role::Client);
        if !self.save_config() {
            return;
        }
        match self.controller.start_client(self.config.clone()) {
            Ok(()) => self.notify("Cliente iniciado.", theme::OK),
            Err(e) => self.notify(format!("Falha ao iniciar o cliente: {e:#}"), theme::ERROR),
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            if let Some(logo) = &self.logo {
                ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(28.0, 28.0)));
            }
            ui.label(RichText::new("multidesk").strong().size(19.0));
            ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).color(theme::MUTED).size(12.0));
            ui.separator();

            ui.label(RichText::new("Seus IPs:").color(theme::MUTED));
            let all: Vec<_> = self.ips.get().to_vec();
            if all.is_empty() {
                theme::pill(ui, "sem rede", theme::WARN);
            }
            // IPv4 de adaptadores físicos aparecem direto; o resto fica no "+N".
            let shown: Vec<_> = crate::net::primary(&all).into_iter().take(4).collect();
            let hidden: Vec<_> = all.iter().filter(|i| !shown.contains(i)).collect();
            for ip in &shown {
                let text = ip.ip.to_string();
                let resp = ui
                    .add(
                        egui::Button::new(RichText::new(&text).monospace().strong().color(theme::ACCENT))
                            .frame(true),
                    )
                    .on_hover_text(format!("Interface: {}\nClique para copiar.", ip.interface));
                if resp.clicked() {
                    ui.ctx().copy_text(text.clone());
                    self.notify(format!("IP {text} copiado."), theme::ACCENT);
                }
            }
            if !hidden.is_empty() {
                let list = hidden
                    .iter()
                    .map(|i| format!("{}  ({})", i.ip, i.interface))
                    .collect::<Vec<_>>()
                    .join("\n");
                ui.label(RichText::new(format!("+{}", hidden.len())).color(theme::MUTED))
                    .on_hover_text(format!("Outros endereços:\n{list}"));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                self.status_pills(ui);
            });
        });
    }

    fn status_pills(&self, ui: &mut egui::Ui) {
        let background = self.background.running();
        if let Some(s) = background {
            theme::pill(ui, &format!("Segundo plano · {}", s.role.label()), theme::INDIGO);
        }
        let c = &self.controller.client_status;
        if self.controller.client_running() {
            match &c.state {
                ClientState::Connected { server_name, .. } => {
                    let text = if c.focus {
                        format!("Cliente · controlado por {server_name}")
                    } else {
                        format!("Cliente · conectado a {server_name}")
                    };
                    theme::pill(ui, &text, theme::OK);
                }
                ClientState::Retrying { .. } => theme::pill(ui, "Cliente · reconectando", theme::WARN),
                _ => theme::pill(ui, "Cliente · conectando", theme::WARN),
            }
        }
        let s = &self.controller.server_status;
        if self.controller.server_running() {
            let n = s.peers.len();
            let text = match (&s.focus, n) {
                (Some(peer), _) => format!("Host · controlando {peer}"),
                (None, 0) => "Host · aguardando clientes".to_string(),
                (None, 1) => "Host · 1 cliente".to_string(),
                (None, n) => format!("Host · {n} clientes"),
            };
            theme::pill(ui, &text, if n > 0 { theme::OK } else { theme::ACCENT });
        }
        if !self.controller.server_running() && !self.controller.client_running() && background.is_none() {
            theme::pill(ui, "Parado", theme::MUTED);
        }
    }

    fn navigation(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        for tab in Tab::ALL {
            let selected = self.tab == tab;
            let text = RichText::new(tab.label()).size(15.5);
            let text = if selected { text.strong().color(Color32::WHITE) } else { text };
            let button =
                egui::Button::selectable(selected, text).min_size(egui::vec2(ui.available_width(), 40.0));
            if ui.add(button).clicked() {
                self.tab = tab;
            }
        }

        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(8.0);
            theme::hint(ui, "Scroll Lock devolve o\nfoco ao host.");
            ui.separator();
            let s = &self.controller.server_status;
            if self.controller.server_running() {
                theme::status_line(ui, &format!("Host ativo ({})", s.peers.len()), theme::OK, true);
            } else {
                theme::status_line(ui, "Host parado", theme::MUTED, false);
            }
            let (text, color) = match (&self.controller.client_status.state, self.controller.client_running())
            {
                (ClientState::Connected { .. }, true) => ("Cliente conectado", theme::OK),
                (_, true) => ("Cliente conectando", theme::WARN),
                _ => ("Cliente parado", theme::MUTED),
            };
            theme::status_line(ui, text, color, color != theme::MUTED);
        });
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some((text, color, at)) = &self.toast {
                if at.elapsed() < Duration::from_secs(6) {
                    ui.label(RichText::new(text).color(*color));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.has_unsaved_changes() {
                    if ui.button("💾 Salvar").clicked() && self.save_config() {
                        self.notify("Configuração salva.", theme::OK);
                    }
                    theme::status_line(ui, "alterações não salvas", theme::WARN, true);
                } else {
                    ui.label(RichText::new("✔ configuração salva").color(theme::MUTED));
                }
                ui.label(
                    RichText::new(self.config_path.display().to_string()).color(theme::MUTED).size(12.0),
                )
                .on_hover_text("Arquivo de configuração");
            });
        });
    }

    fn drive_snapshot(&mut self, ctx: &egui::Context) {
        let Some(snap) = &mut self.snapshot else {
            return;
        };
        ctx.request_repaint();
        if snap.pending.load(Ordering::Acquire) {
            return;
        }
        if snap.step >= Tab::ALL.len() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let tab = Tab::ALL[snap.step];
        self.tab = tab;
        snap.frames += 1;
        let since = *snap.since.get_or_insert_with(Instant::now);
        if snap.frames < 20 || since.elapsed() < Duration::from_secs(2) {
            return;
        }
        snap.frames = 0;
        snap.since = None;
        snap.step += 1;
        snap.pending.store(true, Ordering::Release);
        let path = snap.dir.join(format!("{}-{}.png", snap.step, tab.slug()));
        let pending = snap.pending.clone();
        let _ = std::fs::create_dir_all(&snap.dir);
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let [w, h] = img.resolution();
            let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
            match image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                Some(buf) => {
                    if let Err(e) = buf.save(&path) {
                        eprintln!("falha ao salvar {}: {e}", path.display());
                    }
                }
                None => eprintln!("captura com tamanho inválido"),
            }
            pending.store(false, Ordering::Release);
        })));
    }
}

impl eframe::App for MultideskApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.controller.poll();
        for client in self.controller.take_new_paired() {
            let name = client.name.clone();
            self.persist(|c| c.add_paired_client(client.clone()));
            self.notify(format!("\"{name}\" pareado! Posicione-o na aba Monitores."), theme::OK);
        }
        let ctx = ui.ctx().clone();
        self.poll_background(&ctx);
        self.drive_snapshot(&ctx);
        // Mantém status, IPs e logs atualizados sem consumir CPU à toa.
        ctx.request_repaint_after(Duration::from_millis(250));

        egui::Panel::top("topbar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(11, 18, 32))
                    .inner_margin(egui::Margin::symmetric(8, 8)),
            )
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("statusbar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(11, 18, 32))
                    .inner_margin(egui::Margin::symmetric(10, 5)),
            )
            .show(ui, |ui| self.bottom_bar(ui));
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(180.0)
            .frame(
                egui::Frame::new().fill(Color32::from_rgb(13, 20, 36)).inner_margin(egui::Margin::same(10)),
            )
            .show(ui, |ui| self.navigation(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new().fill(Color32::from_rgb(15, 23, 42)).inner_margin(egui::Margin::same(18)),
            )
            .show(ui, |ui| match self.tab {
                Tab::Host => self.host_view(ui),
                Tab::Client => self.client_view(ui),
                Tab::Layout => self.layout_view(ui),
                Tab::Logs => self.logs_view(ui),
                Tab::Settings => self.settings_view(ui),
            });
    }
}

fn load_logo(ctx: &egui::Context) -> Option<TextureHandle> {
    let img = image::load_from_memory(crate::ICON_PNG).ok()?.to_rgba8();
    let img = image::imageops::resize(&img, 64, 64, image::imageops::FilterType::Lanczos3);
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("logo", color, egui::TextureOptions::LINEAR))
}
