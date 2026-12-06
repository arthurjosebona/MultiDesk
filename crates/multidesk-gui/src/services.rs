//! Execução do servidor e do cliente dentro do processo da interface.
//!
//! Cada serviço roda em um runtime Tokio próprio. Parar o serviço desliga o
//! runtime, o que cancela todas as tarefas (sessões, keepalive, áudio) de
//! uma vez e libera as portas para um novo início.

use std::collections::BTreeMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use multidesk_core::config::{Config, Neighbor};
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
}

/// Inicia, para e acompanha os serviços.
pub struct Controller {
    server: Option<Service>,
    client: Option<Service>,
    server_events: (mpsc::UnboundedSender<ServiceEvent>, mpsc::UnboundedReceiver<ServiceEvent>),
    client_events: (mpsc::UnboundedSender<ServiceEvent>, mpsc::UnboundedReceiver<ServiceEvent>),
    layout: watch::Sender<Vec<Neighbor>>,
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
        let options = ServerOptions {
            events: EventSink::new(self.server_events.0.clone()),
            layout: Some(self.layout.subscribe()),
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

    /// Processa eventos pendentes e detecta serviços encerrados.
    pub fn poll(&mut self) {
        while let Ok(ev) = self.server_events.1.try_recv() {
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
        ServiceEvent::PeerConnected { name, addr, screen, .. } => {
            status.peers.insert(name, PeerInfo { addr, screen, audio: false });
        }
        ServiceEvent::PeerDisconnected { name } => {
            status.peers.remove(&name);
        }
        ServiceEvent::FocusChanged { peer } => status.focus = peer,
        ServiceEvent::AudioActive { peer, active } => {
            if let Some(p) = status.peers.get_mut(&peer) {
                p.audio = active;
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
        }
        ServiceEvent::ClientDisconnected { reason } => {
            status.state = ClientState::Retrying { reason };
            status.audio = false;
        }
        ServiceEvent::ClientFocus { active } => status.focus = active,
        ServiceEvent::AudioActive { active, .. } => status.audio = active,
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
