//! # multidesk-daemon
//!
//! Servidor do multidesk. Roda no computador principal — o que tem teclado,
//! mouse e headset físicos — e:
//!
//! 1. captura globalmente mouse e teclado;
//! 2. aceita conexões TCP cifradas dos clientes configurados como vizinhos;
//! 3. encaminha a entrada ao cliente quando o cursor cruza a borda da tela;
//! 4. troca áudio com o cliente via [`multidesk_audio::AudioLink`].

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use multidesk_audio::{AudioLink, AudioLinkConfig};
use multidesk_core::config::Config;
use multidesk_core::crypto::{AudioKeys, SharedKey};
use multidesk_core::protocol::ControlMessage;
use multidesk_core::topology::{FocusRouter, RouterAction};
use multidesk_core::transport::server_handshake;
use multidesk_input::capture::{can_suppress, spawn_capture};
use multidesk_input::inject::Injector;
use parking_lot::Mutex;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
const PEER_TIMEOUT: Duration = Duration::from_secs(10);

type PeerMap = HashMap<Arc<str>, mpsc::UnboundedSender<ControlMessage>>;

/// Estado compartilhado entre a thread de captura e as sessões.
///
/// Ordem de locks: nunca segure `router` e `peers` ao mesmo tempo. As ações
/// do roteador são coletadas e despachadas depois de liberar o lock.
struct Shared {
    name: String,
    psk: SharedKey,
    router: Mutex<FocusRouter>,
    peers: Mutex<PeerMap>,
    warp: std_mpsc::Sender<(f64, f64)>,
    audio: Option<AudioContext>,
}

struct AudioContext {
    socket: UdpSocket,
    port: u16,
    busy: AtomicBool,
    config: AudioLinkConfig,
}

impl Shared {
    fn dispatch(&self, actions: impl IntoIterator<Item = RouterAction>) {
        for action in actions {
            match action {
                RouterAction::Send { peer, msg } => {
                    if matches!(msg, ControlMessage::Enter { .. }) {
                        tracing::debug!(%peer, "foco → cliente");
                    } else if matches!(msg, ControlMessage::Leave) {
                        tracing::debug!(%peer, "foco → servidor");
                    }
                    if let Some(tx) = self.peers.lock().get(&peer) {
                        let _ = tx.send(msg);
                    }
                }
                RouterAction::WarpLocal { x, y } => {
                    let _ = self.warp.send((x, y));
                }
            }
        }
    }
}

/// Executa o servidor até que o futuro seja cancelado ou ocorra erro fatal.
pub async fn run(config: Config) -> Result<()> {
    let psk = config.shared_key()?;
    let screen = match config.server.screen {
        Some(s) => s,
        None => multidesk_input::screen_size().context("detectando resolução da tela")?,
    };
    if config.server.neighbors.is_empty() {
        tracing::warn!("nenhum vizinho em [server.neighbors]; o cursor nunca sairá desta tela");
    }

    let router = FocusRouter::new(
        screen,
        config.server.neighbors.iter().map(|n| (n.edge, n.name.as_str())),
        can_suppress(),
    );

    let audio = if config.audio.enabled {
        let socket = UdpSocket::bind(("0.0.0.0", config.audio.port))
            .with_context(|| format!("abrindo porta UDP de áudio {}", config.audio.port))?;
        let port = socket.local_addr()?.port();
        Some(AudioContext {
            socket,
            port,
            busy: AtomicBool::new(false),
            config: AudioLinkConfig {
                capture: config.audio.capture.parse()?,
                playback: config.audio.playback.parse()?,
                target_latency_ms: config.audio.target_latency_ms,
            },
        })
    } else {
        None
    };

    let ctx = Arc::new(Shared {
        name: config.name.clone(),
        psk,
        router: Mutex::new(router),
        peers: Mutex::new(HashMap::new()),
        warp: spawn_warp_thread()?,
        audio,
    });

    start_capture(ctx.clone())?;

    let listener = TcpListener::bind(config.server.listen)
        .await
        .with_context(|| format!("escutando em {}", config.server.listen))?;
    tracing::info!(
        name = %config.name,
        addr = %config.server.listen,
        width = screen.width,
        height = screen.height,
        suppress = can_suppress(),
        "servidor multidesk pronto"
    );

    loop {
        let (stream, addr) = listener.accept().await?;
        let ctx = ctx.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream, addr, ctx).await {
                tracing::warn!(%addr, "sessão encerrada: {e:#}");
            }
        });
    }
}

/// Thread que reposiciona o cursor local fora do hook de captura.
fn spawn_warp_thread() -> Result<std_mpsc::Sender<(f64, f64)>> {
    let (tx, rx) = std_mpsc::channel::<(f64, f64)>();
    std::thread::Builder::new().name("multidesk-warp".into()).spawn(move || {
        let mut injector = Injector::new();
        while let Ok((x, y)) = rx.recv() {
            if let Err(e) = injector.warp(x, y) {
                tracing::warn!(%e, "falha ao reposicionar cursor");
            }
        }
    })?;
    Ok(tx)
}

fn start_capture(ctx: Arc<Shared>) -> Result<()> {
    let mut actions = Vec::with_capacity(4);
    let handle = spawn_capture(move |ev| {
        let decision = ctx.router.lock().handle(ev, &mut |a| actions.push(a));
        ctx.dispatch(actions.drain(..));
        decision
    })?;

    // Se a captura falhar, o servidor não tem como funcionar: registramos e
    // encerramos o processo de forma explícita.
    std::thread::Builder::new().name("multidesk-capture-watch".into()).spawn(move || {
        match handle.join() {
            Ok(Ok(())) => tracing::error!("captura de entrada terminou inesperadamente"),
            Ok(Err(e)) => tracing::error!(%e, "captura de entrada falhou"),
            Err(_) => tracing::error!("thread de captura entrou em pânico"),
        }
        std::process::exit(2);
    })?;
    Ok(())
}

async fn handle_connection(stream: TcpStream, addr: SocketAddr, ctx: Arc<Shared>) -> Result<()> {
    stream.set_nodelay(true)?;
    let channel = tokio::time::timeout(HANDSHAKE_TIMEOUT, server_handshake(stream, &ctx.psk))
        .await
        .context("tempo esgotado no handshake")??;
    let mut sender = channel.sender;
    let mut receiver = channel.receiver;
    let audio_keys = channel.audio_keys;

    let hello = tokio::time::timeout(HANDSHAKE_TIMEOUT, receiver.recv())
        .await
        .context("tempo esgotado aguardando Hello")?
        .context("chave compartilhada incorreta ou Hello inválido")?;
    let ControlMessage::Hello { name, screen, audio_port } = hello else {
        bail!("primeira mensagem deveria ser Hello");
    };
    let name: Arc<str> = name.into();

    if ctx.peers.lock().contains_key(&name) {
        let reason = format!("já existe um cliente conectado como \"{name}\"");
        sender.send(&ControlMessage::Bye { reason: reason.clone() }).await?;
        bail!(reason);
    }
    if !ctx.router.lock().peer_connected(&name, screen) {
        let reason = format!("\"{name}\" não está em [server.neighbors]");
        sender.send(&ControlMessage::Bye { reason: reason.clone() }).await?;
        bail!(reason);
    }

    let (tx, mut outbox) = mpsc::unbounded_channel();
    ctx.peers.lock().insert(name.clone(), tx);
    tracing::info!(%addr, peer = %name, width = screen.width, height = screen.height, "cliente conectado");

    let result: Result<()> = async {
        let server_audio_port = ctx.audio.as_ref().map_or(0, |a| a.port);
        sender
            .send(&ControlMessage::Welcome { name: ctx.name.clone(), audio_port: server_audio_port })
            .await?;

        let _audio = start_audio(&ctx, &name, addr, audio_port, audio_keys).await;

        let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
        let mut last_rx = Instant::now();
        let epoch = Instant::now();
        loop {
            tokio::select! {
                out = outbox.recv() => match out {
                    Some(msg) => sender.send(&msg).await?,
                    None => break,
                },
                incoming = receiver.recv() => {
                    last_rx = Instant::now();
                    match incoming? {
                        ControlMessage::Ping(n) => sender.send(&ControlMessage::Pong(n)).await?,
                        ControlMessage::Pong(_) => {}
                        ControlMessage::Bye { reason } => {
                            tracing::info!(peer = %name, %reason, "cliente se despediu");
                            break;
                        }
                        other => tracing::debug!(?other, "mensagem inesperada do cliente"),
                    }
                }
                _ = keepalive.tick() => {
                    if last_rx.elapsed() > PEER_TIMEOUT {
                        bail!("cliente não responde há {:?}", PEER_TIMEOUT);
                    }
                    let ms = u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
                    sender.send(&ControlMessage::Ping(ms)).await?;
                }
            }
        }
        Ok(())
    }
    .await;

    ctx.peers.lock().remove(&name);
    let mut actions = Vec::new();
    ctx.router.lock().peer_disconnected(&name, &mut |a| actions.push(a));
    ctx.dispatch(actions);
    tracing::info!(peer = %name, "cliente desconectado");
    result
}

/// Guarda que encerra o enlace de áudio e libera a vaga ao sair de escopo.
struct AudioGuard {
    link: Option<AudioLink>,
    ctx: Arc<Shared>,
}

impl Drop for AudioGuard {
    fn drop(&mut self) {
        if let Some(link) = self.link.take() {
            // `stop` aguarda threads; não bloqueie o runtime.
            tokio::task::spawn_blocking(move || link.stop());
        }
        if let Some(audio) = &self.ctx.audio {
            audio.busy.store(false, Ordering::Release);
        }
    }
}

async fn start_audio(
    ctx: &Arc<Shared>,
    peer: &str,
    addr: SocketAddr,
    peer_port: u16,
    keys: AudioKeys,
) -> Option<AudioGuard> {
    let audio = ctx.audio.as_ref()?;
    if peer_port == 0 {
        tracing::info!(%peer, "cliente com áudio desabilitado");
        return None;
    }
    if audio.busy.swap(true, Ordering::AcqRel) {
        tracing::warn!(%peer, "áudio já está em uso por outro cliente");
        return None;
    }
    let guard_ctx = ctx.clone();
    let socket = match audio.socket.try_clone() {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(%e, "falha ao clonar socket de áudio");
            audio.busy.store(false, Ordering::Release);
            return None;
        }
    };
    let remote = SocketAddr::new(addr.ip(), peer_port);
    let cfg = audio.config.clone();
    let started = tokio::task::spawn_blocking(move || AudioLink::start(socket, remote, keys, cfg)).await;
    match started {
        Ok(Ok(link)) => {
            tracing::info!(%peer, %remote, "áudio conectado");
            Some(AudioGuard { link: Some(link), ctx: guard_ctx })
        }
        Ok(Err(e)) => {
            tracing::error!(%peer, %e, "não foi possível iniciar o áudio");
            audio.busy.store(false, Ordering::Release);
            None
        }
        Err(e) => {
            tracing::error!(%peer, %e, "tarefa de áudio falhou");
            audio.busy.store(false, Ordering::Release);
            None
        }
    }
}
