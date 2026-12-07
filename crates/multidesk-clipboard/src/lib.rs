//! # multidesk-clipboard
//!
//! Observa a área de transferência do sistema e aplica conteúdos vindos do
//! outro computador. Tudo roda em uma thread própria (`multidesk-clipboard`),
//! dona do objeto `arboard::Clipboard`:
//!
//! - mudanças locais (texto ou imagem) saem por um canal tokio;
//! - conteúdos remotos entram por [`ClipboardHandle::set`] e não voltam como
//!   "mudança local" (evita eco infinito entre os computadores).
//!
//! No Windows a detecção usa o número de sequência da área de transferência
//! (barato, sem abrir o conteúdo); nos demais sistemas o conteúdo é lido a
//! cada [`POLL`] e comparado por resumo.

use std::borrow::Cow;
use std::sync::mpsc as std_mpsc;
use std::thread;
use std::time::Duration;

use multidesk_core::clipboard::{ClipboardContent, MAX_CONTENT_LEN};
use sha2_lite::digest_raw;
use thiserror::Error;
use tokio::sync::mpsc;

/// Intervalo de verificação de mudanças.
pub const POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Error)]
pub enum ClipboardError {
    #[error("área de transferência indisponível: {0}")]
    Unavailable(String),
    #[error("imagem inválida: {0}")]
    Image(String),
}

/// Aplica conteúdos remotos na área de transferência local.
#[derive(Debug, Clone)]
pub struct ClipboardHandle {
    tx: std_mpsc::Sender<ClipboardContent>,
}

impl ClipboardHandle {
    /// Coloca `content` na área de transferência deste computador.
    pub fn set(&self, content: ClipboardContent) {
        let _ = self.tx.send(content);
    }
}

/// Inicia a observação. As mudanças locais chegam pelo receptor devolvido;
/// a thread termina quando o [`ClipboardHandle`] (e seus clones) é descartado.
pub fn spawn() -> Result<(ClipboardHandle, mpsc::UnboundedReceiver<ClipboardContent>), ClipboardError> {
    let (set_tx, set_rx) = std_mpsc::channel::<ClipboardContent>();
    let (changed_tx, changed_rx) = mpsc::unbounded_channel();
    let (ready_tx, ready_rx) = std_mpsc::channel();
    thread::Builder::new()
        .name("multidesk-clipboard".into())
        .spawn(move || match arboard::Clipboard::new() {
            Ok(clipboard) => {
                let _ = ready_tx.send(Ok(()));
                run(clipboard, &set_rx, &changed_tx);
            }
            Err(e) => {
                let _ = ready_tx.send(Err(ClipboardError::Unavailable(e.to_string())));
            }
        })
        .map_err(|e| ClipboardError::Unavailable(e.to_string()))?;
    ready_rx.recv().map_err(|_| ClipboardError::Unavailable("thread encerrada".into()))??;
    Ok((ClipboardHandle { tx: set_tx }, changed_rx))
}

fn run(
    mut clipboard: arboard::Clipboard,
    set_rx: &std_mpsc::Receiver<ClipboardContent>,
    changed: &mpsc::UnboundedSender<ClipboardContent>,
) {
    let mut watcher = ChangeWatcher::new();
    // O que já estava copiado antes de conectar não é enviado.
    let mut last = read_raw(&mut clipboard).map(|r| r.digest());
    loop {
        match set_rx.recv_timeout(POLL) {
            Ok(content) => {
                // Só o mais recente importa se vários chegaram juntos.
                let content = set_rx.try_iter().last().unwrap_or(content);
                match write(&mut clipboard, &content) {
                    Ok(raw_digest) => {
                        last = Some(raw_digest);
                        tracing::debug!(conteudo = %content.describe(), "área de transferência atualizada");
                    }
                    Err(e) => tracing::warn!(%e, "não foi possível atualizar a área de transferência"),
                }
                watcher.mark_seen();
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                if !watcher.changed() {
                    continue;
                }
                let Some(raw) = read_raw(&mut clipboard) else { continue };
                let digest = raw.digest();
                if last == Some(digest) {
                    continue;
                }
                last = Some(digest);
                match raw.into_content() {
                    Ok(Some(content)) => {
                        tracing::debug!(conteudo = %content.describe(), "área de transferência mudou");
                        if changed.send(content).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tracing::debug!(%e, "conteúdo da área de transferência ignorado"),
                }
            }
            Err(std_mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Detecta mudanças sem abrir o conteúdo quando o sistema permite.
struct ChangeWatcher {
    #[cfg(windows)]
    seq: Option<u32>,
}

impl ChangeWatcher {
    fn new() -> Self {
        let mut w = Self {
            #[cfg(windows)]
            seq: None,
        };
        w.mark_seen();
        w
    }

    /// Considera o estado atual como já visto (após ler ou escrever).
    fn mark_seen(&mut self) {
        #[cfg(windows)]
        {
            self.seq = clipboard_win::raw::seq_num().map(|n| n.get());
        }
    }

    fn changed(&mut self) -> bool {
        #[cfg(windows)]
        {
            let now = clipboard_win::raw::seq_num().map(|n| n.get());
            if now == self.seq {
                return false;
            }
            self.seq = now;
            true
        }
        #[cfg(not(windows))]
        {
            true
        }
    }
}

/// Conteúdo lido do sistema, ainda sem codificar.
enum Raw {
    Text(String),
    Image { width: usize, height: usize, rgba: Vec<u8> },
}

impl Raw {
    fn digest(&self) -> [u8; 32] {
        match self {
            Raw::Text(t) => digest_raw(b"t", t.as_bytes(), 0, 0),
            Raw::Image { width, height, rgba } => digest_raw(b"i", rgba, *width, *height),
        }
    }

    fn into_content(self) -> Result<Option<ClipboardContent>, ClipboardError> {
        match self {
            Raw::Text(t) if t.is_empty() || t.len() > MAX_CONTENT_LEN => Ok(None),
            Raw::Text(t) => Ok(Some(ClipboardContent::Text(t))),
            Raw::Image { width, height, rgba } => {
                let png = encode_png(width, height, &rgba)?;
                if png.len() > MAX_CONTENT_LEN {
                    return Ok(None);
                }
                let (width, height) = (dim(width)?, dim(height)?);
                Ok(Some(ClipboardContent::Image { width, height, png }))
            }
        }
    }
}

fn dim(v: usize) -> Result<u32, ClipboardError> {
    u32::try_from(v).map_err(|_| ClipboardError::Image("dimensão grande demais".into()))
}

fn read_raw(clipboard: &mut arboard::Clipboard) -> Option<Raw> {
    if let Ok(text) = clipboard.get_text() {
        return Some(Raw::Text(text));
    }
    match clipboard.get_image() {
        Ok(img) => Some(Raw::Image { width: img.width, height: img.height, rgba: img.bytes.into_owned() }),
        Err(_) => None,
    }
}

/// Escreve o conteúdo e devolve o resumo do que o sistema guardou.
fn write(clipboard: &mut arboard::Clipboard, content: &ClipboardContent) -> Result<[u8; 32], ClipboardError> {
    match content {
        ClipboardContent::Text(text) => {
            clipboard.set_text(text.clone()).map_err(|e| ClipboardError::Unavailable(e.to_string()))?;
        }
        ClipboardContent::Image { png, .. } => {
            let (width, height, rgba) = decode_png(png)?;
            clipboard
                .set_image(arboard::ImageData { width, height, bytes: Cow::Owned(rgba) })
                .map_err(|e| ClipboardError::Unavailable(e.to_string()))?;
        }
    }
    // Relê para que a próxima verificação reconheça o próprio conteúdo
    // (o sistema pode converter a imagem ao guardá-la).
    Ok(read_raw(clipboard).map_or([0; 32], |r| r.digest()))
}

fn encode_png(width: usize, height: usize, rgba: &[u8]) -> Result<Vec<u8>, ClipboardError> {
    let err = |e: png::EncodingError| ClipboardError::Image(e.to_string());
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, dim(width)?, dim(height)?);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(err)?;
        writer.write_image_data(rgba).map_err(err)?;
    }
    Ok(out)
}

fn decode_png(data: &[u8]) -> Result<(usize, usize, Vec<u8>), ClipboardError> {
    let err = |e: png::DecodingError| ClipboardError::Image(e.to_string());
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(err)?;
    let size =
        reader.output_buffer_size().ok_or_else(|| ClipboardError::Image("imagem grande demais".into()))?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(err)?;
    buf.truncate(info.buffer_size());
    let (w, h) = (info.width as usize, info.height as usize);
    let rgba = match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgba, png::BitDepth::Eight) => buf,
        (png::ColorType::Rgb, png::BitDepth::Eight) => {
            buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect()
        }
        (png::ColorType::GrayscaleAlpha, png::BitDepth::Eight) => {
            buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()
        }
        (png::ColorType::Grayscale, png::BitDepth::Eight) => {
            buf.iter().flat_map(|&g| [g, g, g, 255]).collect()
        }
        (c, d) => return Err(ClipboardError::Image(format!("formato PNG não suportado: {c:?} {d:?}"))),
    };
    Ok((w, h, rgba))
}

/// Resumo SHA-256 do conteúdo bruto (sem guardar cópia dele).
mod sha2_lite {
    pub fn digest_raw(kind: &[u8], data: &[u8], width: usize, height: usize) -> [u8; 32] {
        multidesk_core::clipboard::digest_parts(&[
            kind,
            &(width as u64).to_le_bytes(),
            &(height as u64).to_le_bytes(),
            data,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_roundtrip_keeps_pixels() {
        let rgba: Vec<u8> = (0..4 * 3 * 2).map(|i| (i * 7) as u8).collect();
        let png = encode_png(3, 2, &rgba).unwrap();
        let (w, h, back) = decode_png(&png).unwrap();
        assert_eq!((w, h), (3, 2));
        assert_eq!(back, rgba);
    }
}
