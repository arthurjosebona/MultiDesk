//! Eventos de status emitidos pelo servidor e pelo cliente.
//!
//! Interfaces (GUI, bandeja, etc.) assinam esses eventos para refletir o
//! estado do serviço sem depender do texto dos logs.

use std::net::SocketAddr;

use tokio::sync::mpsc::UnboundedSender;

use crate::input::ScreenSize;

/// Evento de status de um serviço em execução.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceEvent {
    /// Servidor aceitando conexões.
    ServerListening {
        addr: SocketAddr,
        screen: ScreenSize,
    },
    /// Cliente autenticado. `placed` indica se ele tem uma borda no layout.
    PeerConnected {
        name: String,
        addr: SocketAddr,
        screen: ScreenSize,
        placed: bool,
    },
    PeerDisconnected {
        name: String,
    },
    /// Foco de entrada mudou (`None` = computador principal).
    FocusChanged {
        peer: Option<String>,
    },
    /// Enlace de áudio iniciado ou encerrado com um par.
    AudioActive {
        peer: String,
        active: bool,
    },
    /// Cliente tentando conectar.
    ClientConnecting {
        server: String,
    },
    /// Cliente conectado ao servidor.
    ClientConnected {
        server_name: String,
        addr: SocketAddr,
    },
    /// Sessão do cliente encerrada (haverá nova tentativa).
    ClientDisconnected {
        reason: String,
    },
    /// O cliente recebeu (`true`) ou devolveu (`false`) o foco de entrada.
    ClientFocus {
        active: bool,
    },
}

/// Destino opcional de eventos; enviar nunca bloqueia nem falha.
#[derive(Debug, Clone, Default)]
pub struct EventSink(Option<UnboundedSender<ServiceEvent>>);

impl EventSink {
    pub fn new(tx: UnboundedSender<ServiceEvent>) -> Self {
        Self(Some(tx))
    }

    /// Sink que descarta tudo (uso pela CLI).
    pub fn none() -> Self {
        Self(None)
    }

    pub fn emit(&self, event: ServiceEvent) {
        if let Some(tx) = &self.0 {
            let _ = tx.send(event);
        }
    }
}
