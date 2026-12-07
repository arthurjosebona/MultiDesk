//! # multidesk-client
//!
//! Cliente do multidesk. Roda no computador secundário (ex.: notebook) e:
//!
//! 1. encontra o host pareado na rede local (descoberta automática), conecta
//!    e mantém a sessão (com reconexão automática);
//! 2. injeta localmente os eventos de mouse/teclado recebidos;
//! 3. envia o áudio do sistema ao servidor e reproduz o microfone recebido
//!    em um dispositivo local (tipicamente um cabo de áudio virtual que o
//!    Discord usa como microfone).
//!
//! O pareamento com um host novo é feito por [`pair`], com o código de 6
//! dígitos exibido no host.

pub mod discovery;

use std::net::{SocketAddr, UdpSocket};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use multidesk_audio::{AudioLink, AudioLinkConfig};
use multidesk_core::config::{Config, PairedHost};
use multidesk_core::crypto::SharedKey;
use multidesk_core::events::{EventSink, ServiceEvent};
use multidesk_core::input::{InputEvent, ScreenSize};
use multidesk_core::pairing::normalize_code;
use multidesk_core::protocol::{ControlMessage, RejectReason};
use multidesk_core::transport::{client_handshake, ClientAuth, Identity};

use crate::discovery::{discover, with_default_port};
use multidesk_input::inject::Injector;
use tokio::net::TcpStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
const PEER_TIMEOUT: Duration = Duration::from_secs(10);
/// Tempo de espera pelas respostas da descoberta.
const DISCOVERY_WAIT: Duration = Duration::from_millis(1200);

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
///
/// Termina com erro se este computador não estiver pareado (ou se o host o
/// tiver esquecido): nesse caso é preciso parear de novo com [`pair`].
pub async fn run_with(config: Config, server_override: Option<String>, events: EventSink) -> Result<()> {
    let Some(host) = config.client.host.clone() else {
        events.emit(ServiceEvent::ClientNotPaired);
        bail!("este computador ainda não está pareado com um host");
    };
    let key = SharedKey::from_hex(&host.key).context("chave de pareamento inválida")?;
    let me = identity(&config)?;
    let manual = server_override.or_else(|| config.client.server.clone()).filter(|s| !s.trim().is_empty());
    let screen = multidesk_input::screen_size().context("detectando resolução da tela")?;
    let inject = spawn_injector()?;
    let retry = Duration::from_secs(config.client.reconnect_secs.max(1));
    let mut last_known = host.address.clone();

    tracing::info!(
        name = %config.name,
        host = %host.name,
        width = screen.width,
        height = screen.height,
        "cliente multidesk iniciado"
    );

    loop {
        let target = match manual.as_deref() {
            Some(addr) => Some(with_default_port(addr)),
            None => locate(&config, &host, last_known.as_deref(), &events).await,
        };
        let reason = match target {
            None => {
                let msg = format!("\"{}\" não encontrado na rede", host.name);
                tracing::info!("{msg}");
                events.emit(ServiceEvent::ClientConnecting { server: host.name.clone() });
                msg
            }
            Some(server) => {
                last_known = Some(server.clone());
                events.emit(ServiceEvent::ClientConnecting { server: server.clone() });
                match session(&config, &me, &key, &host, &server, screen, &inject, &events).await {
                    Ok(()) => {
                        tracing::info!("sessão encerrada");
                        "sessão encerrada".to_string()
                    }
                    Err(e) if is_not_paired(&e) => {
                        tracing::warn!("o host não reconhece mais este computador; pareie de novo");
                        events.emit(ServiceEvent::ClientNotPaired);
                        return Err(e);
                    }
                    Err(e) => {
                        tracing::warn!("sessão encerrada: {e:#}");
                        format!("{e:#}")
                    }
                }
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

/// Encontra o endereço atual do host pareado: descoberta automática pelo
/// identificador e, se não responder, o último endereço conhecido.
async fn locate(
    config: &Config,
    host: &PairedHost,
    last_known: Option<&str>,
    events: &EventSink,
) -> Option<String> {
    if config.network.discovery {
        match discover(config.network.discovery_port, DISCOVERY_WAIT).await {
            Ok(found) => {
                if let Some(h) = found.into_iter().find(|h| h.info.device_id == host.id) {
                    let address = h.addr.to_string();
                    tracing::debug!(%address, "host encontrado pela descoberta");
                    events.emit(ServiceEvent::HostFound { address: address.clone() });
                    return Some(address);
                }
            }
            Err(e) => tracing::debug!(%e, "descoberta indisponível"),
        }
    }
    last_known.map(str::to_string)
}

fn identity(config: &Config) -> Result<Identity> {
    if config.id.is_empty() {
        bail!("configuração sem identificador de dispositivo (`id`)");
    }
    Ok(Identity { device_id: config.id.clone(), name: config.name.clone() })
}

fn is_not_paired(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        matches!(
            c.downcast_ref::<multidesk_core::Error>(),
            Some(multidesk_core::Error::Rejected(RejectReason::NotPaired))
        )
    })
}

/// Pareia este computador com o host em `address` usando o código de 6
/// dígitos exibido nele. Retorna o registro a gravar em `[client.host]`.
pub async fn pair(config: &Config, address: &str, code: &str) -> Result<PairedHost> {
    let code = normalize_code(code).context("o código deve ter 6 dígitos")?;
    let me = identity(config)?;
    let address = with_default_port(address);
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&address))
        .await
        .context("tempo esgotado ao conectar")?
        .with_context(|| format!("conectando a {address}"))?;
    stream.set_nodelay(true)?;
    let peer_addr = stream.peer_addr()?;

    let session =
        tokio::time::timeout(CONNECT_TIMEOUT, client_handshake(stream, &me, ClientAuth::Code(code)))
            .await
            .context("tempo esgotado no handshake")??;
    let mut channel = session.channel;
    channel.sender.send(&ControlMessage::PairConfirm).await?;
    let reply = tokio::time::timeout(CONNECT_TIMEOUT, channel.receiver.recv()).await;
    match reply {
        Ok(Ok(ControlMessage::Paired { key })) => {
            SharedKey::from_hex(&key).context("o host enviou uma chave inválida")?;
            tracing::info!(host = %session.server.name, "pareado com sucesso");
            Ok(PairedHost {
                id: session.server.device_id,
                name: session.server.name,
                key,
                address: Some(peer_addr.to_string()),
            })
        }
        Ok(Ok(other)) => Err(anyhow!("resposta inesperada do host: {other:?}")),
        Ok(Err(_)) | Err(_) => {
            Err(anyhow!("código incorreto ou expirado — confira o código exibido agora no host"))
        }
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

#[allow(clippy::too_many_arguments)]
async fn session(
    config: &Config,
    me: &Identity,
    key: &SharedKey,
    host: &PairedHost,
    server: &str,
    screen: ScreenSize,
    inject: &std_mpsc::Sender<InjectCmd>,
    events: &EventSink,
) -> Result<()> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(server))
        .await
        .context("tempo esgotado ao conectar")?
        .with_context(|| format!("conectando a {server}"))?;
    stream.set_nodelay(true)?;
    let server_addr = stream.peer_addr()?;

    let session =
        tokio::time::timeout(CONNECT_TIMEOUT, client_handshake(stream, me, ClientAuth::Key(key.clone())))
            .await
            .context("tempo esgotado no handshake")??;
    if session.server.device_id != host.id {
        bail!("{server} é \"{}\", não o host pareado \"{}\"", session.server.name, host.name);
    }
    let channel = session.channel;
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
        .context("chave de pareamento incorreta ou resposta inválida")?;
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
                capture: config.audio.client_capture.parse()?,
                playback: config.audio.client_playback.parse()?,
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
