//! Descoberta automática de hosts na rede local (UDP).
//!
//! O cliente envia um `Probe` em broadcast para a porta de descoberta; cada
//! host em execução responde, em unicast, com um `Announce` contendo nome,
//! identificador e a porta TCP em que está escutando. Assim o usuário não
//! precisa digitar IP nem porta.
//!
//! As mensagens não são secretas (nome e porta), então trafegam em claro;
//! toda a autenticação acontece depois, no handshake TCP.

use serde::{Deserialize, Serialize};

use crate::PROTOCOL_VERSION;

/// Prefixo de todos os datagramas de descoberta.
pub const MAGIC: &[u8; 4] = b"MDSK";

/// Tamanho máximo de um datagrama de descoberta.
pub const MAX_DATAGRAM: usize = 512;

/// Um host anunciado na rede.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub version: u16,
    pub device_id: String,
    pub name: String,
    /// Porta TCP do canal de controle.
    pub port: u16,
}

/// Mensagens de descoberta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiscoveryMessage {
    Probe { version: u16 },
    Announce(HostInfo),
}

impl DiscoveryMessage {
    pub fn probe() -> Self {
        Self::Probe { version: PROTOCOL_VERSION }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        // Serializar estes tipos simples não falha.
        out.extend(postcard::to_stdvec(self).unwrap_or_default());
        out
    }

    /// Decodifica um datagrama; `None` se não for do multidesk.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let body = bytes.strip_prefix(MAGIC.as_slice())?;
        postcard::from_bytes(body).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_foreign_datagrams() {
        let msg = DiscoveryMessage::Announce(HostInfo {
            version: PROTOCOL_VERSION,
            device_id: "abc".into(),
            name: "desktop".into(),
            port: 24800,
        });
        let bytes = msg.encode();
        assert!(bytes.len() < MAX_DATAGRAM);
        assert_eq!(DiscoveryMessage::decode(&bytes), Some(msg));
        assert_eq!(
            DiscoveryMessage::decode(&DiscoveryMessage::probe().encode()),
            Some(DiscoveryMessage::probe())
        );
        assert_eq!(DiscoveryMessage::decode(b"hello"), None);
        assert_eq!(DiscoveryMessage::decode(b"MDSK\xff\xff\xff"), None);
    }
}
