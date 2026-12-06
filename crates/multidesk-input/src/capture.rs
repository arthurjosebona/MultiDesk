//! Captura global de entrada no servidor.
//!
//! O `rdev` exige que o laço de captura rode em uma thread dedicada que nunca
//! retorna. O callback recebido aqui é chamado nessa thread para cada evento
//! e deve ser rápido: no Windows, hooks de baixo nível que demoram são
//! removidos pelo sistema. Efeitos colaterais pesados (rede, reposicionamento
//! do cursor) devem ser despachados para outras threads.

use std::cell::RefCell;
use std::thread::{self, JoinHandle};

use multidesk_core::input::InputEvent;
use multidesk_core::topology::Decision;

use crate::keymap::event_from_rdev;
use crate::InputError;

/// Indica se esta plataforma/compilação consegue bloquear eventos locais.
pub const fn can_suppress() -> bool {
    cfg!(any(target_os = "windows", target_os = "macos", all(target_os = "linux", feature = "linux-grab")))
}

/// Inicia a captura em uma thread dedicada.
///
/// A thread vive até o fim do processo; ela só termina se o backend falhar,
/// e nesse caso o `JoinHandle` devolve o erro.
pub fn spawn_capture<F>(handler: F) -> std::io::Result<JoinHandle<Result<(), InputError>>>
where
    F: FnMut(InputEvent) -> Decision + Send + 'static,
{
    thread::Builder::new().name("multidesk-capture".into()).spawn(move || run(RefCell::new(handler)))
}

#[cfg(any(target_os = "windows", target_os = "macos", all(target_os = "linux", feature = "linux-grab")))]
fn run<F>(handler: RefCell<F>) -> Result<(), InputError>
where
    F: FnMut(InputEvent) -> Decision + 'static,
{
    tracing::info!("captura de entrada iniciada (modo grab, com supressão)");
    rdev::grab(move |event| {
        let ev = event_from_rdev(&event.event_type);
        // `try_borrow_mut` evita pânico caso o backend reentre no callback.
        let decision = match handler.try_borrow_mut() {
            Ok(mut h) => h(ev),
            Err(_) => Decision::Pass,
        };
        match decision {
            Decision::Pass => Some(event),
            Decision::Suppress => None,
        }
    })
    .map_err(|e| InputError::Capture(format!("{e:?}")))
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    all(target_os = "linux", feature = "linux-grab")
)))]
fn run<F>(handler: RefCell<F>) -> Result<(), InputError>
where
    F: FnMut(InputEvent) -> Decision + 'static,
{
    tracing::warn!(
        "captura sem supressão: eventos continuam chegando ao sistema local \
         (compile com a feature `linux-grab` para bloqueá-los)"
    );
    rdev::listen(move |event| {
        if let Ok(mut h) = handler.try_borrow_mut() {
            let _ = h(event_from_rdev(&event.event_type));
        }
    })
    .map_err(|e| InputError::Capture(format!("{e:?}")))
}
