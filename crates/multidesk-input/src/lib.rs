//! # multidesk-input
//!
//! Backend de entrada do multidesk, construído sobre o crate `rdev`.
//!
//! - [`capture`]: captura global de mouse/teclado no servidor, com supressão
//!   de eventos quando o foco está em outro computador.
//! - [`inject`]: injeção de eventos no cliente.
//! - [`keymap`]: conversão entre os tipos do `rdev` e o modelo do núcleo.
//!
//! Plataformas: Windows (completo), Linux X11 (injeção completa; captura com
//! supressão requer a feature `linux-grab`). Wayland ainda não é suportado.

pub mod capture;
pub mod inject;
pub mod keymap;

use multidesk_core::input::ScreenSize;
use thiserror::Error;

/// Erros do backend de entrada.
#[derive(Debug, Error)]
pub enum InputError {
    #[error("falha na captura de entrada: {0}")]
    Capture(String),
    #[error("falha ao injetar evento: {0}")]
    Inject(String),
    #[error("não foi possível obter a resolução da tela: {0}")]
    Display(String),
}

/// Resolução da tela principal.
pub fn screen_size() -> Result<ScreenSize, InputError> {
    let (w, h) = rdev::display_size().map_err(|e| InputError::Display(format!("{e:?}")))?;
    let to_u32 =
        |v: u64| u32::try_from(v).map_err(|_| InputError::Display(format!("dimensão inválida: {v}")));
    Ok(ScreenSize::new(to_u32(w)?, to_u32(h)?))
}
