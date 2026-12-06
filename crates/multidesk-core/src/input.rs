//! Modelo de eventos de entrada independente de plataforma.
//!
//! Os backends (crate `multidesk-input`) convertem eventos nativos para estes
//! tipos antes de enviá-los pela rede, de modo que o protocolo não dependa da
//! biblioteca de captura escolhida.

use serde::{Deserialize, Serialize};

/// Dimensões de uma tela em pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenSize {
    pub width: u32,
    pub height: u32,
}

impl ScreenSize {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    /// Ponto central da tela.
    pub fn center(&self) -> (f64, f64) {
        (f64::from(self.width) / 2.0, f64::from(self.height) / 2.0)
    }

    /// Maior coordenada X válida.
    pub fn max_x(&self) -> f64 {
        f64::from(self.width.saturating_sub(1))
    }

    /// Maior coordenada Y válida.
    pub fn max_y(&self) -> f64 {
        f64::from(self.height.saturating_sub(1))
    }

    /// Limita um ponto à área da tela.
    pub fn clamp(&self, x: f64, y: f64) -> (f64, f64) {
        (x.clamp(0.0, self.max_x()), y.clamp(0.0, self.max_y()))
    }
}

/// Botões do mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Other(u8),
}

/// Evento de entrada trafegado entre computadores.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    /// Posição absoluta do cursor no espaço de tela do destino.
    MouseMove { x: f64, y: f64 },
    /// Botão do mouse pressionado ou solto.
    Button { button: MouseButton, pressed: bool },
    /// Rolagem (unidades de "clique" de roda).
    Wheel { dx: i64, dy: i64 },
    /// Tecla pressionada ou solta.
    Key { key: KeyCode, pressed: bool },
}

/// Lista canônica de teclas físicas conhecidas pelo multidesk.
///
/// A macro recebe o nome de outra macro e a invoca com a lista completa de
/// variantes. Isso permite que backends gerem tabelas de conversão
/// exaustivas a partir de uma única fonte da verdade.
#[macro_export]
macro_rules! with_key_list {
    ($callback:ident) => {
        $callback! {
            Alt, AltGr, Backspace, CapsLock, ControlLeft, ControlRight, Delete,
            DownArrow, End, Escape,
            F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
            Home, LeftArrow, MetaLeft, MetaRight, PageDown, PageUp, Return,
            RightArrow, ShiftLeft, ShiftRight, Space, Tab, UpArrow,
            PrintScreen, ScrollLock, Pause, NumLock,
            BackQuote, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, Num0,
            Minus, Equal,
            KeyQ, KeyW, KeyE, KeyR, KeyT, KeyY, KeyU, KeyI, KeyO, KeyP,
            LeftBracket, RightBracket,
            KeyA, KeyS, KeyD, KeyF, KeyG, KeyH, KeyJ, KeyK, KeyL,
            SemiColon, Quote, BackSlash, IntlBackslash,
            KeyZ, KeyX, KeyC, KeyV, KeyB, KeyN, KeyM, Comma, Dot, Slash,
            Insert, KpReturn, KpMinus, KpPlus, KpMultiply, KpDivide,
            Kp0, Kp1, Kp2, Kp3, Kp4, Kp5, Kp6, Kp7, Kp8, Kp9, KpDelete,
            Function
        }
    };
}

macro_rules! define_keycode {
    ($($key:ident),* $(,)?) => {
        /// Tecla física. `Unknown` carrega o código nativo da plataforma de origem.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum KeyCode {
            $($key,)*
            Unknown(u32),
        }

        impl KeyCode {
            /// Todas as teclas nomeadas (exclui `Unknown`).
            pub const ALL: &'static [KeyCode] = &[$(KeyCode::$key),*];
        }
    };
}

with_key_list!(define_keycode);

impl KeyCode {
    /// Teclas modificadoras, úteis para liberar estados "presos".
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            KeyCode::Alt
                | KeyCode::AltGr
                | KeyCode::ControlLeft
                | KeyCode::ControlRight
                | KeyCode::ShiftLeft
                | KeyCode::ShiftRight
                | KeyCode::MetaLeft
                | KeyCode::MetaRight
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_clamp_and_center() {
        let s = ScreenSize::new(1920, 1080);
        assert_eq!(s.center(), (960.0, 540.0));
        assert_eq!(s.clamp(-5.0, 5000.0), (0.0, 1079.0));
    }

    #[test]
    fn key_list_is_complete_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for k in KeyCode::ALL {
            assert!(seen.insert(*k), "tecla duplicada: {k:?}");
        }
        assert!(KeyCode::ALL.len() > 90);
        assert!(KeyCode::ShiftLeft.is_modifier());
        assert!(!KeyCode::KeyA.is_modifier());
    }
}
