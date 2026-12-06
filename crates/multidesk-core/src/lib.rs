//! # multidesk-core
//!
//! Núcleo independente de plataforma do multidesk. Tudo aqui é lógica pura ou
//! I/O assíncrono genérico, o que permite testar o comportamento do sistema
//! sem dispositivos reais de entrada ou áudio.
//!
//! Módulos:
//! - [`input`]: modelo de eventos de mouse/teclado trafegados na rede.
//! - [`protocol`]: mensagens de controle e de handshake.
//! - [`crypto`]: chave compartilhada, derivação de sessão e AEAD.
//! - [`transport`]: canal TCP enquadrado e cifrado (handshake incluso).
//! - [`topology`]: roteador de foco que decide quando o cursor muda de tela.
//! - [`audio`]: formato de fio, codec PCM, resampler e jitter buffer.
//! - [`config`]: arquivo de configuração TOML.
//! - [`events`]: eventos de status para interfaces gráficas.

pub mod audio;
pub mod config;
pub mod crypto;
pub mod error;
pub mod events;
pub mod input;
pub mod protocol;
pub mod topology;
pub mod transport;

pub use error::{Error, Result};

/// Versão do protocolo de rede. Incrementar a cada mudança incompatível.
pub const PROTOCOL_VERSION: u16 = 1;

/// Porta TCP padrão do canal de controle.
pub const DEFAULT_CONTROL_PORT: u16 = 24800;

/// Porta UDP padrão do canal de áudio.
pub const DEFAULT_AUDIO_PORT: u16 = 24801;
