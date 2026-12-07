//! # multidesk-audio
//!
//! Encaminhamento de áudio em tempo real entre dois computadores.
//!
//! Um [`AudioLink`] é simétrico: captura um dispositivo local e envia ao par
//! por UDP, e reproduz em outro dispositivo local o que recebe do par.
//!
//! | Lado     | captura                        | reprodução                        |
//! |----------|--------------------------------|-----------------------------------|
//! | servidor | microfone do headset           | fone do headset                   |
//! | cliente  | áudio do sistema (loopback)    | cabo virtual (microfone do Discord) |
//!
//! Threads de tempo real (callbacks do `cpal`) só trocam amostras com o
//! restante do sistema por meio de ring buffers SPSC sem locks (`rtrb`).

mod device;
mod link;

pub use device::{list_devices, DeviceInfo};
pub use link::{AudioLink, AudioLinkConfig, Levels};

use thiserror::Error;

/// Erros do subsistema de áudio.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error("dispositivo de áudio não encontrado: {0}")]
    DeviceNotFound(String),
    #[error("operação de áudio não suportada nesta plataforma: {0}")]
    Unsupported(String),
    #[error("erro do backend de áudio: {0}")]
    Backend(String),
    #[error("erro de E/S: {0}")]
    Io(#[from] std::io::Error),
}
