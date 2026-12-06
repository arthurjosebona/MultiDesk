//! `multidesk` — compartilhamento de mouse, teclado e áudio na rede local.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use multidesk_core::config::{Config, TemplateRole};
use multidesk_core::crypto::SharedKey;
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
        /// Reutiliza uma chave existente (copie a do servidor nos clientes).
        #[arg(long)]
        secret: Option<String>,
        /// Sobrescreve um arquivo existente.
        #[arg(long)]
        force: bool,
    },
    /// Inicia o servidor (computador principal).
    Server,
    /// Inicia o cliente (computador secundário).
    Client {
        /// Endereço `host:porta` do servidor (sobrepõe a configuração).
        #[arg(long)]
        server: Option<String>,
    },
    /// Lista os dispositivos de áudio disponíveis.
    Devices,
    /// Gera uma nova chave compartilhada.
    Keygen,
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
        None => default_config_path()?,
    };

    match cli.command {
        Command::Init { role, name, secret, force } => init(&config_path, role, name, secret, force),
        Command::Server => {
            let config = load(&config_path)?;
            runtime()?.block_on(async {
                tokio::select! {
                    r = multidesk_daemon::run(config) => r,
                    _ = tokio::signal::ctrl_c() => {
                        tracing::info!("encerrando servidor");
                        Ok(())
                    }
                }
            })
        }
        Command::Client { server } => {
            let config = load(&config_path)?;
            runtime()?.block_on(async {
                tokio::select! {
                    r = multidesk_client::run(config, server) => r,
                    _ = tokio::signal::ctrl_c() => {
                        tracing::info!("encerrando cliente");
                        Ok(())
                    }
                }
            })
        }
        Command::Devices => devices(),
        Command::Keygen => {
            println!("{}", SharedKey::generate().to_hex());
            Ok(())
        }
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

/// Arquivo que, ao lado do executável, ativa o modo portátil.
const PORTABLE_MARKER: &str = "portable.txt";
const CONFIG_FILE: &str = "multidesk.toml";

/// Caminho padrão da configuração.
///
/// No modo portátil (arquivo `portable.txt` ou `multidesk.toml` ao lado do
/// executável) a configuração fica na pasta do próprio executável. Caso
/// contrário, no diretório de configuração do usuário.
fn default_config_path() -> Result<PathBuf> {
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        if dir.join(PORTABLE_MARKER).is_file() || dir.join(CONFIG_FILE).is_file() {
            return Ok(dir.join(CONFIG_FILE));
        }
    }
    let dirs = directories::ProjectDirs::from("", "", "multidesk")
        .context("não foi possível determinar o diretório de configuração do usuário")?;
    Ok(dirs.config_dir().join(CONFIG_FILE))
}

fn load(path: &Path) -> Result<Config> {
    if !path.exists() {
        bail!(
            "configuração não encontrada em {}\n\
             crie uma com: multidesk init --role server   (ou --role client)",
            path.display()
        );
    }
    Ok(Config::load(path)?)
}

fn hostname() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "multidesk".into())
}

fn init(path: &Path, role: Role, name: Option<String>, secret: Option<String>, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!("{} já existe (use --force para sobrescrever)", path.display());
    }
    let key = match secret {
        Some(s) => SharedKey::from_hex(&s)?,
        None => SharedKey::generate(),
    };
    let role = match role {
        Role::Server => TemplateRole::Server,
        Role::Client => TemplateRole::Client,
    };
    let text = Config::template(role, &name.unwrap_or_else(hostname), &key);
    // Garante que o modelo gerado é sempre válido.
    Config::from_toml_str(&text)?;

    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("criando {}", dir.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("gravando {}", path.display()))?;
    println!("configuração criada em {}", path.display());
    if matches!(role, TemplateRole::Server) {
        println!("\nchave compartilhada (use nos clientes com --secret):\n  {}", key.to_hex());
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
    println!("* = padrão do sistema. Use parte do nome em `capture`/`playback` no [audio].");
    if cfg!(windows) {
        println!("  Para enviar o som do sistema use capture = \"loopback\" ou \"loopback:<saída>\".");
    }
    Ok(())
}
