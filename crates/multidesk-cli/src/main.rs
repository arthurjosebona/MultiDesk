//! `multidesk` — compartilhamento de mouse, teclado e áudio na rede local.
//!
//! Sem argumentos (ex.: duplo clique no executável), inicia em segundo
//! plano o papel configurado pela interface e fecha o terminal.

mod autostart;
mod service;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use multidesk_client::discovery::{discover, FoundHost};
use multidesk_core::config::{default_name, Config, Role as ServiceRole, TemplateRole};
use multidesk_core::service as control;
use service::RunOptions;
use tracing_subscriber::EnvFilter;

/// Log em arquivo acima deste tamanho é renomeado para `.old` ao iniciar.
const LOG_ROTATE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(name = "multidesk", version, about, long_about = None)]
struct Cli {
    /// Caminho do arquivo de configuração.
    #[arg(short, long, global = true, env = "MULTIDESK_CONFIG")]
    config: Option<PathBuf>,

    /// Aumenta o detalhamento dos logs (-v debug, -vv trace).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,

    /// Sem comando: o mesmo que `start` (útil para abrir com duplo clique).
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Inicia em segundo plano, sem janela, o papel configurado (host ou cliente).
    Start {
        /// Não mostra mensagens nem espera antes de fechar.
        #[arg(long, short)]
        quiet: bool,
    },
    /// Para o multidesk que está rodando em segundo plano.
    Stop,
    /// Mostra se o multidesk está rodando em segundo plano.
    Status,
    /// Roda o papel configurado neste terminal (Ctrl+C para parar).
    Run {
        /// Modo de serviço: log em arquivo e nova tentativa após erros.
        #[arg(long, hide = true)]
        background: bool,
    },
    /// Liga ou desliga o início automático ao entrar no Windows/Linux.
    Autostart {
        #[arg(value_enum, default_value = "status")]
        action: AutostartAction,
    },
    /// Gera um arquivo de configuração comentado.
    Init {
        /// Papel deste computador.
        #[arg(long, value_enum)]
        role: Role,
        /// Nome deste computador (padrão: nome do host).
        #[arg(long)]
        name: Option<String>,
        /// Sobrescreve um arquivo existente.
        #[arg(long)]
        force: bool,
    },
    /// Roda o host neste terminal e mostra o código de pareamento.
    Server,
    /// Conecta ao host pareado neste terminal (computador secundário).
    Client {
        /// Endereço do host (`ip` ou `ip:porta`); normalmente desnecessário.
        #[arg(long)]
        server: Option<String>,
    },
    /// Pareia este computador com um host usando o código de 6 dígitos.
    Pair {
        /// Endereço do host; sem ele, o host é procurado na rede local.
        #[arg(long)]
        server: Option<String>,
        /// Código exibido no host (perguntado se omitido).
        #[arg(long)]
        code: Option<String>,
    },
    /// Lista os hosts multidesk encontrados na rede local.
    Hosts,
    /// Lista os dispositivos de áudio disponíveis.
    Devices,
    /// Mostra o caminho padrão do arquivo de configuração.
    ConfigPath,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Role {
    Server,
    Client,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum AutostartAction {
    /// Inicia o multidesk em segundo plano ao entrar na sessão.
    On,
    /// Desliga o início automático.
    Off,
    /// Mostra se está ligado (código de saída 0 = ligado, 3 = desligado).
    Status,
}

fn main() {
    let cli = Cli::parse();
    // Duplo clique: o terminal fecha sozinho, então a mensagem fica visível
    // por alguns segundos (ou até Enter, em caso de erro).
    let double_click = cli.command.is_none();
    let command = cli.command.unwrap_or(Command::Start { quiet: false });
    let background = matches!(command, Command::Run { background: true });

    let config_path = match cli.config.clone() {
        Some(p) => Ok(p),
        None => Config::default_path().map_err(anyhow::Error::from),
    };
    let result = config_path.and_then(|path| {
        init_tracing(cli.verbose, background.then(|| control::log_file(&path)).as_deref());
        execute(command, &path, cli.verbose)
    });
    match result {
        Ok(code) => {
            if double_click {
                std::thread::sleep(Duration::from_secs(4));
            }
            std::process::exit(code);
        }
        Err(e) => {
            if background {
                tracing::error!("{e:#}");
            }
            eprintln!("erro: {e:#}");
            if double_click {
                eprintln!("\npressione Enter para fechar");
                let _ = std::io::stdin().lock().read_line(&mut String::new());
            }
            std::process::exit(1);
        }
    }
}

/// Executa um comando e devolve o código de saída.
fn execute(command: Command, config_path: &Path, verbose: u8) -> Result<i32> {
    let config_path = config_path.to_path_buf();
    let opts = |role, server_override, background| RunOptions { role, server_override, background };
    match command {
        Command::Start { quiet } => start(&config_path, verbose, quiet),
        Command::Stop => {
            let file = control::service_file(&config_path);
            if runtime()?.block_on(control::stop(&file, Duration::from_secs(8))) {
                println!("multidesk parado.");
            } else {
                println!("o multidesk não está rodando em segundo plano.");
            }
            Ok(0)
        }
        Command::Status => status(&config_path),
        Command::Run { background } => {
            let config = load_or_create(&config_path)?;
            service::run(&config_path, config, opts(None, None, background))?;
            Ok(0)
        }
        Command::Autostart { action } => autostart_cmd(&config_path, action),
        Command::Init { role, name, force } => init(&config_path, role, name, force).map(|()| 0),
        Command::Server => {
            let config = load_or_create(&config_path)?;
            service::run(&config_path, config, opts(Some(ServiceRole::Host), None, false))?;
            Ok(0)
        }
        Command::Client { server } => {
            let config = load_or_create(&config_path)?;
            service::run(&config_path, config, opts(Some(ServiceRole::Client), server, false))?;
            Ok(0)
        }
        Command::Pair { server, code } => pair(&config_path, server, code).map(|()| 0),
        Command::Hosts => {
            let config = load_or_create(&config_path)?;
            let hosts = runtime()?.block_on(find_hosts(&config))?;
            if hosts.is_empty() {
                println!("nenhum host encontrado (o host está rodando `multidesk server` nesta rede?)");
            }
            for h in hosts {
                let note = if h.compatible() { "" } else { "  (versão incompatível)" };
                println!("{:<24} {}{note}", h.info.name, h.addr);
            }
            Ok(0)
        }
        Command::Devices => devices().map(|()| 0),
        Command::ConfigPath => {
            println!("{}", config_path.display());
            Ok(0)
        }
    }
}

/// `multidesk start`: sobe o serviço em segundo plano, se ainda não estiver.
fn start(config_path: &Path, verbose: u8, quiet: bool) -> Result<i32> {
    let config = load_or_create(config_path)?;
    let role = config.effective_role().context(service::NOT_CONFIGURED)?;
    if role == ServiceRole::Client && config.client.host.is_none() {
        bail!("este computador ainda não está pareado.\n  Pareie pelo multidesk-gui (aba Cliente) ou rode: multidesk pair");
    }
    let file = control::service_file(config_path);
    if let Some(running) = runtime()?.block_on(control::query(&file)) {
        if !quiet {
            println!(
                "o multidesk já está rodando em segundo plano como {} (PID {}).",
                running.role.label(),
                running.pid
            );
        }
        return Ok(0);
    }
    let status = service::spawn_background(config_path, verbose)?;
    if !quiet {
        println!(
            "multidesk rodando em segundo plano como {} \"{}\" (PID {}).",
            status.role.label(),
            config.name,
            status.pid
        );
        println!("  Pode fechar esta janela. Para parar: multidesk stop");
        println!("  Log: {}", control::log_file(config_path).display());
    }
    Ok(0)
}

/// `multidesk status`.
fn status(config_path: &Path) -> Result<i32> {
    let file = control::service_file(config_path);
    let running = runtime()?.block_on(control::query(&file));
    match running {
        Some(s) => {
            let since = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs())
                .saturating_sub(s.started);
            println!(
                "rodando em segundo plano como {} (PID {}, há {})",
                s.role.label(),
                s.pid,
                format_uptime(since)
            );
        }
        None => println!("parado"),
    }
    let role = Config::load(config_path).ok().and_then(|c| c.effective_role());
    println!("papel configurado: {}", role.map_or("nenhum (abra o multidesk-gui)", ServiceRole::label));
    let auto = autostart::is_enabled().unwrap_or(false);
    println!("início automático: {}", if auto { "ligado" } else { "desligado" });
    println!("configuração: {}", config_path.display());
    println!("log: {}", control::log_file(config_path).display());
    Ok(if running.is_some() { 0 } else { 3 })
}

fn format_uptime(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}min", secs / 60),
        _ => format!("{}h{:02}min", secs / 3600, (secs % 3600) / 60),
    }
}

/// `multidesk autostart on|off|status`.
fn autostart_cmd(config_path: &Path, action: AutostartAction) -> Result<i32> {
    match action {
        AutostartAction::On => {
            autostart::enable(config_path)?;
            println!("início automático ligado ({}).", autostart::location());
            Ok(0)
        }
        AutostartAction::Off => {
            autostart::disable()?;
            println!("início automático desligado.");
            Ok(0)
        }
        AutostartAction::Status => {
            let on = autostart::is_enabled()?;
            println!("início automático: {}", if on { "ligado" } else { "desligado" });
            Ok(if on { 0 } else { 3 })
        }
    }
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("multidesk-rt")
        .build()
        .context("criando runtime assíncrono")
}

/// Logs no terminal ou, no modo de serviço, no arquivo `log_file`.
fn init_tracing(verbose: u8, log_file: Option<&Path>) {
    let default = match verbose {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_target(false);
    match log_file.and_then(open_log) {
        Some(file) => {
            builder.with_ansi(false).with_writer(std::sync::Mutex::new(file)).init();
            std::panic::set_hook(Box::new(|info| tracing::error!("falha interna: {info}")));
        }
        None => builder.init(),
    }
}

/// Abre o log em modo de acréscimo, guardando o anterior se estiver grande.
fn open_log(path: &Path) -> Option<std::fs::File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok()?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > LOG_ROTATE_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("log.old"));
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path).ok()
}

/// Lê a configuração; se não existir, cria uma com valores padrão.
/// Também gera o identificador do dispositivo em arquivos antigos.
fn load_or_create(path: &Path) -> Result<Config> {
    let mut config = if path.exists() {
        Config::load(path)?
    } else {
        let config = Config::new(&default_name());
        config.save(path)?;
        println!("configuração criada em {}", path.display());
        config
    };
    if config.ensure_id() {
        config.save(path)?;
    }
    Ok(config)
}

async fn find_hosts(config: &Config) -> Result<Vec<FoundHost>> {
    Ok(discover(config.network.discovery_port, Duration::from_secs(2)).await?)
}

fn pair(path: &Path, server: Option<String>, code: Option<String>) -> Result<()> {
    let mut config = load_or_create(path)?;
    let rt = runtime()?;
    let address = match server {
        Some(s) => s,
        None => {
            println!("procurando hosts na rede local…");
            let hosts: Vec<FoundHost> =
                rt.block_on(find_hosts(&config))?.into_iter().filter(FoundHost::compatible).collect();
            match hosts.len() {
                0 => bail!(
                    "nenhum host encontrado. Confira se o host está rodando e na mesma rede,\n  \
                     ou informe o IP: multidesk pair --server 192.168.0.10"
                ),
                1 => {
                    println!("host encontrado: {} ({})", hosts[0].info.name, hosts[0].addr);
                    hosts[0].addr.to_string()
                }
                _ => {
                    for (i, h) in hosts.iter().enumerate() {
                        println!("  {}) {} ({})", i + 1, h.info.name, h.addr);
                    }
                    let choice = prompt("escolha o host: ")?;
                    let i: usize = choice.trim().parse().context("número inválido")?;
                    hosts.get(i.wrapping_sub(1)).context("número inválido")?.addr.to_string()
                }
            }
        }
    };
    let code = match code {
        Some(c) => c,
        None => prompt("código exibido no host: ")?,
    };
    let host = rt.block_on(multidesk_client::pair(&config, &address, &code))?;
    println!("pareado com \"{}\". Agora rode: multidesk (segundo plano) ou multidesk client", host.name);
    config.client.host = Some(host);
    config.role = Some(ServiceRole::Client);
    config.save(path)?;
    Ok(())
}

fn prompt(question: &str) -> Result<String> {
    print!("{question}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

fn init(path: &Path, role: Role, name: Option<String>, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!("{} já existe (use --force para sobrescrever)", path.display());
    }
    let role = match role {
        Role::Server => TemplateRole::Server,
        Role::Client => TemplateRole::Client,
    };
    let text = Config::template(role, &name.unwrap_or_else(default_name));
    // Garante que o modelo gerado é sempre válido.
    Config::from_toml_str(&text)?;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("criando {}", dir.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("gravando {}", path.display()))?;
    println!("configuração criada em {}", path.display());
    match role {
        TemplateRole::Server => println!("inicie o host com: multidesk server (ou multidesk start)"),
        TemplateRole::Client => println!("pareie com o host: multidesk pair"),
    }
    Ok(())
}

fn devices() -> Result<()> {
    let devices = multidesk_audio::list_devices()?;
    for (title, want_input) in
        [("Entradas (microfones / captura)", true), ("Saídas (fones / alto-falantes)", false)]
    {
        println!("{title}:");
        for d in devices.iter().filter(|d| d.is_input == want_input) {
            let mark = if d.is_default { "*" } else { " " };
            println!("  {mark} {}  [{}]", d.name, d.format);
        }
        println!();
    }
    println!("* = padrão do sistema. Use parte do nome no [audio]: `capture`/`playback` no host,");
    println!("  `client_capture`/`client_playback` no cliente. \"none\" desliga a direção;");
    println!("  client_playback = \"auto\" usa um cabo virtual (ex.: VB-Audio CABLE) se houver.");
    if cfg!(windows) {
        println!("  Para enviar o som do sistema use client_capture = \"loopback\" ou \"loopback:<saída>\".");
    }
    Ok(())
}
