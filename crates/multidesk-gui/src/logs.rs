//! Captura de logs do `tracing` para exibição na interface.
//!
//! Uma camada (`Layer`) guarda os eventos mais recentes em um buffer circular
//! compartilhado; a tela de logs lê esse buffer a cada quadro. O nível de
//! captura pode ser trocado em tempo de execução via [`LogControl`].

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Arc;

use parking_lot::Mutex;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{reload, EnvFilter, Layer, Registry};

/// Quantidade máxima de linhas mantidas em memória.
const CAPACITY: usize = 5_000;

/// Uma linha de log.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub time: String,
    pub level: Level,
    pub target: String,
    pub message: String,
}

impl LogEntry {
    /// Representação em texto puro (para copiar/salvar).
    pub fn to_line(&self) -> String {
        format!("{} {:>5} {}: {}", self.time, self.level, self.target, self.message)
    }
}

/// Buffer compartilhado de logs.
#[derive(Debug, Clone, Default)]
pub struct LogBuffer {
    inner: Arc<Mutex<LogStore>>,
}

#[derive(Debug, Default)]
struct LogStore {
    entries: VecDeque<LogEntry>,
    /// Incrementa a cada linha nova; permite detectar mudanças barato.
    generation: u64,
}

impl LogBuffer {
    fn push(&self, entry: LogEntry) {
        let mut store = self.inner.lock();
        if store.entries.len() == CAPACITY {
            store.entries.pop_front();
        }
        store.entries.push_back(entry);
        store.generation += 1;
    }

    /// Copia as linhas que passam no filtro.
    pub fn snapshot(&self, min_level: Level, search: &str) -> Vec<LogEntry> {
        let search = search.to_lowercase();
        self.inner
            .lock()
            .entries
            .iter()
            // Em `tracing`, níveis mais graves são "menores" (ERROR < WARN).
            .filter(|e| e.level <= min_level)
            .filter(|e| {
                search.is_empty()
                    || e.message.to_lowercase().contains(&search)
                    || e.target.to_lowercase().contains(&search)
            })
            .cloned()
            .collect()
    }

    pub fn generation(&self) -> u64 {
        self.inner.lock().generation
    }

    pub fn len(&self) -> usize {
        self.inner.lock().entries.len()
    }

    pub fn clear(&self) {
        let mut store = self.inner.lock();
        store.entries.clear();
        store.generation += 1;
    }
}

/// Camada do `tracing` que grava no [`LogBuffer`].
struct BufferLayer {
    buffer: LogBuffer,
}

impl<S: Subscriber> Layer<S> for BufferLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = MessageVisitor::default();
        event.record(&mut visitor);
        let meta = event.metadata();
        self.buffer.push(LogEntry {
            time: chrono::Local::now().format("%H:%M:%S%.3f").to_string(),
            level: *meta.level(),
            target: meta.target().trim_start_matches("multidesk_").to_string(),
            message: visitor.finish(),
        });
    }
}

#[derive(Default)]
struct MessageVisitor {
    message: String,
    fields: String,
}

impl Visit for MessageVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.fields, " {}={}", field.name(), value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={:?}", field.name(), value);
        }
    }
}

impl MessageVisitor {
    fn finish(self) -> String {
        if self.fields.is_empty() {
            self.message
        } else {
            format!("{}  ·{}", self.message, self.fields)
        }
    }
}

/// Nível de captura selecionável na interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureLevel {
    Info,
    Debug,
    Trace,
}

impl CaptureLevel {
    pub const ALL: [CaptureLevel; 3] = [CaptureLevel::Info, CaptureLevel::Debug, CaptureLevel::Trace];

    pub fn label(self) -> &'static str {
        match self {
            CaptureLevel::Info => "Normal (info)",
            CaptureLevel::Debug => "Detalhado (debug)",
            CaptureLevel::Trace => "Diagnóstico (trace)",
        }
    }

    fn directive(self) -> &'static str {
        // Só os crates do multidesk descem de nível; dependências ficam em `warn`.
        match self {
            CaptureLevel::Info => "warn,multidesk=info,multidesk_core=info,multidesk_daemon=info,multidesk_client=info,multidesk_audio=info,multidesk_input=info,multidesk_gui=info",
            CaptureLevel::Debug => "warn,multidesk=debug,multidesk_core=debug,multidesk_daemon=debug,multidesk_client=debug,multidesk_audio=debug,multidesk_input=debug,multidesk_gui=debug",
            CaptureLevel::Trace => "info,multidesk=trace,multidesk_core=trace,multidesk_daemon=trace,multidesk_client=trace,multidesk_audio=trace,multidesk_input=trace,multidesk_gui=trace",
        }
    }
}

/// Permite alterar o nível de captura com a aplicação em execução.
pub struct LogControl {
    handle: reload::Handle<EnvFilter, Registry>,
    level: CaptureLevel,
}

impl std::fmt::Debug for LogControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogControl").field("level", &self.level).finish_non_exhaustive()
    }
}

impl LogControl {
    pub fn level(&self) -> CaptureLevel {
        self.level
    }

    pub fn set_level(&mut self, level: CaptureLevel) {
        if level != self.level && self.handle.modify(|f| *f = EnvFilter::new(level.directive())).is_ok() {
            self.level = level;
            tracing::info!(nível = level.label(), "nível de log alterado");
        }
    }
}

/// Instala o subscriber global: buffer da interface + saída padrão.
pub fn init() -> (LogBuffer, LogControl) {
    let buffer = LogBuffer::default();
    let initial = CaptureLevel::Info;
    let filter = std::env::var("RUST_LOG")
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(initial.directive()));
    let (filter, handle) = reload::Layer::new(filter);

    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .with(BufferLayer { buffer: buffer.clone() })
        .init();

    (buffer, LogControl { handle, level: initial })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(level: Level, message: &str) -> LogEntry {
        LogEntry { time: "00:00:00.000".into(), level, target: "core".into(), message: message.into() }
    }

    #[test]
    fn buffer_filters_by_level_and_text() {
        let buf = LogBuffer::default();
        buf.push(entry(Level::INFO, "cliente conectado"));
        buf.push(entry(Level::WARN, "sessão encerrada"));
        buf.push(entry(Level::DEBUG, "foco → cliente"));

        assert_eq!(buf.snapshot(Level::TRACE, "").len(), 3);
        assert_eq!(buf.snapshot(Level::INFO, "").len(), 2);
        assert_eq!(buf.snapshot(Level::WARN, "").len(), 1);
        assert_eq!(buf.snapshot(Level::TRACE, "CLIENTE").len(), 2);
        let generation = buf.generation();
        buf.clear();
        assert_eq!(buf.len(), 0);
        assert!(buf.generation() > generation);
    }

    #[test]
    fn buffer_is_bounded() {
        let buf = LogBuffer::default();
        for i in 0..CAPACITY + 10 {
            buf.push(entry(Level::INFO, &i.to_string()));
        }
        assert_eq!(buf.len(), CAPACITY);
        assert_eq!(buf.snapshot(Level::TRACE, "")[0].message, "10");
    }
}
