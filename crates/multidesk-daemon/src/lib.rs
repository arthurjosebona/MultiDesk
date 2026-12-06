//! # multidesk-daemon
//!
//! Servidor do multidesk. Roda no computador principal — o que tem teclado,
//! mouse e headset físicos — e:
//!
//! 1. captura globalmente mouse e teclado;
//! 2. aceita conexões TCP cifradas dos clientes;
//! 3. encaminha a entrada ao cliente quando o cursor cruza a borda da tela;
//! 4. troca áudio com o cliente via [`multidesk_audio::AudioLink`].
//!
//! O servidor pode ser iniciado e parado várias vezes no mesmo processo (a
//! GUI faz isso): a captura global é criada uma única vez e direcionada à
//! instância ativa por meio de um "hub".

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use multidesk_audio::{AudioLink, AudioLinkConfig};
use multidesk_core::config::{Config, Neighbor};
use multidesk_core::crypto::{AudioKeys, SharedKey};
use multidesk_core::events::{EventSink, ServiceEvent};
use multidesk_core::protocol::ControlMessage;
use multidesk_core::topology::{Decision, FocusRouter, RouterAction};
use multidesk_core::transport::server_handshake;
use multidesk_input::capture::{can_suppress, spawn_capture};
use multidesk_input::inject::Injector;
use parking_lot::Mutex;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
const PEER_TIMEOUT: Duration = Duration::from_secs(10);

type PeerMap = HashMap<Arc<str>, mpsc::UnboundedSender<ControlMessage>>;

/// Opções de integração para quem embute o servidor (ex.: a GUI).
#[derive(Debug, Default)]
pub struct ServerOptions {
    /// Destino dos eventos de status.
    pub events: EventSink,
    /// Atualizações de layout aplicadas sem reiniciar o servidor.
    pub layout: Option<watch::Receiver<Vec<Neighbor>>>,
}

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
    events: EventSink,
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
                    match msg {
                        ControlMessage::Enter { .. } => {
                            tracing::debug!(%peer, "foco → cliente");
                            self.events.emit(ServiceEvent::FocusChanged { peer: Some(peer.to_string()) });
                        }
                        ControlMessage::Leave => {
                            tracing::debug!(%peer, "foco → servidor");
                            self.events.emit(ServiceEvent::FocusChanged { peer: None });
                        }
                        _ => {}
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
    run_with(config, ServerOptions::default()).await
}

/// Como [`run`], com eventos de status e layout dinâmico.
pub async fn run_with(config: Config, options: ServerOptions) -> Result<()> {
    let psk = config.shared_key()?;
    let screen = match config.server.screen {
        Some(s) => s,
        None => multidesk_input::screen_size().context("detectando resolução da tela")?,
    };
    if config.server.neighbors.is_empty() {
        tracing::warn!("nenhum vizinho posicionado; o cursor não sairá desta tela até haver um");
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

    let listener = TcpListener::bind(config.server.listen)
        .await
        .with_context(|| format!("escutando em {}", config.server.listen))?;
    let local_addr = listener.local_addr()?;

    let ctx = Arc::new(Shared {
        name: config.name.clone(),
        psk,
        router: Mutex::new(router),
        peers: Mutex::new(HashMap::new()),
        warp: spawn_warp_thread()?,
        audio,
        events: options.events.clone(),
    });

    let hub = capture_hub()?;
    let mut capture_failed = hub.failed.subscribe();
    if let Some(reason) = capture_failed.borrow().clone() {
        bail!("captura de entrada indisponível: {reason}");
    }
    let _registration = hub.register(ctx.clone());

    if let Some(layout) = options.layout {
        tokio::spawn(apply_layout_updates(layout, ctx.clone()));
    }

    tracing::info!(
        name = %config.name,
        addr = %local_addr,
        width = screen.width,
        height = screen.height,
        suppress = can_suppress(),
        "servidor multidesk pronto"
    );
    options.events.emit(ServiceEvent::ServerListening { addr: local_addr, screen });

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, addr) = accepted?;
                let ctx = ctx.clone();
                tokio::spawn(async move {
                    if let Err(e) = handle_connection(stream, addr, ctx).await {
                        tracing::warn!(%addr, "sessão encerrada: {e:#}");
                    }
                });
            }
            _ = capture_failed.changed() => {
                let reason = capture_failed.borrow().clone().unwrap_or_default();
                bail!("captura de entrada falhou: {reason}");
            }
        }
    }
}

async fn apply_layout_updates(mut layout: watch::Receiver<Vec<Neighbor>>, ctx: Arc<Shared>) {
    while layout.changed().await.is_ok() {
        let neighbors = layout.borrow_and_update().clone();
        ctx.router.lock().set_neighbors(neighbors.iter().map(|n| (n.edge, n.name.as_str())));
        tracing::info!(vizinhos = neighbors.len(), "layout de telas atualizado");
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

/// Ponte entre a captura global (única por processo) e o servidor ativo.
struct CaptureHub {
    target: Mutex<Option<Arc<Shared>>>,
    failed: watch::Sender<Option<String>>,
}

static HUB: OnceLock<CaptureHub> = OnceLock::new();
static HUB_STARTED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

fn capture_hub() -> Result<&'static CaptureHub> {
    let hub = HUB.get_or_init(|| CaptureHub { target: Mutex::new(None), failed: watch::channel(None).0 });
    let mut started = HUB_STARTED.lock().unwrap_or_else(|e| e.into_inner());
    if !*started {
        let mut actions = Vec::with_capacity(4);
        let handle = spawn_capture(move |ev| {
            // Sem servidor ativo, a entrada segue normalmente para o sistema.
            let Some(ctx) = hub.target.lock().clone() else {
                return Decision::Pass;
            };
            let decision = ctx.router.lock().handle(ev, &mut |a| actions.push(a));
            ctx.dispatch(actions.drain(..));
            decision
        })?;
        std::thread::Builder::new().name("multidesk-capture-watch".into()).spawn(move || {
            let reason = match handle.join() {
                Ok(Ok(())) => "a captura terminou inesperadamente".to_string(),
                Ok(Err(e)) => e.to_string(),
                Err(_) => "a thread de captura entrou em pânico".to_string(),
            };
            tracing::error!(%reason, "captura de entrada indisponível");
            hub.failed.send_replace(Some(reason));
        })?;
        *started = true;
    }
    Ok(hub)
}

impl CaptureHub {
    fn register(&'static self, ctx: Arc<Shared>) -> Registration {
        *self.target.lock() = Some(ctx);
        Registration(self)
    }
}

/// Desliga o servidor da captura ao sair de escopo (parada ou erro).
struct Registration(&'static CaptureHub);

impl Drop for Registration {
    fn drop(&mut self) {
        let Some(ctx) = self.0.target.lock().take() else {
            return;
        };
        // Se o foco estava remoto, o cursor local está estacionado no centro.
        if ctx.router.lock().focused_peer().is_some() {
            let (x, y) = ctx.router.lock().local_screen().center();
            let _ = ctx.warp.send((x, y));
        }
    }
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

    let placed = ctx.router.lock().peer_connected(&name, screen);
    if !placed {
        tracing::warn!(peer = %name, "cliente conectado sem posição no layout; posicione-o para usá-lo");
    }

    let (tx, mut outbox) = mpsc::unbounded_channel();
    ctx.peers.lock().insert(name.clone(), tx);
    tracing::info!(%addr, peer = %name, width = screen.width, height = screen.height, "cliente conectado");
    ctx.events.emit(ServiceEvent::PeerConnected { name: name.to_string(), addr, screen, placed });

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
    let had_focus = {
        let mut router = ctx.router.lock();
        let had_focus = router.focused_peer() == Some(&*name);
        router.peer_disconnected(&name, &mut |a| actions.push(a));
        had_focus
    };
    ctx.dispatch(actions);
    if had_focus {
        ctx.events.emit(ServiceEvent::FocusChanged { peer: None });
    }
    tracing::info!(peer = %name, "cliente desconectado");
    ctx.events.emit(ServiceEvent::PeerDisconnected { name: name.to_string() });
    result
}

/// Encerra um enlace de áudio sem bloquear o runtime assíncrono.
fn stop_link(link: AudioLink) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn_blocking(move || link.stop());
        }
        // Fora de um runtime (ex.: durante o desligamento), use uma thread.
        Err(_) => {
            std::thread::spawn(move || link.stop());
        }
    }
}

/// Guarda que encerra o enlace de áudio e libera a vaga ao sair de escopo.
struct AudioGuard {
    link: Option<AudioLink>,
    ctx: Arc<Shared>,
    peer: String,
}

impl Drop for AudioGuard {
    fn drop(&mut self) {
        if let Some(link) = self.link.take() {
            stop_link(link);
        }
        if let Some(audio) = &self.ctx.audio {
            audio.busy.store(false, Ordering::Release);
        }
        self.ctx.events.emit(ServiceEvent::AudioActive { peer: self.peer.clone(), active: false });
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
            ctx.events.emit(ServiceEvent::AudioActive { peer: peer.to_string(), active: true });
            Some(AudioGuard { link: Some(link), ctx: ctx.clone(), peer: peer.to_string() })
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
