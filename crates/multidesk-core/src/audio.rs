//! Formato de áudio na rede e processamento de sinal independente de dispositivo.
//!
//! Todo áudio trafega como PCM 16 bits, 48 kHz, estéreo, em quadros de 10 ms.
//! Em uma rede local isso custa ~1,5 Mbit/s por direção e elimina a latência
//! algorítmica de um codec com perdas. O byte de codec no pacote deixa espaço
//! para um codec comprimido (ex.: Opus) no futuro sem quebrar o protocolo.
//!
//! Layout de um datagrama:
//!
//! ```text
//! +------+----------------+-----------------------------------------+
//! | 0xA1 | seq (u64, BE)  | ChaCha20-Poly1305( codec u8 | payload ) |
//! +------+----------------+-----------------------------------------+
//! ```
//!
//! Os 9 bytes do cabeçalho são autenticados como dados adicionais (AAD).

use std::collections::BTreeMap;

use crate::crypto::DatagramCipher;
use crate::{Error, Result};

/// Taxa de amostragem do fio.
pub const SAMPLE_RATE: u32 = 48_000;
/// Canais do fio (intercalados).
pub const CHANNELS: usize = 2;
/// Duração de um quadro. Com 5 ms o datagrama (≈ 1 KB de PCM16 estéreo)
/// cabe numa MTU de 1500 bytes: datagramas maiores são fragmentados pelo IP
/// e, no Wi-Fi, a perda de um fragmento descarta o quadro inteiro.
pub const FRAME_MS: u32 = 5;
/// Amostras por canal em um quadro.
pub const FRAME_SAMPLES_PER_CHANNEL: usize = (SAMPLE_RATE * FRAME_MS / 1000) as usize;
/// Amostras intercaladas em um quadro.
pub const FRAME_SAMPLES: usize = FRAME_SAMPLES_PER_CHANNEL * CHANNELS;

const PACKET_KIND_AUDIO: u8 = 0xA1;
const HEADER_LEN: usize = 9;
/// Tamanho máximo aceito para um datagrama de áudio.
pub const MAX_DATAGRAM: usize = 4096;

/// Codecs suportados no fio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Codec {
    Pcm16 = 0,
}

/// Converte amostras `f32` em PCM 16 bits little-endian.
pub fn encode_pcm16(samples: &[f32], out: &mut Vec<u8>) {
    out.reserve(samples.len() * 2);
    for &s in samples {
        // Conversão saturada intencional para PCM de 16 bits.
        #[allow(clippy::cast_possible_truncation)]
        let v = (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
}

/// Converte PCM 16 bits little-endian em amostras `f32`.
pub fn decode_pcm16(bytes: &[u8]) -> Result<Vec<f32>> {
    if bytes.len() % 2 != 0 {
        return Err(Error::Protocol("payload PCM com tamanho ímpar".into()));
    }
    Ok(bytes
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / f32::from(i16::MAX))
        .collect())
}

/// Monta e cifra um datagrama com um quadro de áudio.
pub fn seal_packet(cipher: &DatagramCipher, seq: u64, frame: &[f32]) -> Result<Vec<u8>> {
    let mut header = [0u8; HEADER_LEN];
    header[0] = PACKET_KIND_AUDIO;
    header[1..].copy_from_slice(&seq.to_be_bytes());

    let mut plain = Vec::with_capacity(1 + frame.len() * 2);
    plain.push(Codec::Pcm16 as u8);
    encode_pcm16(frame, &mut plain);

    let ciphertext = cipher.seal(seq, &header, &plain)?;
    let mut packet = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    packet.extend_from_slice(&header);
    packet.extend_from_slice(&ciphertext);
    Ok(packet)
}

/// Valida, decifra e decodifica um datagrama. Retorna `(seq, amostras)`.
pub fn open_packet(cipher: &DatagramCipher, datagram: &[u8]) -> Result<(u64, Vec<f32>)> {
    if datagram.len() < HEADER_LEN || datagram[0] != PACKET_KIND_AUDIO {
        return Err(Error::Protocol("datagrama de áudio inválido".into()));
    }
    let (header, ciphertext) = datagram.split_at(HEADER_LEN);
    let mut seq_bytes = [0u8; 8];
    seq_bytes.copy_from_slice(&header[1..]);
    let seq = u64::from_be_bytes(seq_bytes);

    let plain = cipher.open(seq, header, ciphertext)?;
    match plain.split_first() {
        Some((&c, payload)) if c == Codec::Pcm16 as u8 => Ok((seq, decode_pcm16(payload)?)),
        Some((&c, _)) => Err(Error::Protocol(format!("codec de áudio desconhecido: {c}"))),
        None => Err(Error::Protocol("datagrama de áudio vazio".into())),
    }
}

/// Ajusta o número de canais de um bloco intercalado.
///
/// Para saída mono faz a média; nos demais casos o canal de saída `c` copia o
/// canal de entrada `c % in_ch` (mono → estéreo duplica, 5.1 → estéreo pega
/// frente esquerda/direita).
pub fn remix(input: &[f32], in_ch: usize, out_ch: usize, out: &mut Vec<f32>) {
    assert!(in_ch > 0 && out_ch > 0, "número de canais deve ser positivo");
    if in_ch == out_ch {
        out.extend_from_slice(input);
        return;
    }
    out.reserve(input.len() / in_ch * out_ch);
    for frame in input.chunks_exact(in_ch) {
        if out_ch == 1 {
            #[allow(clippy::cast_precision_loss)]
            out.push(frame.iter().sum::<f32>() / in_ch as f32);
        } else {
            out.extend((0..out_ch).map(|c| frame[c % in_ch]));
        }
    }
}

/// Reamostrador linear incremental para áudio intercalado.
///
/// Mantém o último quadro entre chamadas para interpolar sem descontinuidade
/// nas fronteiras de bloco. Qualidade adequada para voz e monitoramento; um
/// reamostrador polifásico pode substituí-lo sem mudar a interface.
#[derive(Debug, Clone)]
pub struct LinearResampler {
    channels: usize,
    step: f64,
    pos: f64,
    last: Vec<f32>,
    passthrough: bool,
    scratch: Vec<f32>,
}

impl LinearResampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: usize) -> Self {
        assert!(in_rate > 0 && out_rate > 0 && channels > 0);
        Self {
            channels,
            step: f64::from(in_rate) / f64::from(out_rate),
            pos: 0.0,
            last: Vec::new(),
            passthrough: in_rate == out_rate,
            scratch: Vec::new(),
        }
    }

    /// Processa um bloco intercalado e anexa o resultado em `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.passthrough {
            out.extend_from_slice(input);
            return;
        }
        let ch = self.channels;
        self.scratch.clear();
        self.scratch.extend_from_slice(&self.last);
        self.scratch.extend_from_slice(input);
        let frames = self.scratch.len() / ch;
        if frames < 2 {
            self.last.clear();
            self.last.extend_from_slice(&self.scratch[..frames * ch]);
            return;
        }

        #[allow(clippy::cast_precision_loss)]
        let limit = (frames - 1) as f64;
        while self.pos < limit {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let i = self.pos as usize;
            #[allow(clippy::cast_possible_truncation)]
            let t = (self.pos - i as f64) as f32;
            let a = &self.scratch[i * ch..(i + 1) * ch];
            let b = &self.scratch[(i + 1) * ch..(i + 2) * ch];
            out.extend(a.iter().zip(b).map(|(x, y)| x + (y - x) * t));
            self.pos += self.step;
        }
        self.pos -= limit;
        self.last.clear();
        self.last.extend_from_slice(&self.scratch[(frames - 1) * ch..frames * ch]);
    }
}

/// Resultado de [`JitterBuffer::pop`].
#[derive(Debug, Clone, PartialEq)]
pub enum Playout {
    /// Próximo quadro na ordem.
    Frame(Vec<f32>),
    /// Um ou mais quadros foram perdidos e a sequência avançou.
    Lost,
}

/// Buffer de reordenação para pacotes UDP.
///
/// Entrega quadros em ordem de sequência. Se o próximo quadro não chegou e há
/// mais de `window` quadros posteriores esperando, considera-o perdido e
/// avança. Quadros atrasados (anteriores ao já entregue) são descartados.
#[derive(Debug, Clone)]
pub struct JitterBuffer {
    pending: BTreeMap<u64, Vec<f32>>,
    next: Option<u64>,
    window: usize,
    capacity: usize,
}

impl JitterBuffer {
    pub fn new(window: usize) -> Self {
        Self { pending: BTreeMap::new(), next: None, window, capacity: window.max(1) * 8 }
    }

    pub fn push(&mut self, seq: u64, frame: Vec<f32>) {
        if self.next.is_some_and(|n| seq < n) {
            return;
        }
        self.pending.insert(seq, frame);
        while self.pending.len() > self.capacity {
            self.pending.pop_first();
            self.next = self.pending.first_key_value().map(|(k, _)| *k);
        }
    }

    pub fn pop(&mut self) -> Option<Playout> {
        let first = *self.pending.first_key_value()?.0;
        let next = *self.next.get_or_insert(first);
        if let Some(frame) = self.pending.remove(&next) {
            self.next = Some(next + 1);
            return Some(Playout::Frame(frame));
        }
        if self.pending.len() > self.window {
            self.next = Some(first);
            return Some(Playout::Lost);
        }
        None
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{random_nonce, Role, SessionKeys, SharedKey};

    #[test]
    fn frame_constants() {
        assert_eq!(FRAME_SAMPLES_PER_CHANNEL, 240);
        assert_eq!(FRAME_SAMPLES, 480);
    }

    #[test]
    fn a_sealed_frame_fits_in_one_ethernet_mtu() {
        let keys =
            SessionKeys::derive(&SharedKey::generate(), &random_nonce(), &random_nonce(), Role::Client);
        let packet = seal_packet(&keys.audio().tx, u64::MAX, &[0.0; FRAME_SAMPLES]).unwrap();
        // 1500 de MTU − 20 (IPv4) − 8 (UDP); IPv6 tem 40 de cabeçalho.
        assert!(packet.len() <= 1500 - 40 - 8, "{} bytes", packet.len());
    }

    #[test]
    fn pcm16_roundtrip_is_close() {
        let input = [0.0, 0.5, -0.5, 1.0, -1.0, 2.0];
        let mut bytes = Vec::new();
        encode_pcm16(&input, &mut bytes);
        let out = decode_pcm16(&bytes).unwrap();
        for (a, b) in input.iter().zip(&out) {
            assert!((a.clamp(-1.0, 1.0) - b).abs() < 1e-4);
        }
        assert!(decode_pcm16(&[1, 2, 3]).is_err());
    }

    #[test]
    fn packet_roundtrip_and_tamper_detection() {
        let psk = SharedKey::generate();
        let (cn, sn) = (random_nonce(), random_nonce());
        let tx = SessionKeys::derive(&psk, &cn, &sn, Role::Client).audio().tx;
        let rx = SessionKeys::derive(&psk, &cn, &sn, Role::Server).audio().rx;

        let frame = vec![0.25f32; FRAME_SAMPLES];
        let mut pkt = seal_packet(&tx, 99, &frame).unwrap();
        assert!(pkt.len() < MAX_DATAGRAM);
        let (seq, decoded) = open_packet(&rx, &pkt).unwrap();
        assert_eq!(seq, 99);
        assert_eq!(decoded.len(), FRAME_SAMPLES);

        pkt[3] ^= 0xFF; // altera o número de sequência
        assert!(open_packet(&rx, &pkt).is_err());
        assert!(open_packet(&rx, &[0xA1, 0]).is_err());
    }

    #[test]
    fn remix_variants() {
        let mut out = Vec::new();
        remix(&[0.2, 0.4], 1, 2, &mut out);
        assert_eq!(out, [0.2, 0.2, 0.4, 0.4]);

        out.clear();
        remix(&[0.2, 0.4, 0.6, 0.8], 2, 1, &mut out);
        assert!((out[0] - 0.3).abs() < 1e-6 && (out[1] - 0.7).abs() < 1e-6);

        out.clear();
        remix(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 6, 2, &mut out);
        assert_eq!(out, [1.0, 2.0]);
    }

    #[test]
    fn resampler_passthrough_and_ratio() {
        let mut same = LinearResampler::new(48_000, 48_000, 2);
        let mut out = Vec::new();
        same.process(&[0.1, 0.2, 0.3, 0.4], &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);

        let mut up = LinearResampler::new(44_100, 48_000, 1);
        let mut out = Vec::new();
        for _ in 0..100 {
            up.process(&[0.5f32; 441], &mut out);
        }
        // 1 segundo de áudio a 44,1 kHz deve virar ~48 000 amostras.
        assert!((out.len() as i64 - 48_000).abs() <= 2, "obtido {}", out.len());
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn resampler_downsamples_stereo_interleaved() {
        let mut down = LinearResampler::new(96_000, 48_000, 2);
        let mut out = Vec::new();
        let block: Vec<f32> = (0..200).flat_map(|_| [1.0, -1.0]).collect();
        down.process(&block, &mut out);
        assert!(out.len() % 2 == 0);
        assert!(out.chunks_exact(2).all(|f| f == [1.0, -1.0]));
    }

    #[test]
    fn jitter_buffer_reorders_and_skips_losses() {
        let mut jb = JitterBuffer::new(2);
        jb.push(11, vec![11.0]);
        jb.push(10, vec![10.0]);
        assert_eq!(jb.pop(), Some(Playout::Frame(vec![10.0])));
        assert_eq!(jb.pop(), Some(Playout::Frame(vec![11.0])));
        assert_eq!(jb.pop(), None);

        // 12 se perde; esperamos até a janela estourar.
        jb.push(13, vec![13.0]);
        assert_eq!(jb.pop(), None);
        jb.push(14, vec![14.0]);
        assert_eq!(jb.pop(), None);
        jb.push(15, vec![15.0]);
        assert_eq!(jb.pop(), Some(Playout::Lost));
        assert_eq!(jb.pop(), Some(Playout::Frame(vec![13.0])));

        // Pacote atrasado é descartado.
        jb.push(12, vec![12.0]);
        assert_eq!(jb.pop(), Some(Playout::Frame(vec![14.0])));
        assert_eq!(jb.pop(), Some(Playout::Frame(vec![15.0])));
        assert!(jb.is_empty());
    }
}
