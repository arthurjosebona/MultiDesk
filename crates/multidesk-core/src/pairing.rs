//! Pareamento por código numérico de 6 dígitos.
//!
//! O host exibe um código; o usuário o digita no cliente. O código nunca
//! trafega pela rede: os dois lados executam um PAKE (SPAKE2 sobre
//! Ed25519) usando o código como senha e só chegam à mesma chave se o código
//! digitado estiver certo. Quem observa a rede não consegue testar códigos
//! offline; um atacante ativo tem um palpite por tentativa, e o host troca o
//! código após [`MAX_FAILURES`] erros.
//!
//! Depois do pareamento o host entrega ao cliente uma chave de longo prazo
//! aleatória (256 bits), gravada nos dois lados. As conexões seguintes usam
//! essa chave, sem código.

use rand::{Rng, RngCore};
use spake2::{Ed25519Group, Identity, Password, Spake2};

use crate::crypto::SharedKey;
use crate::{Error, Result};

/// Quantidade de dígitos do código de pareamento.
pub const CODE_LEN: usize = 6;

/// Tentativas erradas aceitas antes de o host trocar o código.
pub const MAX_FAILURES: u32 = 3;

/// Tamanho, em bytes, do identificador de dispositivo.
pub const DEVICE_ID_LEN: usize = 16;

const ID_CLIENT: &[u8] = b"multidesk/v2/pair/client";
const ID_SERVER: &[u8] = b"multidesk/v2/pair/server";

/// Gera um identificador de dispositivo aleatório (hexadecimal).
pub fn new_device_id() -> String {
    let mut id = [0u8; DEVICE_ID_LEN];
    rand::rngs::OsRng.fill_bytes(&mut id);
    hex::encode(id)
}

/// Gera um código de pareamento uniforme entre `000000` e `999999`.
pub fn generate_code() -> String {
    format!("{:06}", rand::rngs::OsRng.gen_range(0..1_000_000u32))
}

/// Normaliza o que o usuário digitou (`"123 456"`, `"123-456"`).
///
/// Retorna `None` se não sobrarem exatamente 6 dígitos.
pub fn normalize_code(input: &str) -> Option<String> {
    let digits: String = input.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (digits.len() == CODE_LEN && digits.chars().all(|c| c.is_ascii_digit())).then_some(digits)
}

/// Formata o código para exibição: `"123 456"`.
pub fn display_code(code: &str) -> String {
    if code.len() == CODE_LEN {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_string()
    }
}

/// Lado da troca PAKE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PakeSide {
    Client,
    Server,
}

/// Troca PAKE em andamento.
pub struct Pake(Spake2<Ed25519Group>);

impl std::fmt::Debug for Pake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pake(<redacted>)")
    }
}

impl Pake {
    /// Inicia a troca; retorna o estado e a mensagem a enviar ao outro lado.
    pub fn start(side: PakeSide, code: &str) -> (Self, Vec<u8>) {
        let password = Password::new(code.as_bytes());
        let (a, b) = (Identity::new(ID_CLIENT), Identity::new(ID_SERVER));
        let (state, msg) = match side {
            PakeSide::Client => Spake2::<Ed25519Group>::start_a(&password, &a, &b),
            PakeSide::Server => Spake2::<Ed25519Group>::start_b(&password, &a, &b),
        };
        (Self(state), msg)
    }

    /// Conclui a troca com a mensagem do outro lado.
    ///
    /// Um código errado **não** gera erro aqui: os lados apenas obtêm chaves
    /// diferentes, e a primeira mensagem cifrada falha ao ser aberta.
    pub fn finish(self, peer_msg: &[u8]) -> Result<SharedKey> {
        let key = self.0.finish(peer_msg).map_err(|_| Error::Protocol("mensagem PAKE inválida".into()))?;
        let key: [u8; 32] =
            key.try_into().map_err(|_| Error::Protocol("chave PAKE com tamanho inesperado".into()))?;
        Ok(SharedKey::from_bytes(key))
    }
}

/// Código de pareamento ativo no host, com contagem de erros.
#[derive(Debug, Clone)]
pub struct PairingCode {
    code: String,
    failures: u32,
}

impl Default for PairingCode {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingCode {
    pub fn new() -> Self {
        Self { code: generate_code(), failures: 0 }
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    /// Troca o código (após um pareamento ou a pedido do usuário).
    pub fn rotate(&mut self) {
        *self = Self::new();
    }

    /// Registra uma tentativa errada. Retorna `true` se o código foi trocado.
    pub fn record_failure(&mut self) -> bool {
        self.failures += 1;
        if self.failures >= MAX_FAILURES {
            self.rotate();
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_have_six_digits() {
        for _ in 0..200 {
            let c = generate_code();
            assert_eq!(c.len(), 6);
            assert!(c.chars().all(|c| c.is_ascii_digit()));
        }
        assert_eq!(display_code("012345"), "012 345");
    }

    #[test]
    fn normalizes_user_input() {
        assert_eq!(normalize_code(" 123 456 ").as_deref(), Some("123456"));
        assert_eq!(normalize_code("123-456").as_deref(), Some("123456"));
        assert_eq!(normalize_code("12345"), None);
        assert_eq!(normalize_code("12a456"), None);
    }

    #[test]
    fn same_code_gives_same_key() {
        let (c, cm) = Pake::start(PakeSide::Client, "482915");
        let (s, sm) = Pake::start(PakeSide::Server, "482915");
        let kc = c.finish(&sm).unwrap();
        let ks = s.finish(&cm).unwrap();
        assert_eq!(kc.to_hex(), ks.to_hex());
    }

    #[test]
    fn wrong_code_gives_different_keys() {
        let (c, cm) = Pake::start(PakeSide::Client, "482915");
        let (s, sm) = Pake::start(PakeSide::Server, "482916");
        assert_ne!(c.finish(&sm).unwrap().to_hex(), s.finish(&cm).unwrap().to_hex());
    }

    #[test]
    fn code_rotates_after_max_failures() {
        let mut p = PairingCode::new();
        let first = p.code().to_string();
        assert!(!p.record_failure());
        assert!(!p.record_failure());
        assert!(p.record_failure());
        // Extremamente improvável repetir; se repetir, o contador zerou.
        assert!(p.code() != first || p.failures == 0);
    }
}
