//! # multidesk-core
//!
//! Núcleo independente de plataforma do multidesk. Tudo aqui é lógica pura ou
//! I/O assíncrono genérico, o que permite testar o comportamento do sistema
//! sem dispositivos reais de entrada ou áudio.
//!
//! Módulos:
//! - [`input`]: modelo de eventos de mouse/teclado trafegados na rede.
//! - [`protocol`]: mensagens de controle e de handshake.
//! - [`crypto`]: chaves, derivação de sessão e AEAD.
//! - [`pairing`]: código de 6 dígitos e troca PAKE (SPAKE2).
//! - [`discovery`]: mensagens de descoberta automática do host na rede local.
//! - [`transport`]: canal TCP enquadrado e cifrado (handshake incluso).
//! - [`topology`]: roteador de foco que decide quando o cursor muda de tela.
//! - [`audio`]: formato de fio, codec PCM, resampler e jitter buffer.
//! - [`config`]: arquivo de configuração TOML.
//! - [`events`]: eventos de status para interfaces gráficas.
//! - [`service`]: controle do serviço em segundo plano (status/parar).

pub mod audio;
pub mod clipboard;
pub mod config;
pub mod crypto;
pub mod discovery;
pub mod error;
pub mod events;
pub mod input;
pub mod pairing;
pub mod protocol;
pub mod service;
pub mod topology;
pub mod transport;

pub use error::{Error, Result};

/// Versão do protocolo de rede. Incrementar a cada mudança incompatível.
pub const PROTOCOL_VERSION: u16 = 3;

/// Intervalo entre pedaços da área de transferência (16 KiB a cada 4 ms ≈
/// 4 MB/s), para não represar eventos de mouse atrás de uma imagem grande.
pub const CLIPBOARD_PACE: std::time::Duration = std::time::Duration::from_millis(4);
/// Intervalo dos medidores de nível de áudio enviados à interface.
pub const METER_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);
/// Ida e volta do keep-alive acima disso é registrada como aviso.
pub const LATENCY_WARN_MS: u32 = 250;

/// Porta TCP padrão do canal de controle.
pub const DEFAULT_CONTROL_PORT: u16 = 24800;

/// Porta UDP padrão do canal de áudio (0 = escolhida pelo sistema).
pub const DEFAULT_AUDIO_PORT: u16 = 0;

/// Porta UDP fixa usada para descobrir hosts na rede local.
pub const DEFAULT_DISCOVERY_PORT: u16 = 24802;
