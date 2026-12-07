//! Execução do servidor e do cliente dentro do processo da interface.
//!
//! Cada serviço roda em um runtime Tokio próprio. Parar o serviço desliga o
//! runtime, o que cancela todas as tarefas (sessões, keepalive, áudio) de
//! uma vez e libera as portas para um novo início.

use std::collections::BTreeMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use multidesk_client::discovery::{discover, FoundHost};
use multidesk_core::config::{Config, Neighbor, PairedClient, PairedHost};
use multidesk_core::events::{EventSink, ServiceEvent};
use multidesk_core::input::ScreenSize;
use multidesk_daemon::ServerOptions;
use parking_lot::Mutex;
use tokio::sync::{mpsc, watch};

/// Um serviço em execução.
struct Service {
    runtime: Option<tokio::runtime::Runtime>,
    outcome: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Service {
    fn spawn<F>(thread_name: &str, future: F) -> Result<Self>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name(thread_name)
            .enable_all()
            .build()?;
        let outcome = Arc::new(Mutex::new(None));
        let slot = outcome.clone();
        runtime.spawn(async move {
            let result = future.await.map_err(|e| format!("{e:#}"));
            *slot.lock() = Some(result);
        });
        Ok(Self { runtime: Some(runtime), outcome })
    }

    /// Resultado, se o serviço terminou sozinho (erro ou fim normal).
    fn outcome(&self) -> Option<Result<(), String>> {
        self.outcome.lock().clone()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            // Aguarda um pouco para que sockets sejam fechados antes de um
            // eventual reinício na mesma porta.
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// Informações de um cliente conectado ao servidor.
#[derive(Debug, Clone)]
pub struct PeerInfo {
    pub addr: SocketAddr,
    pub screen: ScreenSize,
    pub audio: bool,
    /// Última ida e volta medida, em ms.
    pub latency_ms: Option<u32>,
    pub levels: AudioLevels,
}

/// Picos de áudio recentes (0.0–1.0), suavizados para exibição.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioLevels {
    pub sent: f32,
    pub received: f32,
}

impl AudioLevels {
    fn update(&mut self, sent: f32, received: f32) {
        // Sobe na hora e desce aos poucos, como um medidor de VU.
        self.sent = sent.max(self.sent * 0.6);
        self.received = received.max(self.received * 0.6);
    }
}

/// Estado do servidor visto pela interface.
#[derive(Debug, Clone, Default)]
pub struct ServerStatus {
    pub running: bool,
    pub listening: Option<SocketAddr>,
    pub screen: Option<ScreenSize>,
    pub peers: BTreeMap<String, PeerInfo>,
    pub focus: Option<String>,
    pub last_error: Option<String>,
    /// Código de pareamento exibido ao usuário.
    pub pairing_code: Option<String>,
    /// Último nome que errou o código (para avisar na tela).
    pub last_pairing_failure: Option<String>,
}

/// Estado da conexão do cliente.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum ClientState {
    #[default]
    Stopped,
    Connecting {
        server: String,
    },
    Connected {
        server_name: String,
        addr: SocketAddr,
    },
    Retrying {
        reason: String,
    },
}

/// Estado do cliente visto pela interface.
#[derive(Debug, Clone, Default)]
pub struct ClientStatus {
    pub state: ClientState,
    pub focus: bool,
    pub audio: bool,
    pub last_error: Option<String>,
    /// O host recusou este computador por não reconhecê-lo.
    pub not_paired: bool,
    /// Última ida e volta medida com o host, em ms.
    pub latency_ms: Option<u32>,
    pub levels: AudioLevels,
}

/// Resultado da busca de hosts na rede.
#[derive(Debug, Clone, Default)]
pub struct Discovery {
    pub hosts: Vec<FoundHost>,
    pub searching: bool,
    pub last: Option<Instant>,
    pub error: Option<String>,
}

/// Pareamento em andamento ou concluído.
#[derive(Debug, Clone, Default)]
pub enum PairingState {
    #[default]
    Idle,
    Running,
    Done(PairedHost),
    Failed(String),
}

/// Inicia, para e acompanha os serviços.
pub struct Controller {
    server: Option<Service>,
    client: Option<Service>,
    server_events: (mpsc::UnboundedSender<ServiceEvent>, mpsc::UnboundedReceiver<ServiceEvent>),
    client_events: (mpsc::UnboundedSender<ServiceEvent>, mpsc::UnboundedReceiver<ServiceEvent>),
    layout: watch::Sender<Vec<Neighbor>>,
    paired: watch::Sender<Vec<PairedClient>>,
    /// Runtime para tarefas curtas (descoberta, pareamento).
    tasks: Option<tokio::runtime::Runtime>,
    discovery: Arc<Mutex<Discovery>>,
    pairing: Arc<Mutex<PairingState>>,
    new_paired: Vec<PairedClient>,
    pub server_status: ServerStatus,
    pub client_status: ClientStatus,
}

impl std::fmt::Debug for Controller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Controller")
            .field("server_status", &self.server_status)
            .field("client_status", &self.client_status)
            .finish_non_exhaustive()
    }
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            server: None,
            client: None,
            server_events: mpsc::unbounded_channel(),
            client_events: mpsc::unbounded_channel(),
            layout: watch::channel(Vec::new()).0,
            paired: watch::channel(Vec::new()).0,
            tasks: None,
            discovery: Arc::default(),
            pairing: Arc::default(),
            new_paired: Vec::new(),
            server_status: ServerStatus::default(),
            client_status: ClientStatus::default(),
        }
    }
}

impl Controller {
    pub fn server_running(&self) -> bool {
        self.server.is_some()
    }

    pub fn client_running(&self) -> bool {
        self.client.is_some()
    }

    pub fn start_server(&mut self, config: Config) -> Result<()> {
        self.stop_server();
        // Descarta eventos de uma execução anterior.
        while self.server_events.1.try_recv().is_ok() {}
        self.layout.send_replace(config.server.neighbors.clone());
        self.paired.send_replace(config.server.paired.clone());
        let options = ServerOptions {
            events: EventSink::new(self.server_events.0.clone()),
            layout: Some(self.layout.subscribe()),
            paired: Some(self.paired.subscribe()),
        };
        self.server = Some(Service::spawn("mdk-server", multidesk_daemon::run_with(config, options))?);
        self.server_status = ServerStatus { running: true, ..ServerStatus::default() };
        Ok(())
    }

    pub fn stop_server(&mut self) {
        if self.server.take().is_some() {
            tracing::info!("servidor parado pela interface");
        }
        self.server_status.running = false;
        self.server_status.listening = None;
        self.server_status.peers.clear();
        self.server_status.focus = None;
        self.server_status.pairing_code = None;
    }

    pub fn start_client(&mut self, config: Config) -> Result<()> {
        self.stop_client();
        while self.client_events.1.try_recv().is_ok() {}
        let sink = EventSink::new(self.client_events.0.clone());
        self.client = Some(Service::spawn("mdk-client", multidesk_client::run_with(config, None, sink))?);
        self.client_status = ClientStatus::default();
        Ok(())
    }

    pub fn stop_client(&mut self) {
        if self.client.take().is_some() {
            tracing::info!("cliente parado pela interface");
        }
        self.client_status.state = ClientState::Stopped;
        self.client_status.focus = false;
        self.client_status.audio = false;
    }

    /// Atualiza o layout do servidor em execução (sem reiniciar).
    pub fn update_layout(&self, neighbors: Vec<Neighbor>) {
        self.layout.send_replace(neighbors);
    }

    /// Atualiza a lista de clientes pareados do servidor em execução.
    pub fn update_paired(&self, paired: Vec<PairedClient>) {
        self.paired.send_replace(paired);
    }

    /// Clientes pareados desde a última chamada (para gravar na configuração).
    pub fn take_new_paired(&mut self) -> Vec<PairedClient> {
        std::mem::take(&mut self.new_paired)
    }

    fn tasks(&mut self) -> Option<&tokio::runtime::Runtime> {
        if self.tasks.is_none() {
            match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("mdk-tasks")
                .enable_all()
                .build()
            {
                Ok(rt) => self.tasks = Some(rt),
                Err(e) => tracing::error!(%e, "não foi possível criar o runtime de tarefas"),
            }
        }
        self.tasks.as_ref()
    }

    /// Estado atual da busca de hosts.
    pub fn discovery(&self) -> Discovery {
        self.discovery.lock().clone()
    }

    /// Procura hosts na rede (em segundo plano), se não houver busca ativa.
    pub fn refresh_hosts(&mut self, port: u16) {
        if self.discovery.lock().searching {
            return;
        }
        let state = self.discovery.clone();
        let Some(rt) = self.tasks() else { return };
        state.lock().searching = true;
        rt.spawn(async move {
            let result = discover(port, Duration::from_millis(1500)).await;
            let mut d = state.lock();
            d.searching = false;
            d.last = Some(Instant::now());
            match result {
                Ok(hosts) => {
                    d.hosts = hosts;
                    d.error = None;
                }
                Err(e) => d.error = Some(e.to_string()),
            }
        });
    }

    /// Estado do pareamento.
    pub fn pairing(&self) -> PairingState {
        self.pairing.lock().clone()
    }

    pub fn reset_pairing(&self) {
        *self.pairing.lock() = PairingState::Idle;
    }

    /// Pareia com o host em `address` usando o código digitado.
    pub fn pair(&mut self, config: Config, address: String, code: String) {
        let state = self.pairing.clone();
        let Some(rt) = self.tasks() else { return };
        *state.lock() = PairingState::Running;
        rt.spawn(async move {
            let result = multidesk_client::pair(&config, &address, &code).await;
            *state.lock() = match result {
                Ok(host) => PairingState::Done(host),
                Err(e) => PairingState::Failed(format!("{e:#}")),
            };
        });
    }

    /// Processa eventos pendentes e detecta serviços encerrados.
    pub fn poll(&mut self) {
        while let Ok(ev) = self.server_events.1.try_recv() {
            if let ServiceEvent::ClientPaired { client } = &ev {
                self.new_paired.push(client.clone());
            }
            apply_server_event(&mut self.server_status, ev);
        }
        while let Ok(ev) = self.client_events.1.try_recv() {
            apply_client_event(&mut self.client_status, ev);
        }

        if let Some(outcome) = self.server.as_ref().and_then(Service::outcome) {
            self.server = None;
            self.stop_server();
            self.server_status.last_error = outcome.err();
        }
        if let Some(outcome) = self.client.as_ref().and_then(Service::outcome) {
            self.client = None;
            self.stop_client();
            self.client_status.last_error = outcome.err();
        }
    }
}

fn apply_server_event(status: &mut ServerStatus, ev: ServiceEvent) {
    match ev {
        ServiceEvent::ServerListening { addr, screen } => {
            status.listening = Some(addr);
            status.screen = Some(screen);
            status.last_error = None;
        }
        ServiceEvent::PairingCode { code } => {
            status.pairing_code = Some(code);
        }
        ServiceEvent::PairingFailed { name } => status.last_pairing_failure = Some(name),
        ServiceEvent::ClientPaired { .. } => status.last_pairing_failure = None,
        ServiceEvent::PeerConnected { name, addr, screen, .. } => {
            status.peers.insert(
                name,
                PeerInfo { addr, screen, audio: false, latency_ms: None, levels: AudioLevels::default() },
            );
        }
        ServiceEvent::PeerDisconnected { name } => {
            status.peers.remove(&name);
        }
        ServiceEvent::FocusChanged { peer } => status.focus = peer,
        ServiceEvent::AudioActive { peer, active } => {
            if let Some(p) = status.peers.get_mut(&peer) {
                p.audio = active;
                p.levels = AudioLevels::default();
            }
        }
        ServiceEvent::Latency { peer, ms } => {
            if let Some(p) = status.peers.get_mut(&peer) {
                p.latency_ms = Some(ms);
            }
        }
        ServiceEvent::AudioLevels { peer, sent, received } => {
            if let Some(p) = status.peers.get_mut(&peer) {
                p.levels.update(sent, received);
            }
        }
        _ => {}
    }
}

fn apply_client_event(status: &mut ClientStatus, ev: ServiceEvent) {
    match ev {
        ServiceEvent::ClientConnecting { server } => {
            if !matches!(status.state, ClientState::Retrying { .. }) {
                status.state = ClientState::Connecting { server };
            }
        }
        ServiceEvent::ClientConnected { server_name, addr } => {
            status.state = ClientState::Connected { server_name, addr };
            status.last_error = None;
            status.not_paired = false;
        }
        ServiceEvent::ClientNotPaired => status.not_paired = true,
        ServiceEvent::ClientDisconnected { reason } => {
            status.state = ClientState::Retrying { reason };
            status.audio = false;
            status.latency_ms = None;
        }
        ServiceEvent::ClientFocus { active } => status.focus = active,
        ServiceEvent::AudioActive { active, .. } => {
            status.audio = active;
            status.levels = AudioLevels::default();
        }
        ServiceEvent::Latency { ms, .. } => status.latency_ms = Some(ms),
        ServiceEvent::AudioLevels { sent, received, .. } => status.levels.update(sent, received),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr() -> SocketAddr {
        "192.168.0.20:50000".parse().unwrap()
    }

    #[test]
    fn server_events_update_status() {
        let mut s = ServerStatus::default();
        apply_server_event(
            &mut s,
            ServiceEvent::PeerConnected {
                name: "notebook".into(),
                addr: addr(),
                screen: ScreenSize::new(1366, 768),
                placed: true,
            },
        );
        apply_server_event(&mut s, ServiceEvent::AudioActive { peer: "notebook".into(), active: true });
        apply_server_event(&mut s, ServiceEvent::FocusChanged { peer: Some("notebook".into()) });
        assert!(s.peers["notebook"].audio);
        assert_eq!(s.focus.as_deref(), Some("notebook"));
        apply_server_event(&mut s, ServiceEvent::PeerDisconnected { name: "notebook".into() });
        assert!(s.peers.is_empty());
    }

    #[test]
    fn client_retry_state_is_kept_while_reconnecting() {
        let mut c = ClientStatus::default();
        apply_client_event(&mut c, ServiceEvent::ClientConnecting { server: "x:1".into() });
        assert!(matches!(c.state, ClientState::Connecting { .. }));
        apply_client_event(&mut c, ServiceEvent::ClientDisconnected { reason: "recusado".into() });
        apply_client_event(&mut c, ServiceEvent::ClientConnecting { server: "x:1".into() });
        assert!(matches!(c.state, ClientState::Retrying { .. }));
        apply_client_event(&mut c, ServiceEvent::ClientConnected { server_name: "pc".into(), addr: addr() });
        assert!(matches!(c.state, ClientState::Connected { .. }));
    }
}
