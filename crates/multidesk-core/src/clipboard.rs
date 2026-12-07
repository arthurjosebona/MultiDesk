//! Área de transferência compartilhada: conteúdo, fatiamento e remontagem.
//!
//! O conteúdo é enviado assim que muda em qualquer computador, fatiado em
//! pedaços de [`CHUNK_LEN`] bytes para não segurar os eventos de mouse e
//! teclado que dividem o mesmo canal TCP (quem envia os espaça no tempo).
//! Um conteúdo novo cancela a transferência anterior ainda incompleta.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// Tamanho de cada pedaço enviado.
pub const CHUNK_LEN: usize = 16 * 1024;
/// Maior conteúdo aceito (texto ou imagem PNG), em bytes.
pub const MAX_CONTENT_LEN: usize = 16 * 1024 * 1024;

/// O que está na área de transferência.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClipboardContent {
    Text(String),
    /// Imagem codificada em PNG.
    Image {
        width: u32,
        height: u32,
        png: Vec<u8>,
    },
}

impl ClipboardContent {
    /// Resumo para detectar mudanças e ecos (nunca registre o conteúdo).
    pub fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        match self {
            Self::Text(t) => {
                h.update(b"t");
                h.update(t.as_bytes());
            }
            Self::Image { width, height, png } => {
                h.update(b"i");
                h.update(width.to_le_bytes());
                h.update(height.to_le_bytes());
                h.update(png);
            }
        }
        h.finalize().into()
    }

    /// Descrição curta para logs, sem o conteúdo.
    pub fn describe(&self) -> String {
        match self {
            Self::Text(t) => format!("texto ({} caracteres)", t.chars().count()),
            Self::Image { width, height, png } => {
                format!("imagem {width}×{height} ({} KiB)", png.len().div_ceil(1024))
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(t) => t.is_empty(),
            Self::Image { png, .. } => png.is_empty(),
        }
    }
}

/// SHA-256 de várias partes concatenadas (útil para resumir dados brutos
/// lidos do sistema sem copiá-los).
pub fn digest_parts(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// Um pedaço de um conteúdo em trânsito.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardChunk {
    /// Identifica a transferência (cada conteúdo novo tem outro).
    pub transfer: u64,
    pub index: u32,
    pub count: u32,
    pub data: Vec<u8>,
}

/// Fatia um conteúdo em pedaços prontos para envio.
pub fn split(content: &ClipboardContent, transfer: u64) -> Result<Vec<ClipboardChunk>> {
    let bytes = postcard::to_stdvec(content)?;
    if bytes.len() > MAX_CONTENT_LEN {
        return Err(Error::Protocol(format!(
            "conteúdo da área de transferência grande demais ({} MiB)",
            bytes.len() / (1024 * 1024)
        )));
    }
    let count = bytes.len().div_ceil(CHUNK_LEN).max(1);
    let count32 = u32::try_from(count).map_err(|_| Error::Protocol("pedaços demais".into()))?;
    Ok((0..count)
        .map(|i| ClipboardChunk {
            transfer,
            index: i as u32,
            count: count32,
            data: bytes[i * CHUNK_LEN..((i + 1) * CHUNK_LEN).min(bytes.len())].to_vec(),
        })
        .collect())
}

/// Fila de envio: um conteúdo por vez, entregue pedaço a pedaço.
#[derive(Debug, Default)]
pub struct Outgoing {
    pending: std::collections::VecDeque<ClipboardChunk>,
    next_transfer: u64,
}

impl Outgoing {
    /// Troca o que estiver na fila por `content` (o anterior fica obsoleto).
    pub fn replace(&mut self, content: &ClipboardContent) -> Result<()> {
        self.next_transfer = self.next_transfer.wrapping_add(1);
        let chunks = split(content, self.next_transfer)?;
        self.pending = chunks.into();
        Ok(())
    }

    /// Próximo pedaço a enviar.
    pub fn next_chunk(&mut self) -> Option<ClipboardChunk> {
        self.pending.pop_front()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// Remonta conteúdos recebidos em pedaços.
#[derive(Debug, Default)]
pub struct Assembler {
    transfer: Option<u64>,
    expected: u32,
    buf: Vec<u8>,
}

impl Assembler {
    /// Acrescenta um pedaço. Retorna o conteúdo quando o último chega.
    ///
    /// Pedaços de uma transferência nova descartam a anterior; pedaços fora
    /// de ordem (impossíveis sobre TCP) também a descartam.
    pub fn push(&mut self, chunk: ClipboardChunk) -> Result<Option<ClipboardContent>> {
        if chunk.index == 0 {
            self.transfer = Some(chunk.transfer);
            self.expected = 0;
            self.buf.clear();
        }
        if self.transfer != Some(chunk.transfer) || chunk.index != self.expected || chunk.count == 0 {
            self.transfer = None;
            self.buf.clear();
            return Ok(None);
        }
        if self.buf.len() + chunk.data.len() > MAX_CONTENT_LEN {
            self.transfer = None;
            self.buf.clear();
            return Err(Error::Protocol("conteúdo da área de transferência grande demais".into()));
        }
        self.buf.extend_from_slice(&chunk.data);
        self.expected += 1;
        if self.expected < chunk.count {
            return Ok(None);
        }
        self.transfer = None;
        let bytes = std::mem::take(&mut self.buf);
        Ok(Some(postcard::from_bytes(&bytes)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_text_travels_in_one_chunk() {
        let content = ClipboardContent::Text("olá".into());
        let chunks = split(&content, 7).unwrap();
        assert_eq!(chunks.len(), 1);
        let mut asm = Assembler::default();
        assert_eq!(asm.push(chunks[0].clone()).unwrap(), Some(content));
    }

    #[test]
    fn large_image_is_split_and_reassembled() {
        let png: Vec<u8> = (0..(CHUNK_LEN * 3 + 10)).map(|i| (i % 251) as u8).collect();
        let content = ClipboardContent::Image { width: 10, height: 20, png };
        let chunks = split(&content, 1).unwrap();
        assert_eq!(chunks.len(), 4);
        assert!(chunks.iter().all(|c| c.data.len() <= CHUNK_LEN));
        let mut asm = Assembler::default();
        let mut out = None;
        for c in chunks {
            out = asm.push(c).unwrap();
        }
        assert_eq!(out, Some(content));
    }

    #[test]
    fn a_new_transfer_cancels_the_unfinished_one() {
        let big = ClipboardContent::Text("x".repeat(CHUNK_LEN * 2));
        let small = ClipboardContent::Text("novo".into());
        let old = split(&big, 1).unwrap();
        let new = split(&small, 2).unwrap();
        let mut asm = Assembler::default();
        assert_eq!(asm.push(old[0].clone()).unwrap(), None);
        assert_eq!(asm.push(new[0].clone()).unwrap(), Some(small));
        // O resto da transferência antiga é ignorado.
        assert_eq!(asm.push(old[1].clone()).unwrap(), None);
    }

    #[test]
    fn outgoing_replaces_an_unfinished_transfer() {
        let mut out = Outgoing::default();
        out.replace(&ClipboardContent::Text("x".repeat(CHUNK_LEN * 3))).unwrap();
        let first = out.next_chunk().unwrap();
        out.replace(&ClipboardContent::Text("y".into())).unwrap();
        let next = out.next_chunk().unwrap();
        assert_ne!(first.transfer, next.transfer);
        assert_eq!((next.index, next.count), (0, 1));
        assert!(out.is_empty());
    }

    #[test]
    fn digest_distinguishes_kind_and_content() {
        let a = ClipboardContent::Text("a".into());
        let b = ClipboardContent::Text("b".into());
        assert_ne!(a.digest(), b.digest());
        assert_eq!(a.digest(), ClipboardContent::Text("a".into()).digest());
        assert!(!a.describe().contains('a') || a.describe().starts_with("texto"));
    }
}
