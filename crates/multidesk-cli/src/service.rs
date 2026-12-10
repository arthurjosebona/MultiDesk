//! Execução do host ou do cliente como serviço: em primeiro plano (terminal)
//! ou em segundo plano (sem janela, com log em arquivo).
//!
//! O serviço registra um socket de controle ([`multidesk_core::service`])
//! para que `multidesk stop`/`status` e a interface o encontrem, e observa o
//! arquivo de configuração: mudanças de layout e pareamentos feitas na
//! interface são aplicadas na hora; as demais (áudio, rede, papel) reiniciam
//! o serviço com a configuração nova.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc as std_mpsc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, bail, Context, Result};
use multidesk_core::config::{Config, Neighbor, PairedClient, ReloadKind, Role};
use multidesk_core::events::{EventSink, ServiceEvent};
use multidesk_core::pairing::display_code;
use multidesk_core::service::{self, ControlServer};
use parking::Slot;
use tokio::sync::{mpsc, watch};

/// Intervalo de verificação do arquivo de configuração.
const CONFIG_POLL: Duration = Duration::from_secs(2);
/// Espera antes de reiniciar um serviço em segundo plano que falhou.
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(5);

/// Mensagem para quem ainda não escolheu o papel deste computador.
pub const NOT_CONFIGURED: &str = "este computador ainda não foi configurado.\n  \
     Abra o multidesk-gui uma vez, escolha Host ou Cliente e clique em\n  \
     \"Rodar em segundo plano\" (ou rode: multidesk server / multidesk client).";

/// Como o serviço foi iniciado.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Papel pedido explicitamente (`server`/`client`); `None` usa o lembrado.
    pub role: Option<Role>,
    /// Endereço do host informado em `client --server`.
    pub server_override: Option<String>,
    /// Sem terminal: não imprime nada e tenta de novo após erros.
    pub background: bool,
}

enum Event {
    Stop,
    Config(Box<Config>),
}

enum Exit {
    Stop,
    Restart,
    Failed(anyhow::Error),
}

/// Roda o serviço até `multidesk stop`, Ctrl+C ou erro fatal.
pub fn run(config_path: &Path, mut config: Config, opts: RunOptions) -> Result<()> {
    if let Some(role) = opts.role.filter(|r| config.role != Some(*r)) {
        // Rodar `server`/`client` também ensina o papel para `start`.
        config.role = Some(role);
        config.save(config_path)?;
    }
    let mut role = config.effective_role().context(NOT_CONFIGURED)?;
    check_ready(&config, role)?;

    let control_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("multidesk-ctl")
        .enable_all()
        .build()
        .context("criando runtime de controle")?;
    let control =
        Arc::new(control_rt.block_on(ControlServer::bind(service::service_file(config_path), role))?);

    let (tx, rx) = std_mpsc::channel();
    {
        let control = control.clone();
        let tx = tx.clone();
        control_rt.spawn(async move {
            control.run_until_stop().await;
            tracing::info!("parada pedida pelo comando `multidesk stop` ou pela interface");
            let _ = tx.send(Event::Stop);
        });
    }
    {
        let tx = tx.clone();
        control_rt.spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                let _ = tx.send(Event::Stop);
            }
        });
    }
    control_rt.spawn(watch_config(config_path.to_path_buf(), tx));

    tracing::info!(papel = role.label(), pid = std::process::id(), "serviço multidesk iniciado");
    loop {
        let running = RoleService::start(config_path, &config, role, &opts)?;
        let exit = loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(Event::Stop) | Err(std_mpsc::RecvTimeoutError::Disconnected) => break Exit::Stop,
                Ok(Event::Config(new)) => match config.reload_kind(&new) {
                    ReloadKind::None => {}
                    ReloadKind::Live => {
                        running.update(&new);
                        config = *new;
                    }
                    ReloadKind::Restart => {
                        tracing::info!("configuração alterada; reiniciando o serviço");
                        config = *new;
                        break Exit::Restart;
                    }
                },
                Err(std_mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(result) = running.outcome.take() {
                        break match result {
                            Ok(()) => Exit::Stop,
                            Err(e) => Exit::Failed(e),
                        };
                    }
                }
            }
        };
        drop(running);

        match exit {
            Exit::Stop => break,
            Exit::Restart => {}
            Exit::Failed(e) if !opts.background => return Err(e),
            Exit::Failed(e) => {
                tracing::error!(
                    "o serviço parou: {e:#}; tentando de novo em {}s",
                    RETRY_AFTER_ERROR.as_secs()
                );
                match rx.recv_timeout(RETRY_AFTER_ERROR) {
                    Ok(Event::Stop) | Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
                    Ok(Event::Config(new)) => config = *new,
                    Err(std_mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }

        match config.effective_role() {
            Some(r) => role = r,
            None => bail!("{NOT_CONFIGURED}"),
        }
        check_ready(&config, role)?;
        control.set_role(role)?;
    }
    tracing::info!("serviço multidesk encerrado");
    drop(control);
    control_rt.shutdown_timeout(Duration::from_secs(1));
    Ok(())
}

fn check_ready(config: &Config, role: Role) -> Result<()> {
    if role == Role::Client && config.client.host.is_none() {
        bail!(
            "este computador ainda não está pareado.\n  \
             Pareie pelo multidesk-gui (aba Cliente) ou rode: multidesk pair"
        );
    }
    Ok(())
}

/// Avisa o laço principal quando o arquivo de configuração muda.
async fn watch_config(path: PathBuf, tx: std_mpsc::Sender<Event>) {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut last: Option<SystemTime> = modified(&path);
    loop {
        tokio::time::sleep(CONFIG_POLL).await;
        let now = modified(&path);
        if now == last {
            continue;
        }
        match Config::load(&path) {
            Ok(config) => {
                last = now;
                if tx.send(Event::Config(Box::new(config))).is_err() {
                    return;
                }
            }
            // Pode ser uma gravação pela metade: tenta de novo no próximo ciclo.
            Err(e) => tracing::debug!(%e, "configuração ilegível; aguardando"),
        }
    }
}

/// Host ou cliente rodando num runtime próprio. Descartar o valor encerra
/// o runtime, o que cancela todas as tarefas (sessões, áudio) e libera as
/// portas para um reinício.
struct RoleService {
    runtime: Option<tokio::runtime::Runtime>,
    outcome: Slot<Result<()>>,
    layout: Option<watch::Sender<Vec<Neighbor>>>,
    paired: Option<watch::Sender<Vec<PairedClient>>>,
}

impl RoleService {
    fn start(config_path: &Path, config: &Config, role: Role, opts: &RunOptions) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .thread_name(match role {
                Role::Host => "multidesk-host",
                Role::Client => "multidesk-client",
            })
            .enable_all()
            .build()
            .context("criando runtime assíncrono")?;
        let outcome = Slot::default();
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let events = EventSink::new(events_tx);
        let path = config_path.to_path_buf();
        let mut service = Self { runtime: None, outcome: outcome.clone(), layout: None, paired: None };

        match role {
            Role::Host => {
                let (layout, layout_rx) = watch::channel(config.server.neighbors.clone());
                let (paired, paired_rx) = watch::channel(config.server.paired.clone());
                service.layout = Some(layout);
                service.paired = Some(paired);
                let options = multidesk_daemon::ServerOptions {
                    events,
                    layout: Some(layout_rx),
                    paired: Some(paired_rx),
                };
                runtime.spawn(server_events(events_rx, path, opts.background));
                let config = config.clone();
                runtime.spawn(async move { outcome.set(multidesk_daemon::run_with(config, options).await) });
            }
            Role::Client => {
                runtime.spawn(client_events(events_rx, path));
                let config = config.clone();
                let server = opts.server_override.clone();
                runtime.spawn(async move {
                    outcome.set(multidesk_client::run_with(config, server, events).await)
                });
            }
        }
        service.runtime = Some(runtime);
        Ok(service)
    }

    /// Aplica layout e pareamentos novos sem reiniciar.
    fn update(&self, config: &Config) {
        if let Some(layout) = &self.layout {
            layout.send_if_modified(|v| replace_if_changed(v, &config.server.neighbors));
        }
        if let Some(paired) = &self.paired {
            paired.send_if_modified(|v| replace_if_changed(v, &config.server.paired));
        }
    }
}

fn replace_if_changed<T: Clone + PartialEq>(current: &mut Vec<T>, new: &[T]) -> bool {
    if current.as_slice() == new {
        return false;
    }
    *current = new.to_vec();
    true
}

impl Drop for RoleService {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// Mostra o código de pareamento (só no terminal) e grava clientes pareados.
async fn server_events(mut rx: mpsc::UnboundedReceiver<ServiceEvent>, path: PathBuf, background: bool) {
    while let Some(ev) = rx.recv().await {
        match ev {
            ServiceEvent::PairingCode { code } if !background => {
                println!(
                    "\n  Código de pareamento: {}\n  No outro computador: multidesk pair\n",
                    display_code(&code)
                );
            }
            ServiceEvent::ClientPaired { client } => {
                let name = client.name.clone();
                let result = Config::load(&path).and_then(|mut c| {
                    c.add_paired_client(client);
                    c.save(&path)
                });
                match result {
                    Ok(()) => tracing::info!(cliente = %name, "cliente pareado e salvo na configuração"),
                    Err(e) => tracing::error!(%e, "não foi possível gravar o cliente pareado"),
                }
            }
            _ => {}
        }
    }
}

/// Lembra o último endereço em que o host foi encontrado.
async fn client_events(mut rx: mpsc::UnboundedReceiver<ServiceEvent>, path: PathBuf) {
    while let Some(ev) = rx.recv().await {
        if let ServiceEvent::HostFound { address } = ev {
            let Ok(mut c) = Config::load(&path) else { continue };
            if let Some(h) = c.client.host.as_mut().filter(|h| h.address.as_deref() != Some(&address)) {
                h.address = Some(address);
                let _ = c.save(&path);
            }
        }
    }
}

/// Inicia `multidesk run --background` num processo separado, sem janela,
/// e espera ele se registrar. Devolve o estado do serviço iniciado.
pub fn spawn_background(config_path: &Path, verbose: u8) -> Result<service::ServiceStatus> {
    let exe = std::env::current_exe().context("localizando o executável do multidesk")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--config").arg(config_path);
    for _ in 0..verbose.min(2) {
        cmd.arg("-v");
    }
    cmd.args(["run", "--background"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    detach(&mut cmd);
    let mut child = cmd.spawn().context("iniciando o processo em segundo plano")?;

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let file = service::service_file(config_path);
    for _ in 0..50 {
        if let Some(status) = rt.block_on(service::query(&file)) {
            if status.pid == child.id() {
                return Ok(status);
            }
        }
        if let Some(code) = child.try_wait()? {
            let log = service::log_file(config_path);
            return Err(anyhow!(
                "o serviço encerrou logo ao iniciar ({code}).\n{}",
                last_error(&log).unwrap_or_else(|| format!("  veja o log: {}", log.display()))
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(anyhow!("o serviço não respondeu a tempo; veja o log: {}", service::log_file(config_path).display()))
}

/// Última linha de erro do log, para explicar uma falha ao iniciar.
fn last_error(log: &Path) -> Option<String> {
    let text = std::fs::read_to_string(log).ok()?;
    text.lines().rev().find(|l| l.contains("ERROR")).map(|l| format!("  {}", l.trim()))
}

/// Desliga o processo filho do terminal atual: sem janela no Windows e em
/// outro grupo de processos (Ctrl+C no terminal não o atinge).
fn detach(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
}

mod parking {
    //! Resultado de uma tarefa, entregue à thread principal.

    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    pub struct Slot<T>(Arc<Mutex<Option<T>>>);

    impl<T> Default for Slot<T> {
        fn default() -> Self {
            Self(Arc::default())
        }
    }

    impl<T> Clone for Slot<T> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<T> Slot<T> {
        pub fn set(&self, value: T) {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
        }

        pub fn take(&self) -> Option<T> {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_updates_only_send_real_changes() {
        let mut v = vec![1, 2];
        assert!(!replace_if_changed(&mut v, &[1, 2]));
        assert!(replace_if_changed(&mut v, &[3]));
        assert_eq!(v, [3]);
    }

    #[test]
    fn slot_hands_the_result_over_once() {
        let slot: Slot<Result<()>> = Slot::default();
        assert!(slot.take().is_none());
        slot.clone().set(Ok(()));
        assert!(slot.take().is_some());
        assert!(slot.take().is_none());
    }
}
