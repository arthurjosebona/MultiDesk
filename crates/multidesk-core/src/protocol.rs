//! Mensagens trafegadas no canal de controle (TCP).
//!
//! O fluxo de uma sessão é:
//!
//! 1. `Handshake::ClientHello` / `Handshake::ServerHello` em texto claro, com
//!    versão de protocolo, nonces, identificadores e nomes dos dispositivos.
//!    - Conexão normal: o host procura a chave de pareamento do cliente pelo
//!      `device_id`; se não houver, responde `Handshake::Reject`.
//!    - Pareamento: as duas mensagens carregam a troca PAKE derivada do
//!      código de 6 dígitos (ver [`crate::pairing`]).
//! 2. Ambos derivam chaves de sessão a partir da chave de pareamento (ou da
//!    chave do PAKE) e dos nonces.
//! 3. A partir daqui todo quadro é cifrado e carrega um [`ControlMessage`].
//!    - Conexão normal: o cliente envia `Hello`, o servidor responde `Welcome`.
//!    - Pareamento: o cliente envia `PairConfirm`, o servidor responde
//!      `Paired` com a chave de longo prazo e encerra a conexão.

use serde::{Deserialize, Serialize};

use crate::input::{InputEvent, ScreenSize};

/// Tamanho dos nonces de handshake.
pub const NONCE_LEN: usize = 32;

/// O que o cliente quer nesta conexão.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelloMode {
    /// Conectar usando a chave obtida em um pareamento anterior.
    Connect,
    /// Parear: mensagem PAKE derivada do código digitado.
    Pair { pake: Vec<u8> },
}

/// Motivo de recusa no handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    /// O host não conhece este dispositivo (nunca pareado ou esquecido).
    NotPaired,
    /// O host não está aceitando pareamentos agora.
    PairingUnavailable,
    /// Versões de protocolo diferentes.
    VersionMismatch,
}

/// Mensagens de handshake (não cifradas).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Handshake {
    ClientHello {
        version: u16,
        nonce: [u8; NONCE_LEN],
        device_id: String,
        name: String,
        mode: HelloMode,
    },
    ServerHello {
        version: u16,
        nonce: [u8; NONCE_LEN],
        device_id: String,
        name: String,
        /// Resposta PAKE (somente no pareamento).
        pake: Option<Vec<u8>>,
    },
    Reject {
        version: u16,
        reason: RejectReason,
    },
}

/// Mensagens do canal de controle após o handshake (sempre cifradas).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ControlMessage {
    /// Cliente → servidor: apresentação.
    Hello {
        name: String,
        screen: ScreenSize,
        /// Porta UDP onde o cliente recebe áudio (0 = áudio desabilitado).
        audio_port: u16,
    },
    /// Servidor → cliente: aceite da sessão.
    Welcome {
        name: String,
        /// Porta UDP onde o servidor recebe áudio (0 = áudio desabilitado).
        audio_port: u16,
    },
    /// Servidor → cliente: o cursor entrou na tela do cliente nesta posição.
    Enter {
        x: f64,
        y: f64,
    },
    /// Servidor → cliente: o foco voltou para outra tela.
    Leave,
    /// Servidor → cliente: evento de entrada a injetar.
    Input(InputEvent),
    /// Verificação de vida; o par responde `Pong` com o mesmo valor.
    Ping(u64),
    Pong(u64),
    /// Encerramento ordenado.
    Bye {
        reason: String,
    },
    /// Cliente → servidor (pareamento): prova de que o código estava certo
    /// (só é possível cifrar esta mensagem com a chave correta do PAKE).
    PairConfirm,
    /// Servidor → cliente (pareamento): chave de longo prazo em hexadecimal.
    Paired {
        key: String,
    },
}

impl ControlMessage {
    pub fn encode(&self) -> crate::Result<Vec<u8>> {
        Ok(postcard::to_stdvec(self)?)
    }

    pub fn decode(bytes: &[u8]) -> crate::Result<Self> {
        Ok(postcard::from_bytes(bytes)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{KeyCode, MouseButton};

    #[test]
    fn control_message_roundtrip() {
        let msgs = [
            ControlMessage::Hello {
                name: "notebook".into(),
                screen: ScreenSize::new(1366, 768),
                audio_port: 24801,
            },
            ControlMessage::Input(InputEvent::Key { key: KeyCode::KeyA, pressed: true }),
            ControlMessage::Input(InputEvent::Button { button: MouseButton::Left, pressed: false }),
            ControlMessage::Input(InputEvent::MouseMove { x: 10.5, y: 20.0 }),
            ControlMessage::Enter { x: 0.0, y: 384.0 },
            ControlMessage::Ping(42),
        ];
        for msg in msgs {
            let bytes = msg.encode().unwrap();
            assert_eq!(ControlMessage::decode(&bytes).unwrap(), msg);
        }
    }

    #[test]
    fn input_messages_are_compact() {
        let msg = ControlMessage::Input(InputEvent::Key { key: KeyCode::Space, pressed: true });
        assert!(msg.encode().unwrap().len() <= 4);
    }
}
