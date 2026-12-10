//! Acompanhamento do serviço em segundo plano (`multidesk start`).
//!
//! A interface só configura: o host ou o cliente pode rodar sem janela pelo
//! executável `multidesk` (CLI). Uma thread própria consulta o serviço a
//! cada poucos segundos e executa os pedidos da interface (iniciar, parar,
//! início automático), para que a thread da interface nunca espere.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use multidesk_core::service::{self, ServiceStatus};
use parking_lot::Mutex;

/// Intervalo entre consultas ao serviço.
const POLL: Duration = Duration::from_secs(2);

/// Resultado de um pedido, entregue uma vez à interface.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Started,
    Stopped,
    Failed(String),
}

/// Estado visto pela interface.
#[derive(Debug, Clone, Default)]
pub struct BackgroundState {
    /// Serviço em execução, se houver.
    pub status: Option<ServiceStatus>,
    /// Já houve ao menos uma consulta.
    pub checked: bool,
    /// Ação em andamento (texto para a interface).
    pub busy: Option<&'static str>,
    /// Início automático ao entrar na sessão (`None` = desconhecido).
    pub autostart: Option<bool>,
    outcome: Option<Outcome>,
}

enum Job {
    Refresh,
    Start,
    Stop,
    Autostart(bool),
}

/// Ponte com o serviço em segundo plano.
pub struct Background {
    state: Arc<Mutex<BackgroundState>>,
    jobs: mpsc::Sender<Job>,
}

impl std::fmt::Debug for Background {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Background").field("state", &*self.state.lock()).finish()
    }
}

impl Background {
    pub fn new(config_path: PathBuf) -> Self {
        let state = Arc::new(Mutex::new(BackgroundState::default()));
        let (jobs, rx) = mpsc::channel();
        let worker = state.clone();
        let spawned = std::thread::Builder::new()
            .name("mdk-background".into())
            .spawn(move || run_worker(&config_path, &worker, &rx));
        if let Err(e) = spawned {
            tracing::error!(%e, "não foi possível acompanhar o serviço em segundo plano");
            state.lock().checked = true;
        }
        Self { state, jobs }
    }

    pub fn state(&self) -> BackgroundState {
        self.state.lock().clone()
    }

    /// Resultado do último pedido concluído (entregue uma única vez).
    pub fn take_outcome(&self) -> Option<Outcome> {
        self.state.lock().outcome.take()
    }

    pub fn running(&self) -> Option<ServiceStatus> {
        self.state.lock().status
    }

    pub fn start(&self) {
        self.request(Job::Start, "Iniciando em segundo plano…");
    }

    pub fn stop(&self) {
        self.request(Job::Stop, "Parando o serviço em segundo plano…");
    }

    pub fn set_autostart(&self, on: bool) {
        self.request(Job::Autostart(on), "Atualizando o início automático…");
    }

    fn request(&self, job: Job, busy: &'static str) {
        self.state.lock().busy = Some(busy);
        let _ = self.jobs.send(job);
    }
}

fn run_worker(config_path: &Path, state: &Mutex<BackgroundState>, jobs: &mpsc::Receiver<Job>) {
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            tracing::error!(%e, "runtime do acompanhamento do segundo plano");
            state.lock().checked = true;
            return;
        }
    };
    let file = service::service_file(config_path);
    let query = || rt.block_on(service::query(&file));

    state.lock().autostart = autostart_enabled(config_path);
    loop {
        let job = match jobs.recv_timeout(POLL) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Timeout) => Job::Refresh,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let finishes_request = !matches!(job, Job::Refresh);
        let outcome = match job {
            Job::Refresh => None,
            Job::Start => Some(match cli(config_path, &["start", "--quiet"]) {
                Ok(_) => Outcome::Started,
                Err(e) => Outcome::Failed(e),
            }),
            Job::Stop => {
                Some(if rt.block_on(service::stop(&file, Duration::from_secs(8))) || query().is_none() {
                    Outcome::Stopped
                } else {
                    Outcome::Failed("o serviço em segundo plano não respondeu ao pedido de parada".into())
                })
            }
            Job::Autostart(on) => {
                let result = cli(config_path, &["autostart", if on { "on" } else { "off" }]);
                state.lock().autostart = autostart_enabled(config_path);
                result.err().map(Outcome::Failed)
            }
        };
        let status = query();
        let mut s = state.lock();
        s.status = status;
        s.checked = true;
        if finishes_request {
            s.busy = None;
        }
        if outcome.is_some() {
            s.outcome = outcome;
        }
    }
}

/// Comando da CLI sem janela de console.
fn hidden_cli(config_path: &Path, args: &[&str]) -> Option<Command> {
    let mut cmd = Command::new(cli_exe()?);
    cmd.arg("--config").arg(config_path).args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Some(cmd)
}

/// Executável da CLI, ao lado do executável da interface.
pub fn cli_exe() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let exe = dir.join(format!("multidesk{}", std::env::consts::EXE_SUFFIX));
    exe.is_file().then_some(exe)
}

/// Roda `multidesk --config <arquivo> <args>` sem janela e devolve a saída.
fn cli(config_path: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = hidden_cli(config_path, args).ok_or_else(|| {
        format!(
            "executável \"multidesk{}\" não encontrado ao lado da interface",
            std::env::consts::EXE_SUFFIX
        )
    })?;
    // A saída vai para arquivos temporários, não para pipes: no Windows o
    // processo em segundo plano criado por `start` herda os handles de saída
    // e, com um pipe, a leitura só terminaria quando o serviço parasse.
    let base = std::env::temp_dir().join(format!("multidesk-gui-{}-{}", std::process::id(), args.join("-")));
    let (out_path, err_path) = (base.with_extension("out"), base.with_extension("err"));
    let open = |p: &Path| std::fs::File::create(p).map_err(|e| format!("arquivo temporário: {e}"));
    cmd.stdout(open(&out_path)?).stderr(open(&err_path)?);
    let status = cmd.status().map_err(|e| format!("não foi possível executar o multidesk: {e}"));
    let read = |p: &Path| {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        let _ = std::fs::remove_file(p);
        text.trim().to_string()
    };
    let (stdout, stderr) = (read(&out_path), read(&err_path));
    if status?.success() {
        Ok(stdout)
    } else {
        let message = stderr.trim_start_matches("erro:").trim();
        Err(if message.is_empty() { stdout } else { message.to_string() })
    }
}

fn autostart_enabled(config_path: &Path) -> Option<bool> {
    let mut cmd = hidden_cli(config_path, &["autostart", "status"])?;
    match cmd.stdout(Stdio::null()).stderr(Stdio::null()).status().ok()?.code()? {
        0 => Some(true),
        3 => Some(false),
        _ => None,
    }
}
