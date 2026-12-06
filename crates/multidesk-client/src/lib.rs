//! # multidesk-client
//!
//! Cliente do multidesk. Roda no computador secundário (ex.: notebook) e:
//!
//! 1. conecta ao servidor e mantém a sessão (com reconexão automática);
//! 2. injeta localmente os eventos de mouse/teclado recebidos;
//! 3. envia o áudio do sistema ao servidor e reproduz o microfone recebido
//!    em um dispositivo local (tipicamente um cabo de áudio virtual que o
//!    Discord usa como microfone).

use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use multidesk_audio::{AudioLink, AudioLinkConfig};
use multidesk_core::config::Config;
use multidesk_core::events::{EventSink, ServiceEvent};
use multidesk_core::input::{InputEvent, ScreenSize};
use multidesk_core::protocol::ControlMessage;
use multidesk_core::transport::client_handshake;
use multidesk_input::inject::Injector;
use tokio::net::TcpStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
const PEER_TIMEOUT: Duration = Duration::from_secs(10);

/// Comandos para a thread de injeção.
#[derive(Debug, Clone, Copy)]
enum InjectCmd {
    Event(InputEvent),
    Warp(f64, f64),
    ReleaseAll,
}

/// Executa o cliente indefinidamente, reconectando quando a sessão cai.
pub async fn run(config: Config, server_override: Option<String>) -> Result<()> {
    run_with(config, server_override, EventSink::none()).await
}

/// Como [`run`], emitindo eventos de status em `events`.
pub async fn run_with(config: Config, server_override: Option<String>, events: EventSink) -> Result<()> {
    let server = server_override
        .or_else(|| config.client.server.clone())
        .context("defina o endereço do servidor em [client].server ou via --server")?;
    let screen = multidesk_input::screen_size().context("detectando resolução da tela")?;
    let inject = spawn_injector()?;
    let retry = Duration::from_secs(config.client.reconnect_secs.max(1));

    tracing::info!(name = %config.name, %server, width = screen.width, height = screen.height, "cliente multidesk iniciado");

    loop {
        events.emit(ServiceEvent::ClientConnecting { server: server.clone() });
        let reason = match session(&config, &server, screen, &inject, &events).await {
            Ok(()) => {
                tracing::info!("sessão encerrada");
                "sessão encerrada".to_string()
            }
            Err(e) => {
                tracing::warn!("sessão encerrada: {e:#}");
                format!("{e:#}")
            }
        };
        events.emit(ServiceEvent::ClientFocus { active: false });
        events.emit(ServiceEvent::ClientDisconnected { reason });
        // Nunca deixe teclas "presas" após uma queda de conexão.
        let _ = inject.send(InjectCmd::ReleaseAll);
        tracing::info!("nova tentativa em {}s", retry.as_secs());
        tokio::time::sleep(retry).await;
    }
}

fn spawn_injector() -> Result<std_mpsc::Sender<InjectCmd>> {
    let (tx, rx) = std_mpsc::channel::<InjectCmd>();
    std::thread::Builder::new().name("multidesk-inject".into()).spawn(move || {
        let mut injector = Injector::new();
        while let Ok(cmd) = rx.recv() {
            let result = match cmd {
                InjectCmd::Event(ev) => injector.inject(ev),
                InjectCmd::Warp(x, y) => injector.warp(x, y),
                InjectCmd::ReleaseAll => {
                    injector.release_all();
                    Ok(())
                }
            };
            if let Err(e) = result {
                tracing::warn!(%e, "falha na injeção");
            }
        }
    })?;
    Ok(tx)
}

async fn session(
    config: &Config,
    server: &str,
    screen: ScreenSize,
    inject: &std_mpsc::Sender<InjectCmd>,
    events: &EventSink,
) -> Result<()> {
    let psk = config.shared_key()?;
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(server))
        .await
        .context("tempo esgotado ao conectar")?
        .with_context(|| format!("conectando a {server}"))?;
    stream.set_nodelay(true)?;
    let server_addr = stream.peer_addr()?;

    let channel = tokio::time::timeout(CONNECT_TIMEOUT, client_handshake(stream, &psk))
        .await
        .context("tempo esgotado no handshake")??;
    let mut sender = channel.sender;
    let mut receiver = channel.receiver;
    let audio_keys = channel.audio_keys;

    let audio_socket = if config.audio.enabled {
        let bind: SocketAddr = if server_addr.is_ipv6() {
            (std::net::Ipv6Addr::UNSPECIFIED, config.audio.port).into()
        } else {
            (std::net::Ipv4Addr::UNSPECIFIED, config.audio.port).into()
        };
        Some(UdpSocket::bind(bind).with_context(|| format!("abrindo UDP {bind}"))?)
    } else {
        None
    };
    let local_audio_port = match &audio_socket {
        Some(s) => s.local_addr()?.port(),
        None => 0,
    };

    sender
        .send(&ControlMessage::Hello { name: config.name.clone(), screen, audio_port: local_audio_port })
        .await?;

    let welcome = tokio::time::timeout(CONNECT_TIMEOUT, receiver.recv())
        .await
        .context("tempo esgotado aguardando Welcome")?
        .context("chave compartilhada incorreta ou resposta inválida")?;
    let server_audio_port = match welcome {
        ControlMessage::Welcome { name, audio_port } => {
            tracing::info!(server = %name, addr = %server_addr, "conectado");
            events.emit(ServiceEvent::ClientConnected { server_name: name, addr: server_addr });
            audio_port
        }
        ControlMessage::Bye { reason } => bail!("servidor recusou a conexão: {reason}"),
        other => bail!("resposta inesperada do servidor: {other:?}"),
    };

    let _audio = match audio_socket {
        Some(socket) if server_audio_port != 0 => {
            let remote = SocketAddr::new(server_addr.ip(), server_audio_port);
            let cfg = AudioLinkConfig {
                capture: config.audio.capture.parse()?,
                playback: config.audio.playback.parse()?,
                target_latency_ms: config.audio.target_latency_ms,
            };
            match tokio::task::spawn_blocking(move || AudioLink::start(socket, remote, audio_keys, cfg))
                .await?
            {
                Ok(link) => {
                    tracing::info!(%remote, "áudio conectado");
                    events.emit(ServiceEvent::AudioActive { peer: server_addr.to_string(), active: true });
                    Some(StopOnDrop {
                        link: Some(link),
                        events: events.clone(),
                        peer: server_addr.to_string(),
                    })
                }
                Err(e) => {
                    tracing::error!(%e, "não foi possível iniciar o áudio");
                    None
                }
            }
        }
        _ => {
            tracing::info!("áudio desabilitado nesta sessão");
            None
        }
    };

    let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
    let mut last_rx = Instant::now();
    let epoch = Instant::now();
    let send_inject = |cmd| inject.send(cmd).context("thread de injeção encerrada");

    loop {
        tokio::select! {
            incoming = receiver.recv() => {
                last_rx = Instant::now();
                match incoming? {
                    ControlMessage::Input(ev) => send_inject(InjectCmd::Event(ev))?,
                    ControlMessage::Enter { x, y } => {
                        tracing::debug!(x, y, "foco recebido");
                        send_inject(InjectCmd::Warp(x, y))?;
                        events.emit(ServiceEvent::ClientFocus { active: true });
                    }
                    ControlMessage::Leave => {
                        tracing::debug!("foco devolvido ao servidor");
                        send_inject(InjectCmd::ReleaseAll)?;
                        events.emit(ServiceEvent::ClientFocus { active: false });
                    }
                    ControlMessage::Ping(n) => sender.send(&ControlMessage::Pong(n)).await?,
                    ControlMessage::Pong(_) => {}
                    ControlMessage::Bye { reason } => {
                        tracing::info!(%reason, "servidor encerrou a sessão");
                        return Ok(());
                    }
                    other => tracing::debug!(?other, "mensagem inesperada do servidor"),
                }
            }
            _ = keepalive.tick() => {
                if last_rx.elapsed() > PEER_TIMEOUT {
                    bail!("servidor não responde há {:?}", PEER_TIMEOUT);
                }
                let ms = u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
                sender.send(&ControlMessage::Ping(ms)).await?;
            }
        }
    }
}

/// Encerra o enlace de áudio fora do runtime assíncrono.
struct StopOnDrop {
    link: Option<AudioLink>,
    events: EventSink,
    peer: String,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(link) = self.link.take() {
            match tokio::runtime::Handle::try_current() {
                Ok(handle) => {
                    handle.spawn_blocking(move || link.stop());
                }
                Err(_) => {
                    std::thread::spawn(move || link.stop());
                }
            }
        }
        self.events.emit(ServiceEvent::AudioActive { peer: self.peer.clone(), active: false });
    }
}
