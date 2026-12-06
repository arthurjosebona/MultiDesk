//! Injeção de eventos de entrada no sistema local.

use std::collections::HashSet;

use multidesk_core::input::{InputEvent, KeyCode, MouseButton};
use rdev::EventType;

use crate::keymap::{button_to_rdev, event_to_rdev, key_to_rdev};
use crate::InputError;

/// Injeta eventos e lembra quais teclas/botões estão pressionados para
/// poder liberá-los quando o foco sai ou a conexão cai.
#[derive(Debug, Default)]
pub struct Injector {
    keys: HashSet<KeyCode>,
    buttons: HashSet<MouseButton>,
}

impl Injector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Injeta um evento vindo do servidor.
    pub fn inject(&mut self, ev: InputEvent) -> Result<(), InputError> {
        match ev {
            InputEvent::Key { key, pressed } => {
                if pressed {
                    self.keys.insert(key);
                } else {
                    self.keys.remove(&key);
                }
            }
            InputEvent::Button { button, pressed } => {
                if pressed {
                    self.buttons.insert(button);
                } else {
                    self.buttons.remove(&button);
                }
            }
            InputEvent::MouseMove { .. } | InputEvent::Wheel { .. } => {}
        }
        simulate(&event_to_rdev(ev))
    }

    /// Move o cursor para uma posição absoluta.
    pub fn warp(&mut self, x: f64, y: f64) -> Result<(), InputError> {
        simulate(&EventType::MouseMove { x, y })
    }

    /// Solta todas as teclas e botões ainda pressionados.
    pub fn release_all(&mut self) {
        for key in self.keys.drain() {
            if let Err(e) = simulate(&EventType::KeyRelease(key_to_rdev(key))) {
                tracing::warn!(%e, ?key, "falha ao liberar tecla");
            }
        }
        for button in self.buttons.drain() {
            if let Err(e) = simulate(&EventType::ButtonRelease(button_to_rdev(button))) {
                tracing::warn!(%e, ?button, "falha ao liberar botão");
            }
        }
    }

    /// Quantidade de teclas e botões atualmente pressionados.
    pub fn held(&self) -> usize {
        self.keys.len() + self.buttons.len()
    }
}

fn simulate(ev: &EventType) -> Result<(), InputError> {
    rdev::simulate(ev).map_err(|e| InputError::Inject(format!("{ev:?}: {e:?}")))
}
