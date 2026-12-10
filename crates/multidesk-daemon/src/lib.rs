//! # multidesk-daemon
//!
//! Servidor do multidesk. Roda no computador principal — o que tem teclado,
//! mouse e headset físicos — e:
//!
//! 1. captura globalmente mouse e teclado;
//! 2. aceita conexões TCP cifradas dos clientes pareados e pareia novos
//!    clientes com o código de 6 dígitos exibido ao usuário;
//! 3. encaminha a entrada ao cliente quando o cursor cruza a borda da tela;
//! 4. troca áudio com o cliente via [`multidesk_audio::AudioLink`];
//! 5. responde à descoberta automática na rede local (UDP), anunciando a
//!    porta TCP em uso — que é escolhida automaticamente se a preferida
//!    estiver ocupada.
//!
//! O servidor pode ser iniciado e parado várias vezes no mesmo processo (a
//! GUI faz isso): a captura global é criada uma única vez e direcionada à
//! instância ativa por meio de um "hub".

use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use multidesk_audio::{AudioLink, AudioLinkConfig, Levels};
use multidesk_clipboard::ClipboardHandle;
use multidesk_core::clipboard::{Assembler, ClipboardContent, Outgoing};
use multidesk_core::config::{Config, Neighbor, PairedClient};
use multidesk_core::crypto::{AudioKeys, SharedKey};
use multidesk_core::discovery::{DiscoveryMessage, HostInfo, MAX_DATAGRAM};
use multidesk_core::events::{EventSink, ServiceEvent};
use multidesk_core::pairing::{new_device_id, PairingCode};
use multidesk_core::protocol::{coalesce_mouse_moves, ControlMessage, RejectReason};
use multidesk_core::topology::{Decision, FocusRouter, RouterAction};
use multidesk_core::transport::{server_handshake, Admission, Identity, SecureReceiver, SecureSender};
use multidesk_core::{CLIPBOARD_PACE, LATENCY_WARN_MS, METER_INTERVAL, PROTOCOL_VERSION};
use multidesk_input::capture::{can_suppress, spawn_capture};
use multidesk_input::inject::Injector;
use parking_lot::Mutex;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
const PEER_TIMEOUT: Duration = Duration::from_secs(10);
/// Tempo para o cliente confirmar o código após a troca PAKE.
const PAIR_TIMEOUT: Duration = Duration::from_secs(15);
/// Portas consecutivas tentadas quando a preferida está ocupada.
const PORT_ATTEMPTS: u16 = 10;
/// Máximo de mensagens enviadas num mesmo lote.
const MAX_BATCH: usize = 64;

type PeerMap = HashMap<Arc<str>, mpsc::UnboundedSender<ControlMessage>>;
type ClipboardPeers = HashMap<Arc<str>, mpsc::UnboundedSender<Arc<ClipboardContent>>>;

/// Opções de integração para quem embute o servidor (ex.: a GUI).
#[derive(Debug, Default)]
pub struct ServerOptions {
    /// Destino dos eventos de status.
    pub events: EventSink,
    /// Atualizações de layout aplicadas sem reiniciar o servidor.
    pub layout: Option<watch::Receiver<Vec<Neighbor>>>,
    /// Atualizações da lista de clientes pareados (ex.: "esquecer").
    pub paired: Option<watch::Receiver<Vec<PairedClient>>>,
}

/// Estado compartilhado entre a thread de captura e as sessões.
///
/// Ordem de locks: nunca segure `router` e `peers` ao mesmo tempo. As ações
/// do roteador são coletadas e despachadas depois de liberar o lock.
struct Shared {
    identity: Identity,
    paired: Mutex<Vec<PairedClient>>,
    pairing: Mutex<PairingCode>,
    router: Mutex<FocusRouter>,
    peers: Mutex<PeerMap>,
    warp: std_mpsc::Sender<(f64, f64)>,
    audio: Option<AudioContext>,
    events: EventSink,
    /// Área de transferência local (se o compartilhamento estiver ligado).
    clipboard: Option<ClipboardHandle>,
    /// Filas de área de transferência de cada cliente conectado.
    clip_peers: Mutex<ClipboardPeers>,
}

struct AudioContext {
    socket: UdpSocket,
    port: u16,
    busy: AtomicBool,
    config: AudioLinkConfig,
}

impl Shared {
    /// Decide como tratar um pedido de conexão (chamado no handshake).
    fn admit(&self, pairing: bool, device_id: &str) -> Admission {
        if pairing {
            return Admission::Pair(self.pairing.lock().code().to_string());
        }
        self.paired
            .lock()
            .iter()
            .find(|p| p.id == device_id)
            .and_then(|p| SharedKey::from_hex(&p.key).ok())
            .map_or(Admission::Reject(RejectReason::NotPaired), Admission::Key)
    }

    /// Envia um conteúdo da área de transferência a todos os clientes,
    /// exceto `except` (de quem ele veio).
    fn broadcast_clipboard(&self, content: Arc<ClipboardContent>, except: Option<&str>) {
        for (name, tx) in self.clip_peers.lock().iter() {
            if Some(&**name) != except {
                let _ = tx.send(content.clone());
            }
        }
    }

    fn announce_code(&self) {
        let code = self.pairing.lock().code().to_string();
        // O código só aparece na tela/terminal do host (pelo evento), nunca
        // no log: o serviço em segundo plano grava o log em arquivo.
        tracing::info!("novo código de pareamento disponível na tela do host");
        self.events.emit(ServiceEvent::PairingCode { code });
    }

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
    let device_id = if config.id.is_empty() { new_device_id() } else { config.id.clone() };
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

    let listener = bind_listener(config.server.listen).await?;
    let local_addr = listener.local_addr()?;

    let clipboard = if config.clipboard.enabled {
        match multidesk_clipboard::spawn() {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!(%e, "compartilhamento da área de transferência desativado");
                None
            }
        }
    } else {
        None
    };

    let ctx = Arc::new(Shared {
        identity: Identity { device_id, name: config.name.clone() },
        paired: Mutex::new(config.server.paired.clone()),
        pairing: Mutex::new(PairingCode::new()),
        router: Mutex::new(router),
        peers: Mutex::new(HashMap::new()),
        warp: spawn_warp_thread()?,
        audio,
        events: options.events.clone(),
        clipboard: clipboard.as_ref().map(|(h, _)| h.clone()),
        clip_peers: Mutex::new(HashMap::new()),
    });
    if let Some((_, changes)) = clipboard {
        tokio::spawn(forward_local_clipboard(changes, Arc::downgrade(&ctx)));
    }

    let hub = capture_hub()?;
    let mut capture_failed = hub.failed.subscribe();
    if let Some(reason) = capture_failed.borrow().clone() {
        bail!("captura de entrada indisponível: {reason}");
    }
    let _registration = hub.register(ctx.clone());

    if let Some(layout) = options.layout {
        tokio::spawn(apply_layout_updates(layout, ctx.clone()));
    }
    if let Some(paired) = options.paired {
        tokio::spawn(apply_paired_updates(paired, ctx.clone()));
    }
    if config.network.discovery {
        let info = HostInfo {
            version: PROTOCOL_VERSION,
            device_id: ctx.identity.device_id.clone(),
            name: config.name.clone(),
            port: local_addr.port(),
        };
        tokio::spawn(discovery_responder(config.network.discovery_port, info));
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
    ctx.announce_code();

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

/// Repassa aos clientes o que for copiado neste computador.
async fn forward_local_clipboard(mut changes: mpsc::UnboundedReceiver<ClipboardContent>, ctx: Weak<Shared>) {
    while let Some(content) = changes.recv().await {
        let Some(ctx) = ctx.upgrade() else { return };
        tracing::debug!(conteudo = %content.describe(), "área de transferência local enviada aos clientes");
        ctx.broadcast_clipboard(Arc::new(content), None);
    }
}

/// Publica a latência medida pelo keep-alive e avisa quando está alta.
fn report_latency(events: &EventSink, peer: &str, epoch: Instant, sent_ms: u64) {
    let now = u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
    let ms = u32::try_from(now.saturating_sub(sent_ms)).unwrap_or(u32::MAX);
    if ms > LATENCY_WARN_MS {
        tracing::warn!(%peer, ms, "latência alta na rede (Wi-Fi instável ou rede congestionada?)");
    }
    events.emit(ServiceEvent::Latency { peer: peer.to_string(), ms });
}

async fn apply_layout_updates(mut layout: watch::Receiver<Vec<Neighbor>>, ctx: Arc<Shared>) {
    while layout.changed().await.is_ok() {
        let neighbors = layout.borrow_and_update().clone();
        ctx.router.lock().set_neighbors(neighbors.iter().map(|n| (n.edge, n.name.as_str())));
        tracing::info!(vizinhos = neighbors.len(), "layout de telas atualizado");
    }
}

async fn apply_paired_updates(mut paired: watch::Receiver<Vec<PairedClient>>, ctx: Arc<Shared>) {
    while paired.changed().await.is_ok() {
        let list = paired.borrow_and_update().clone();
        tracing::info!(clientes = list.len(), "lista de clientes pareados atualizada");
        *ctx.paired.lock() = list;
    }
}

/// Escuta na porta preferida; se estiver ocupada, tenta as seguintes e, por
/// fim, deixa o sistema escolher. A porta real é anunciada pela descoberta.
async fn bind_listener(preferred: SocketAddr) -> Result<TcpListener> {
    if preferred.port() != 0 {
        for offset in 0..PORT_ATTEMPTS {
            let Some(port) = preferred.port().checked_add(offset) else { break };
            let addr = SocketAddr::new(preferred.ip(), port);
            match TcpListener::bind(addr).await {
                Ok(l) => {
                    if offset > 0 {
                        tracing::info!(preferida = preferred.port(), usada = port, "porta preferida ocupada");
                    }
                    return Ok(l);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
                Err(e) => return Err(e).with_context(|| format!("escutando em {addr}")),
            }
        }
    }
    let any = SocketAddr::new(preferred.ip(), 0);
    TcpListener::bind(any).await.with_context(|| format!("escutando em {any}"))
}

/// Responde a sondas de descoberta com o anúncio deste host.
async fn discovery_responder(port: u16, info: HostInfo) {
    let socket = match tokio::net::UdpSocket::bind(("0.0.0.0", port)).await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(%e, port, "descoberta automática indisponível; clientes precisarão do IP");
            return;
        }
    };
    let announce = DiscoveryMessage::Announce(info).encode();
    let mut buf = [0u8; MAX_DATAGRAM];
    tracing::debug!(port, "respondendo à descoberta na rede local");
    loop {
        let (len, from) = match socket.recv_from(&mut buf).await {
            Ok(r) => r,
            Err(e) => {
                // No Windows, um ICMP "porta inalcançável" de um envio anterior
                // aparece como erro no próximo recv; basta continuar.
                tracing::trace!(%e, "erro ao receber sonda de descoberta");
                continue;
            }
        };
        if matches!(DiscoveryMessage::decode(&buf[..len]), Some(DiscoveryMessage::Probe { .. })) {
            tracing::trace!(%from, "sonda de descoberta");
            let _ = socket.send_to(&announce, from).await;
        }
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
    let handshake =
        server_handshake(stream, &ctx.identity, |req| ctx.admit(req.pairing, &req.peer.device_id));
    let session = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake)
        .await
        .context("tempo esgotado no handshake")?
        .map_err(|e| {
            if matches!(e, multidesk_core::Error::Rejected(RejectReason::NotPaired)) {
                tracing::info!(%addr, "conexão de dispositivo não pareado recusada");
            }
            e
        })?;
    if session.pairing {
        let channel = session.channel;
        return handle_pairing(channel.sender, channel.receiver, session.peer, addr, &ctx).await;
    }
    let mut sender = session.channel.sender;
    let mut receiver = session.channel.receiver;
    let audio_keys = session.channel.audio_keys;

    let hello = tokio::time::timeout(HANDSHAKE_TIMEOUT, receiver.recv())
        .await
        .context("tempo esgotado aguardando Hello")?
        .context("chave de pareamento incorreta ou Hello inválido")?;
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
    let (clip_tx, mut clip_rx) = mpsc::unbounded_channel::<Arc<ClipboardContent>>();
    let mut clip_open = ctx.clipboard.is_some();
    if clip_open {
        ctx.clip_peers.lock().insert(name.clone(), clip_tx);
    }
    tracing::info!(%addr, peer = %name, width = screen.width, height = screen.height, "cliente conectado");
    ctx.events.emit(ServiceEvent::PeerConnected { name: name.to_string(), addr, screen, placed });

    let result: Result<()> = async {
        let server_audio_port = ctx.audio.as_ref().map_or(0, |a| a.port);
        sender
            .send(&ControlMessage::Welcome { name: ctx.identity.name.clone(), audio_port: server_audio_port })
            .await?;

        let audio = start_audio(&ctx, &name, addr, audio_port, audio_keys).await;
        let levels = audio.as_ref().and_then(AudioGuard::levels);

        // O primeiro ping sai só depois de um intervalo: no início o par ainda está
        // abrindo o áudio e a medida sairia inflada.
        let mut keepalive =
            tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE_INTERVAL, KEEPALIVE_INTERVAL);
        let mut meter = tokio::time::interval(METER_INTERVAL);
        let mut pace = tokio::time::interval(CLIPBOARD_PACE);
        pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut clip_out = Outgoing::default();
        let mut clip_in = Assembler::default();
        let mut batch = Vec::with_capacity(MAX_BATCH);
        let mut last_rx = Instant::now();
        let epoch = Instant::now();
        loop {
            tokio::select! {
                // Entrada tem prioridade sobre todo o resto.
                biased;
                out = outbox.recv() => {
                    let Some(first) = out else { break };
                    batch.push(first);
                    while batch.len() < MAX_BATCH {
                        match outbox.try_recv() {
                            Ok(msg) => batch.push(msg),
                            Err(_) => break,
                        }
                    }
                    // Se a rede atrasou, manda só a posição mais recente do
                    // cursor em vez de todo o caminho acumulado.
                    coalesce_mouse_moves(&mut batch);
                    for msg in batch.drain(..) {
                        sender.feed(&msg).await?;
                    }
                    sender.flush().await?;
                }
                incoming = receiver.recv() => {
                    last_rx = Instant::now();
                    match incoming? {
                        ControlMessage::Ping(n) => sender.send(&ControlMessage::Pong(n)).await?,
                        ControlMessage::Pong(n) => report_latency(&ctx.events, &name, epoch, n),
                        ControlMessage::Clipboard(chunk) => match clip_in.push(chunk) {
                            Ok(Some(content)) => {
                                if let Some(local) = &ctx.clipboard {
                                    tracing::info!(peer = %name, conteudo = %content.describe(), "área de transferência recebida");
                                    local.set(content.clone());
                                    ctx.broadcast_clipboard(Arc::new(content), Some(&name));
                                }
                            }
                            Ok(None) => {}
                            Err(e) => tracing::warn!(peer = %name, %e, "área de transferência recebida inválida"),
                        },
                        ControlMessage::Bye { reason } => {
                            tracing::info!(peer = %name, %reason, "cliente se despediu");
                            break;
                        }
                        other => tracing::debug!(?other, "mensagem inesperada do cliente"),
                    }
                }
                content = clip_rx.recv(), if clip_open => match content {
                    Some(content) => {
                        if let Err(e) = clip_out.replace(&content) {
                            tracing::warn!(%e, "área de transferência não enviada");
                        }
                    }
                    None => clip_open = false,
                },
                _ = pace.tick(), if !clip_out.is_empty() => {
                    if let Some(chunk) = clip_out.next_chunk() {
                        sender.send(&ControlMessage::Clipboard(chunk)).await?;
                    }
                }
                _ = meter.tick(), if levels.is_some() => {
                    if let Some(levels) = &levels {
                        let (sent, received) = levels.take();
                        ctx.events.emit(ServiceEvent::AudioLevels { peer: name.to_string(), sent, received });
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
        drop(audio);
        Ok(())
    }
    .await;

    ctx.clip_peers.lock().remove(&name);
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

/// Conclui um pareamento: o cliente prova que digitou o código certo (sua
/// primeira mensagem só abre com a chave correta do PAKE) e recebe a chave
/// de longo prazo.
async fn handle_pairing<W, R>(
    mut sender: SecureSender<W>,
    mut receiver: SecureReceiver<R>,
    peer: Identity,
    addr: SocketAddr,
    ctx: &Arc<Shared>,
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
    R: tokio::io::AsyncRead + Unpin,
{
    let confirmed = matches!(
        tokio::time::timeout(PAIR_TIMEOUT, receiver.recv()).await,
        Ok(Ok(ControlMessage::PairConfirm))
    );
    if !confirmed {
        let rotated = ctx.pairing.lock().record_failure();
        tracing::warn!(%addr, peer = %peer.name, "pareamento recusado: código incorreto");
        ctx.events.emit(ServiceEvent::PairingFailed { name: peer.name.clone() });
        if rotated {
            tracing::warn!("muitas tentativas erradas; código de pareamento trocado");
            ctx.announce_code();
        }
        bail!("código de pareamento incorreto");
    }

    let key = SharedKey::generate();
    sender.send(&ControlMessage::Paired { key: key.to_hex() }).await?;
    let client = PairedClient { id: peer.device_id.clone(), name: peer.name.clone(), key: key.to_hex() };
    {
        let mut paired = ctx.paired.lock();
        paired.retain(|p| p.id != client.id);
        paired.push(client.clone());
    }
    tracing::info!(%addr, peer = %peer.name, "cliente pareado");
    ctx.events.emit(ServiceEvent::ClientPaired { client });
    ctx.pairing.lock().rotate();
    ctx.announce_code();
    Ok(())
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

impl AudioGuard {
    fn levels(&self) -> Option<Arc<Levels>> {
        self.link.as_ref().map(AudioLink::levels)
    }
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
