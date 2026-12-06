//! Criptografia do multidesk.
//!
//! Modelo: chave pré-compartilhada (PSK) de 256 bits gerada por
//! `multidesk init` e copiada para cada computador. Em cada conexão os dois
//! lados trocam nonces aleatórios e derivam, via HKDF-SHA256, quatro chaves
//! independentes (controle e áudio, uma por direção). Todo tráfego é
//! protegido com ChaCha20-Poly1305.
//!
//! - Autenticação mútua: só quem conhece a PSK produz quadros que decifram.
//! - Sigilo: teclas digitadas (inclusive senhas) nunca trafegam em claro.
//! - Anti-replay: nonces novos a cada sessão e contadores monotônicos.

use std::fmt;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use rand::RngCore;
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::protocol::NONCE_LEN;
use crate::{Error, Result};

/// Tamanho da chave em bytes.
pub const KEY_LEN: usize = 32;

/// Sobrecarga do tag de autenticação Poly1305.
pub const TAG_LEN: usize = 16;

/// Chave simétrica de 256 bits (chave de pareamento ou resultado do PAKE).
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SharedKey([u8; KEY_LEN]);

impl SharedKey {
    /// Gera uma chave nova a partir do gerador do sistema operacional.
    pub fn generate() -> Self {
        let mut key = [0u8; KEY_LEN];
        rand::rngs::OsRng.fill_bytes(&mut key);
        Self(key)
    }

    /// Lê a chave no formato hexadecimal (64 caracteres).
    pub fn from_hex(s: &str) -> Result<Self> {
        let bytes =
            hex::decode(s.trim()).map_err(|_| Error::Config("a chave deve ser hexadecimal".into()))?;
        let key: [u8; KEY_LEN] = bytes.try_into().map_err(|_| {
            Error::Config(format!("a chave deve ter {} caracteres hexadecimais", KEY_LEN * 2))
        })?;
        Ok(Self(key))
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// Cria a chave a partir de bytes já gerados (ex.: saída do PAKE).
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(bytes)
    }
}

impl fmt::Debug for SharedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedKey(<redacted>)")
    }
}

/// Gera um nonce de handshake aleatório.
pub fn random_nonce() -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    rand::rngs::OsRng.fill_bytes(&mut n);
    n
}

/// Papel do lado local na sessão; define qual chave é de envio ou recepção.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}

/// Chaves derivadas para uma sessão.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SessionKeys {
    control_tx: [u8; KEY_LEN],
    control_rx: [u8; KEY_LEN],
    audio_tx: [u8; KEY_LEN],
    audio_rx: [u8; KEY_LEN],
}

impl fmt::Debug for SessionKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionKeys(<redacted>)")
    }
}

impl SessionKeys {
    /// Deriva as chaves de sessão a partir da PSK e dos nonces de handshake.
    pub fn derive(
        psk: &SharedKey,
        client_nonce: &[u8; NONCE_LEN],
        server_nonce: &[u8; NONCE_LEN],
        role: Role,
    ) -> Self {
        let mut salt = [0u8; NONCE_LEN * 2];
        salt[..NONCE_LEN].copy_from_slice(client_nonce);
        salt[NONCE_LEN..].copy_from_slice(server_nonce);
        let hk = Hkdf::<Sha256>::new(Some(&salt), &psk.0);

        let expand = |label: &str| {
            let mut out = [0u8; KEY_LEN];
            hk.expand(label.as_bytes(), &mut out).expect("32 bytes é um tamanho válido para HKDF-SHA256");
            out
        };

        let c2s_control = expand("multidesk/v1/control/c2s");
        let s2c_control = expand("multidesk/v1/control/s2c");
        let c2s_audio = expand("multidesk/v1/audio/c2s");
        let s2c_audio = expand("multidesk/v1/audio/s2c");

        match role {
            Role::Client => Self {
                control_tx: c2s_control,
                control_rx: s2c_control,
                audio_tx: c2s_audio,
                audio_rx: s2c_audio,
            },
            Role::Server => Self {
                control_tx: s2c_control,
                control_rx: c2s_control,
                audio_tx: s2c_audio,
                audio_rx: c2s_audio,
            },
        }
    }

    /// Cifradores de fluxo para o canal de controle (envio, recepção).
    pub fn control(&self) -> (StreamSealer, StreamOpener) {
        (
            StreamSealer { cipher: cipher(&self.control_tx), counter: 0 },
            StreamOpener { cipher: cipher(&self.control_rx), counter: 0 },
        )
    }

    /// Cifradores de datagrama para o canal de áudio.
    pub fn audio(&self) -> AudioKeys {
        AudioKeys {
            tx: DatagramCipher { cipher: cipher(&self.audio_tx) },
            rx: DatagramCipher { cipher: cipher(&self.audio_rx) },
        }
    }
}

fn cipher(key: &[u8; KEY_LEN]) -> ChaCha20Poly1305 {
    ChaCha20Poly1305::new(Key::from_slice(key))
}

fn nonce_for(counter: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&counter.to_le_bytes());
    *Nonce::from_slice(&n)
}

/// Cifra quadros de um fluxo ordenado (TCP) com contador implícito.
pub struct StreamSealer {
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl StreamSealer {
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let nonce = nonce_for(self.counter);
        self.counter = self.counter.checked_add(1).ok_or(Error::Crypto)?;
        self.cipher.encrypt(&nonce, plaintext).map_err(|_| Error::Crypto)
    }
}

impl fmt::Debug for StreamSealer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamSealer").field("counter", &self.counter).finish_non_exhaustive()
    }
}

/// Decifra quadros de um fluxo ordenado; rejeita reordenação e replay.
pub struct StreamOpener {
    cipher: ChaCha20Poly1305,
    counter: u64,
}

impl StreamOpener {
    pub fn open(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>> {
        let nonce = nonce_for(self.counter);
        let plain = self.cipher.decrypt(&nonce, ciphertext).map_err(|_| Error::Crypto)?;
        self.counter = self.counter.checked_add(1).ok_or(Error::Crypto)?;
        Ok(plain)
    }
}

impl fmt::Debug for StreamOpener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamOpener").field("counter", &self.counter).finish_non_exhaustive()
    }
}

/// Cifra/decifra datagramas com número de sequência explícito.
#[derive(Clone)]
pub struct DatagramCipher {
    cipher: ChaCha20Poly1305,
}

impl DatagramCipher {
    pub fn seal(&self, seq: u64, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
        self.cipher.encrypt(&nonce_for(seq), Payload { msg: plaintext, aad }).map_err(|_| Error::Crypto)
    }

    pub fn open(&self, seq: u64, aad: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>> {
        self.cipher.decrypt(&nonce_for(seq), Payload { msg: ciphertext, aad }).map_err(|_| Error::Crypto)
    }
}

impl fmt::Debug for DatagramCipher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DatagramCipher(<redacted>)")
    }
}

/// Par de cifradores do canal de áudio.
#[derive(Debug, Clone)]
pub struct AudioKeys {
    pub tx: DatagramCipher,
    pub rx: DatagramCipher,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (SessionKeys, SessionKeys) {
        let psk = SharedKey::generate();
        let (cn, sn) = (random_nonce(), random_nonce());
        (SessionKeys::derive(&psk, &cn, &sn, Role::Client), SessionKeys::derive(&psk, &cn, &sn, Role::Server))
    }

    #[test]
    fn hex_roundtrip_and_validation() {
        let k = SharedKey::generate();
        let parsed = SharedKey::from_hex(&k.to_hex()).unwrap();
        assert_eq!(parsed.to_hex(), k.to_hex());
        assert!(SharedKey::from_hex("abcd").is_err());
        assert!(SharedKey::from_hex("zz").is_err());
        assert_eq!(format!("{k:?}"), "SharedKey(<redacted>)");
    }

    #[test]
    fn control_stream_roundtrip_in_both_directions() {
        let (client, server) = pair();
        let (mut c_tx, mut c_rx) = client.control();
        let (mut s_tx, mut s_rx) = server.control();

        for i in 0..3u8 {
            let ct = c_tx.seal(&[i; 10]).unwrap();
            assert_eq!(s_rx.open(&ct).unwrap(), vec![i; 10]);
            let ct = s_tx.seal(b"pong").unwrap();
            assert_eq!(c_rx.open(&ct).unwrap(), b"pong");
        }
    }

    #[test]
    fn tampering_and_replay_are_rejected() {
        let (client, server) = pair();
        let (mut tx, _) = client.control();
        let (_, mut rx) = server.control();

        let first = tx.seal(b"senha").unwrap();
        let mut tampered = first.clone();
        tampered[0] ^= 1;
        assert!(rx.open(&tampered).is_err());
        assert!(rx.open(&first).is_ok());
        // Replay do mesmo quadro falha: o contador já avançou.
        assert!(rx.open(&first).is_err());
    }

    #[test]
    fn wrong_psk_cannot_decrypt() {
        let (cn, sn) = (random_nonce(), random_nonce());
        let a = SessionKeys::derive(&SharedKey::generate(), &cn, &sn, Role::Client);
        let b = SessionKeys::derive(&SharedKey::generate(), &cn, &sn, Role::Server);
        let ct = a.control().0.seal(b"oi").unwrap();
        assert!(b.control().1.open(&ct).is_err());
    }

    #[test]
    fn datagrams_bind_sequence_and_header() {
        let (client, server) = pair();
        let tx = client.audio().tx;
        let rx = server.audio().rx;
        let ct = tx.seal(7, b"hdr", b"pcm").unwrap();
        assert_eq!(ct.len(), 3 + TAG_LEN);
        assert_eq!(rx.open(7, b"hdr", &ct).unwrap(), b"pcm");
        assert!(rx.open(8, b"hdr", &ct).is_err());
        assert!(rx.open(7, b"HDR", &ct).is_err());
    }
}
