//! Conversões entre tipos do `rdev` e do núcleo do multidesk.
//!
//! As tabelas de teclas são geradas a partir de [`multidesk_core::with_key_list`],
//! garantindo correspondência exaustiva em tempo de compilação.

use multidesk_core::input::{InputEvent, KeyCode, MouseButton};
use rdev::{Button, EventType, Key};

macro_rules! define_mapping {
    ($($key:ident),* $(,)?) => {
        /// Converte uma tecla do `rdev` para o modelo do núcleo.
        pub fn key_from_rdev(key: Key) -> KeyCode {
            match key {
                $(Key::$key => KeyCode::$key,)*
                Key::Unknown(code) => KeyCode::Unknown(code),
            }
        }

        /// Converte uma tecla do núcleo para o `rdev`.
        pub fn key_to_rdev(key: KeyCode) -> Key {
            match key {
                $(KeyCode::$key => Key::$key,)*
                KeyCode::Unknown(code) => Key::Unknown(code),
            }
        }
    };
}

multidesk_core::with_key_list!(define_mapping);

pub fn button_from_rdev(b: Button) -> MouseButton {
    match b {
        Button::Left => MouseButton::Left,
        Button::Right => MouseButton::Right,
        Button::Middle => MouseButton::Middle,
        Button::Unknown(n) => MouseButton::Other(n),
    }
}

pub fn button_to_rdev(b: MouseButton) -> Button {
    match b {
        MouseButton::Left => Button::Left,
        MouseButton::Right => Button::Right,
        MouseButton::Middle => Button::Middle,
        MouseButton::Other(n) => Button::Unknown(n),
    }
}

/// Converte um evento nativo em evento do núcleo.
pub fn event_from_rdev(ev: &EventType) -> InputEvent {
    match *ev {
        EventType::KeyPress(k) => InputEvent::Key { key: key_from_rdev(k), pressed: true },
        EventType::KeyRelease(k) => InputEvent::Key { key: key_from_rdev(k), pressed: false },
        EventType::ButtonPress(b) => InputEvent::Button { button: button_from_rdev(b), pressed: true },
        EventType::ButtonRelease(b) => InputEvent::Button { button: button_from_rdev(b), pressed: false },
        EventType::MouseMove { x, y } => InputEvent::MouseMove { x, y },
        EventType::Wheel { delta_x, delta_y } => InputEvent::Wheel { dx: delta_x, dy: delta_y },
    }
}

/// Converte um evento do núcleo em evento nativo.
pub fn event_to_rdev(ev: InputEvent) -> EventType {
    match ev {
        InputEvent::Key { key, pressed: true } => EventType::KeyPress(key_to_rdev(key)),
        InputEvent::Key { key, pressed: false } => EventType::KeyRelease(key_to_rdev(key)),
        InputEvent::Button { button, pressed: true } => EventType::ButtonPress(button_to_rdev(button)),
        InputEvent::Button { button, pressed: false } => EventType::ButtonRelease(button_to_rdev(button)),
        InputEvent::MouseMove { x, y } => EventType::MouseMove { x, y },
        InputEvent::Wheel { dx, dy } => EventType::Wheel { delta_x: dx, delta_y: dy },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_roundtrips() {
        for &k in KeyCode::ALL {
            assert_eq!(key_from_rdev(key_to_rdev(k)), k);
        }
        assert_eq!(key_from_rdev(Key::Unknown(226)), KeyCode::Unknown(226));
    }

    #[test]
    fn events_roundtrip() {
        let events = [
            InputEvent::Key { key: KeyCode::KeyZ, pressed: true },
            InputEvent::Button { button: MouseButton::Other(4), pressed: false },
            InputEvent::MouseMove { x: 1.5, y: 2.5 },
            InputEvent::Wheel { dx: 0, dy: -1 },
        ];
        for ev in events {
            assert_eq!(event_from_rdev(&event_to_rdev(ev)), ev);
        }
    }
}
