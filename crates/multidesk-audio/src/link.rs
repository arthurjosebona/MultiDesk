//! Enlace de áudio bidirecional sobre UDP.
//!
//! Threads:
//!
//! - **audio-tx**: dona dos streams `cpal` (que não são `Send`). Drena o ring
//!   de captura, converte para o formato do fio (48 kHz estéreo), fatia em
//!   quadros de 10 ms, cifra e envia.
//! - **audio-rx**: recebe datagramas, decifra, reordena no jitter buffer,
//!   converte para o formato do dispositivo e alimenta o ring de reprodução.
//! - callbacks do `cpal`: tempo real; apenas copiam amostras de/para os rings.

use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use multidesk_core::audio::{
    open_packet, remix, seal_packet, JitterBuffer, LinearResampler, Playout, CHANNELS, FRAME_SAMPLES,
    MAX_DATAGRAM, SAMPLE_RATE,
};
use multidesk_core::config::DeviceSelector;
use multidesk_core::crypto::{AudioKeys, DatagramCipher};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::device::{backend, resolve_capture, resolve_playback, Resolved};
use crate::AudioError;

/// Intervalo de varredura do ring de captura.
const TX_POLL: Duration = Duration::from_millis(2);
/// Timeout de leitura do socket (permite checar o sinal de parada).
const RX_TIMEOUT: Duration = Duration::from_millis(100);
/// Janela de reordenação do jitter buffer, em quadros (20 ms).
const REORDER_WINDOW: usize = 4;

/// Parâmetros de um enlace de áudio.
#[derive(Debug, Clone)]
pub struct AudioLinkConfig {
    pub capture: DeviceSelector,
    pub playback: DeviceSelector,
    pub target_latency_ms: u32,
}

/// Picos de nível do áudio enviado e recebido, para medidores na interface.
#[derive(Debug, Default)]
pub struct Levels {
    sent: AtomicU32,
    received: AtomicU32,
}

impl Levels {
    fn record(slot: &AtomicU32, samples: &[f32]) {
        let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs())).min(1.0);
        slot.fetch_max(peak.to_bits(), Ordering::Relaxed);
    }

    /// Picos (0.0–1.0) desde a última leitura: (enviado, recebido).
    pub fn take(&self) -> (f32, f32) {
        (
            f32::from_bits(self.sent.swap(0, Ordering::Relaxed)),
            f32::from_bits(self.received.swap(0, Ordering::Relaxed)),
        )
    }
}

/// Enlace de áudio ativo. Parar (ou descartar) encerra todas as threads.
#[derive(Debug)]
pub struct AudioLink {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    levels: Arc<Levels>,
}

impl AudioLink {
    /// Inicia captura, reprodução e transporte com o par `peer`.
    ///
    /// Falhas em apenas uma direção são registradas e a outra continua; o
    /// erro só é devolvido se nenhuma das duas puder ser iniciada.
    pub fn start(
        socket: UdpSocket,
        peer: SocketAddr,
        keys: AudioKeys,
        cfg: AudioLinkConfig,
    ) -> Result<Self, AudioError> {
        let stop = Arc::new(AtomicBool::new(false));
        let levels = Arc::new(Levels::default());
        let (ready_tx, ready_rx) = mpsc::channel();

        let tx_stop = stop.clone();
        let tx_levels = levels.clone();
        let tx_thread = thread::Builder::new().name("multidesk-audio-tx".into()).spawn(move || {
            run_tx_thread(socket, peer, keys, cfg, tx_stop, tx_levels, ready_tx);
        })?;

        let mut link = Self { stop, threads: vec![tx_thread], levels };
        match ready_rx.recv() {
            Ok(Ok(rx_thread)) => {
                link.threads.extend(rx_thread);
                Ok(link)
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err(AudioError::Backend("thread de áudio terminou durante a inicialização".into())),
        }
    }

    /// Medidores de nível deste enlace.
    pub fn levels(&self) -> Arc<Levels> {
        self.levels.clone()
    }

    /// Para o enlace e aguarda as threads.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for AudioLink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

type ReadySender = mpsc::Sender<Result<Option<JoinHandle<()>>, AudioError>>;

/// Formato nativo de um dispositivo.
#[derive(Debug, Clone, Copy)]
struct DeviceFormat {
    rate: u32,
    channels: usize,
}

fn run_tx_thread(
    socket: UdpSocket,
    peer: SocketAddr,
    keys: AudioKeys,
    cfg: AudioLinkConfig,
    stop: Arc<AtomicBool>,
    levels: Arc<Levels>,
    ready: ReadySender,
) {
    // --- Reprodução (áudio recebido do par) ---
    let playback = resolve_playback(&cfg.playback).and_then(|r| {
        let Some(r) = r else { return Ok(None) };
        let fmt = format_of(&r);
        let prime = samples_for_ms(fmt, cfg.target_latency_ms);
        let (producer, consumer) = RingBuffer::<f32>::new(prime * 4);
        let stream = build_playback(&r, consumer, prime)?;
        tracing::info!(device = %r.label, rate = fmt.rate, channels = fmt.channels, "reprodução iniciada");
        Ok(Some((stream, producer, fmt, prime)))
    });
    let mut wanted = 0;

    let rx_thread = match playback {
        Ok(None) => {
            tracing::info!("reprodução do áudio recebido desativada");
            None
        }
        Ok(Some((stream, producer, fmt, prime))) => {
            wanted += 1;
            let socket = match socket.try_clone() {
                Ok(s) => s,
                Err(e) => {
                    let _ = ready.send(Err(e.into()));
                    return;
                }
            };
            let rx_keys = keys.rx.clone();
            let rx_stop = stop.clone();
            let rx_levels = levels.clone();
            let spawned = thread::Builder::new().name("multidesk-audio-rx".into()).spawn(move || {
                run_rx(socket, peer, rx_keys, producer, fmt, prime, rx_stop, &rx_levels);
            });
            match spawned {
                Ok(handle) => Some((stream, handle)),
                Err(e) => {
                    let _ = ready.send(Err(e.into()));
                    return;
                }
            }
        }
        Err(e) => {
            wanted += 1;
            tracing::error!(%e, "reprodução de áudio indisponível");
            None
        }
    };

    // --- Captura (áudio enviado ao par) ---
    let capture = resolve_capture(&cfg.capture).and_then(|r| {
        let Some(r) = r else { return Ok(None) };
        let fmt = format_of(&r);
        // Meio segundo de folga no ring de captura.
        let (producer, consumer) = RingBuffer::<f32>::new(samples_for_ms(fmt, 500));
        let stream = build_capture(&r, producer)?;
        tracing::info!(device = %r.label, rate = fmt.rate, channels = fmt.channels, "captura iniciada");
        Ok(Some((stream, consumer, fmt)))
    });
    let capture = match capture {
        Ok(None) => {
            tracing::info!("envio de áudio desativado");
            None
        }
        Ok(Some(c)) => {
            wanted += 1;
            Some(c)
        }
        Err(e) => {
            wanted += 1;
            tracing::error!(%e, "captura de áudio indisponível");
            None
        }
    };

    // Erro só se alguma direção foi pedida e nenhuma funcionou; com as duas
    // desativadas de propósito o enlace fica ocioso.
    if wanted > 0 && rx_thread.is_none() && capture.is_none() {
        let _ = ready.send(Err(AudioError::Backend("nenhuma direção de áudio pôde ser iniciada".into())));
        return;
    }

    let (_playback_stream, rx_handle) = match rx_thread {
        Some((s, h)) => (Some(s), Some(h)),
        None => (None, None),
    };
    let _ = ready.send(Ok(rx_handle));

    match capture {
        Some((_capture_stream, consumer, fmt)) => {
            run_tx(&socket, peer, &keys.tx, consumer, fmt, &stop, &levels);
        }
        None => {
            while !stop.load(Ordering::Acquire) {
                thread::sleep(RX_TIMEOUT);
            }
        }
    }
    // Os streams são descartados aqui, nesta mesma thread.
}

fn format_of(r: &Resolved) -> DeviceFormat {
    DeviceFormat { rate: r.config.sample_rate().0, channels: usize::from(r.config.channels()) }
}

fn samples_for_ms(fmt: DeviceFormat, ms: u32) -> usize {
    let frames = u64::from(fmt.rate) * u64::from(ms) / 1000;
    usize::try_from(frames).unwrap_or(usize::MAX / 8).max(1) * fmt.channels
}

/// Laço de envio: ring de captura → formato do fio → UDP.
fn run_tx(
    socket: &UdpSocket,
    peer: SocketAddr,
    cipher: &DatagramCipher,
    mut consumer: Consumer<f32>,
    fmt: DeviceFormat,
    stop: &AtomicBool,
    levels: &Levels,
) {
    let mut resampler = LinearResampler::new(fmt.rate, SAMPLE_RATE, CHANNELS);
    let mut raw: Vec<f32> = Vec::new();
    let mut stereo: Vec<f32> = Vec::new();
    let mut wire: Vec<f32> = Vec::new();
    let mut seq: u64 = 0;
    let max_backlog = FRAME_SAMPLES * 20;

    while !stop.load(Ordering::Acquire) {
        let available = consumer.slots();
        if available > 0 {
            if let Ok(chunk) = consumer.read_chunk(available) {
                let (a, b) = chunk.as_slices();
                raw.extend_from_slice(a);
                raw.extend_from_slice(b);
                chunk.commit_all();
            }
        }

        let whole = raw.len() / fmt.channels * fmt.channels;
        if whole > 0 {
            remix(&raw[..whole], fmt.channels, CHANNELS, &mut stereo);
            raw.drain(..whole);
            resampler.process(&stereo, &mut wire);
            stereo.clear();
        }

        // Se a rede travou, descartamos o excesso para não acumular latência.
        if wire.len() > max_backlog {
            let excess = (wire.len() - FRAME_SAMPLES) / FRAME_SAMPLES * FRAME_SAMPLES;
            wire.drain(..excess);
        }

        while wire.len() >= FRAME_SAMPLES {
            Levels::record(&levels.sent, &wire[..FRAME_SAMPLES]);
            match seal_packet(cipher, seq, &wire[..FRAME_SAMPLES]) {
                Ok(packet) => {
                    if let Err(e) = socket.send_to(&packet, peer) {
                        tracing::trace!(%e, "falha ao enviar quadro de áudio");
                    }
                }
                Err(e) => tracing::warn!(%e, "falha ao cifrar quadro de áudio"),
            }
            seq = seq.wrapping_add(1);
            wire.drain(..FRAME_SAMPLES);
        }

        thread::sleep(TX_POLL);
    }
}

/// Laço de recepção: UDP → jitter buffer → formato do dispositivo → ring.
#[allow(clippy::too_many_arguments)]
fn run_rx(
    socket: UdpSocket,
    peer: SocketAddr,
    cipher: DatagramCipher,
    mut producer: Producer<f32>,
    fmt: DeviceFormat,
    prime: usize,
    stop: Arc<AtomicBool>,
    levels: &Levels,
) {
    if let Err(e) = socket.set_read_timeout(Some(RX_TIMEOUT)) {
        tracing::error!(%e, "não foi possível configurar o socket de áudio");
        return;
    }
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let mut jitter = JitterBuffer::new(REORDER_WINDOW);
    let mut resampler = LinearResampler::new(SAMPLE_RATE, fmt.rate, CHANNELS);
    let mut resampled = Vec::new();
    let mut device_frame = Vec::new();
    let capacity = producer.buffer().capacity();
    let max_fill = prime * 3;
    let (mut received, mut lost, mut dropped, mut rejected) = (0u64, 0u64, 0u64, 0u64);

    while !stop.load(Ordering::Acquire) {
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                if from.ip() != peer.ip() {
                    rejected += 1;
                    continue;
                }
                match open_packet(&cipher, &buf[..n]) {
                    Ok((seq, frame)) => {
                        if received == 0 {
                            tracing::info!(%from, "recebendo áudio do par");
                        }
                        received += 1;
                        jitter.push(seq, frame);
                    }
                    Err(e) => {
                        rejected += 1;
                        tracing::debug!(%e, "datagrama de áudio rejeitado");
                        continue;
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            // No Windows, um ICMP "porta inalcançável" de um envio anterior
            // aparece como ConnectionReset na próxima leitura UDP.
            Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
            Err(e) => {
                tracing::warn!(%e, "erro ao receber áudio");
                thread::sleep(RX_TIMEOUT);
                continue;
            }
        }

        while let Some(p) = jitter.pop() {
            let frame = match p {
                Playout::Frame(f) => f,
                Playout::Lost => {
                    lost += 1;
                    continue;
                }
            };
            Levels::record(&levels.received, &frame);
            resampled.clear();
            resampler.process(&frame, &mut resampled);
            device_frame.clear();
            remix(&resampled, CHANNELS, fmt.channels, &mut device_frame);

            let filled = capacity - producer.slots();
            if filled + device_frame.len() > max_fill {
                // Relógios de dispositivos diferentes derivam; descartar um
                // quadro de vez em quando mantém a latência sob controle.
                dropped += 1;
                continue;
            }
            if let Ok(chunk) = producer.write_chunk_uninit(device_frame.len()) {
                chunk.fill_from_iter(device_frame.iter().copied());
            }
        }
    }
    tracing::info!(received, lost, dropped, rejected, "recepção de áudio encerrada");
}

fn build_capture(r: &Resolved, producer: Producer<f32>) -> Result<Stream, AudioError> {
    let config: StreamConfig = r.config.config();
    let stream = match r.config.sample_format() {
        SampleFormat::F32 => capture_stream::<f32>(&r.device, &config, producer),
        SampleFormat::I16 => capture_stream::<i16>(&r.device, &config, producer),
        SampleFormat::U16 => capture_stream::<u16>(&r.device, &config, producer),
        SampleFormat::I32 => capture_stream::<i32>(&r.device, &config, producer),
        other => return Err(AudioError::Unsupported(format!("formato de amostra {other:?}"))),
    }?;
    stream.play().map_err(backend)?;
    Ok(stream)
}

fn capture_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut producer: Producer<f32>,
) -> Result<Stream, AudioError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                // Tempo real: sem alocação nem locks. Em caso de estouro o
                // restante do bloco é descartado.
                let n = data.len().min(producer.slots());
                if let Ok(chunk) = producer.write_chunk_uninit(n) {
                    chunk.fill_from_iter(data[..n].iter().map(|s| s.to_sample::<f32>()));
                }
            },
            |e| tracing::warn!(%e, "erro no stream de captura"),
            None,
        )
        .map_err(backend)
}

fn build_playback(r: &Resolved, consumer: Consumer<f32>, prime: usize) -> Result<Stream, AudioError> {
    let config: StreamConfig = r.config.config();
    let stream = match r.config.sample_format() {
        SampleFormat::F32 => playback_stream::<f32>(&r.device, &config, consumer, prime),
        SampleFormat::I16 => playback_stream::<i16>(&r.device, &config, consumer, prime),
        SampleFormat::U16 => playback_stream::<u16>(&r.device, &config, consumer, prime),
        SampleFormat::I32 => playback_stream::<i32>(&r.device, &config, consumer, prime),
        other => return Err(AudioError::Unsupported(format!("formato de amostra {other:?}"))),
    }?;
    stream.play().map_err(backend)?;
    Ok(stream)
}

fn playback_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut consumer: Consumer<f32>,
    prime: usize,
) -> Result<Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let mut primed = false;
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                // Só começamos a tocar com `prime` amostras acumuladas; em caso
                // de esvaziamento voltamos a acumular (silêncio enquanto isso).
                if !primed && consumer.slots() >= prime {
                    primed = true;
                }
                for s in out.iter_mut() {
                    let v = if primed {
                        consumer.pop().unwrap_or_else(|_| {
                            primed = false;
                            0.0
                        })
                    } else {
                        0.0
                    };
                    *s = T::from_sample(v);
                }
            },
            |e| tracing::warn!(%e, "erro no stream de reprodução"),
            None,
        )
        .map_err(backend)
}
