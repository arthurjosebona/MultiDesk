//! `multidesk` — compartilhamento de mouse, teclado e áudio na rede local.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use multidesk_client::discovery::{discover, FoundHost};
use multidesk_core::config::{default_name, Config, TemplateRole};
use multidesk_core::events::{EventSink, ServiceEvent};
use multidesk_core::pairing::display_code;
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "multidesk", version, about, long_about = None)]
struct Cli {
    /// Caminho do arquivo de configuração.
    #[arg(short, long, global = true, env = "MULTIDESK_CONFIG")]
    config: Option<PathBuf>,

    /// Aumenta o detalhamento dos logs (-v debug, -vv trace).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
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
    /// Inicia o host (computador principal) e mostra o código de pareamento.
    Server,
    /// Conecta ao host pareado (computador secundário).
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

fn main() -> Result<()> {
    let cli = Cli::parse();
    init_tracing(cli.verbose);
    let config_path = match cli.config {
        Some(p) => p,
        None => Config::default_path()?,
    };

    match cli.command {
        Command::Init { role, name, force } => init(&config_path, role, name, force),
        Command::Server => {
            let config = load_or_create(&config_path)?;
            let (tx, rx) = mpsc::unbounded_channel();
            runtime()?.block_on(async {
                tokio::spawn(server_events(rx, config_path.clone()));
                let options =
                    multidesk_daemon::ServerOptions { events: EventSink::new(tx), ..Default::default() };
                tokio::select! {
                    r = multidesk_daemon::run_with(config, options) => r,
                    _ = tokio::signal::ctrl_c() => {
                        tracing::info!("encerrando servidor");
                        Ok(())
                    }
                }
            })
        }
        Command::Client { server } => {
            let config = load_or_create(&config_path)?;
            if config.client.host.is_none() {
                bail!("este computador ainda não está pareado.\n  rode: multidesk pair");
            }
            let (tx, rx) = mpsc::unbounded_channel();
            runtime()?.block_on(async {
                tokio::spawn(client_events(rx, config_path.clone()));
                tokio::select! {
                    r = multidesk_client::run_with(config, server, EventSink::new(tx)) => r,
                    _ = tokio::signal::ctrl_c() => {
                        tracing::info!("encerrando cliente");
                        Ok(())
                    }
                }
            })
        }
        Command::Pair { server, code } => pair(&config_path, server, code),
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
            Ok(())
        }
        Command::Devices => devices(),
        Command::ConfigPath => {
            println!("{}", config_path.display());
            Ok(())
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

fn init_tracing(verbose: u8) {
    let default = match verbose {
        0 => "info",
        1 => "debug",
        _ => "trace",
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).init();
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

/// Mostra o código de pareamento e grava clientes recém-pareados.
async fn server_events(mut rx: mpsc::UnboundedReceiver<ServiceEvent>, path: PathBuf) {
    while let Some(ev) = rx.recv().await {
        match ev {
            ServiceEvent::PairingCode { code } => {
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
                    Ok(()) => println!("  \"{name}\" pareado e salvo em {}", path.display()),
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
    println!("pareado com \"{}\". Agora rode: multidesk client", host.name);
    config.client.host = Some(host);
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
        TemplateRole::Server => println!("inicie o host com: multidesk server"),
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
