//! Arquivo de configuração (`multidesk.toml`).
//!
//! Cada computador tem o seu próprio arquivo. A única informação que precisa
//! ser idêntica entre eles é `secret`, a chave pré-compartilhada.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::crypto::SharedKey;
use crate::input::ScreenSize;
use crate::topology::Edge;
use crate::{Error, Result, DEFAULT_AUDIO_PORT, DEFAULT_CONTROL_PORT};

/// Nome do arquivo de configuração.
pub const CONFIG_FILE: &str = "multidesk.toml";
/// Arquivo que, ao lado do executável, ativa o modo portátil.
pub const PORTABLE_MARKER: &str = "portable.txt";

/// Configuração completa de um nó.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Nome deste computador, usado para identificação e no layout de telas.
    pub name: String,
    /// Chave pré-compartilhada em hexadecimal (64 caracteres).
    pub secret: String,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub client: ClientConfig,
    #[serde(default)]
    pub audio: AudioConfig,
}

/// Parâmetros usados quando este computador roda `multidesk server`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// Telas vizinhas: qual cliente fica em qual borda desta tela.
    #[serde(default)]
    pub neighbors: Vec<Neighbor>,
    /// Sobrescreve a resolução detectada (útil com múltiplos monitores).
    #[serde(default)]
    pub screen: Option<ScreenSize>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self { listen: default_listen(), neighbors: Vec::new(), screen: None }
    }
}

/// Um cliente posicionado em uma borda da tela do servidor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Neighbor {
    pub name: String,
    pub edge: Edge,
}

/// Parâmetros usados quando este computador roda `multidesk client`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    /// Endereço `host:porta` do servidor.
    #[serde(default)]
    pub server: Option<String>,
    /// Intervalo entre tentativas de reconexão, em segundos.
    #[serde(default = "default_reconnect")]
    pub reconnect_secs: u64,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self { server: None, reconnect_secs: default_reconnect() }
    }
}

/// Encaminhamento de áudio.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Porta UDP local para o fluxo de áudio (0 = escolhida pelo sistema).
    #[serde(default = "default_audio_port")]
    pub port: u16,
    /// Dispositivo capturado e enviado ao par (ver [`DeviceSelector`]).
    #[serde(default = "default_device")]
    pub capture: String,
    /// Dispositivo onde o áudio recebido do par é reproduzido.
    #[serde(default = "default_device")]
    pub playback: String,
    /// Latência alvo do jitter buffer, em milissegundos.
    #[serde(default = "default_latency")]
    pub target_latency_ms: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: DEFAULT_AUDIO_PORT,
            capture: default_device(),
            playback: default_device(),
            target_latency_ms: default_latency(),
        }
    }
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], DEFAULT_CONTROL_PORT))
}
fn default_reconnect() -> u64 {
    3
}
fn default_true() -> bool {
    true
}
fn default_audio_port() -> u16 {
    DEFAULT_AUDIO_PORT
}
fn default_device() -> String {
    "default".into()
}
fn default_latency() -> u32 {
    40
}

impl Config {
    /// Lê e valida um arquivo de configuração.
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Config(format!("não foi possível ler {}: {e}", path.display())))?;
        Self::from_toml_str(&text)
    }

    pub fn from_toml_str(text: &str) -> Result<Self> {
        let cfg: Self = toml::from_str(text).map_err(|e| Error::Config(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Verifica invariantes que o serde não expressa.
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::Config("`name` não pode ser vazio".into()));
        }
        self.shared_key()?;
        let mut edges = HashSet::new();
        for n in &self.server.neighbors {
            if !edges.insert(n.edge) {
                return Err(Error::Config(format!("mais de um vizinho na borda {:?}", n.edge)));
            }
        }
        if !(10..=500).contains(&self.audio.target_latency_ms) {
            return Err(Error::Config("`target_latency_ms` deve estar entre 10 e 500".into()));
        }
        self.audio.capture.parse::<DeviceSelector>()?;
        self.audio.playback.parse::<DeviceSelector>()?;
        Ok(())
    }

    /// Caminho padrão do arquivo de configuração.
    ///
    /// No modo portátil (arquivo [`PORTABLE_MARKER`] ou [`CONFIG_FILE`] ao
    /// lado do executável) a configuração fica na pasta do executável; caso
    /// contrário, no diretório de configuração do usuário.
    pub fn default_path() -> Result<PathBuf> {
        if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
            if dir.join(PORTABLE_MARKER).is_file() || dir.join(CONFIG_FILE).is_file() {
                return Ok(dir.join(CONFIG_FILE));
            }
        }
        let dirs = directories::ProjectDirs::from("", "", "multidesk")
            .ok_or_else(|| Error::Config("diretório de configuração do usuário indisponível".into()))?;
        Ok(dirs.config_dir().join(CONFIG_FILE))
    }

    /// Grava a configuração (validada) em `path`, criando diretórios.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let text = toml::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn shared_key(&self) -> Result<SharedKey> {
        SharedKey::from_hex(&self.secret)
    }

    /// Gera um arquivo de configuração comentado para o papel indicado.
    pub fn template(role: TemplateRole, name: &str, secret: &SharedKey) -> String {
        let secret = secret.to_hex();
        match role {
            TemplateRole::Server => format!(
                r#"# multidesk — computador PRINCIPAL (teclado, mouse e headset físicos)
name = "{name}"
# Copie exatamente esta chave para o arquivo de configuração dos clientes.
secret = "{secret}"

[server]
listen = "0.0.0.0:{DEFAULT_CONTROL_PORT}"

# Em qual borda desta tela cada cliente está posicionado.
[[server.neighbors]]
name = "notebook"
edge = "right"   # left | right | top | bottom

# Descomente para sobrescrever a resolução detectada.
# [server.screen]
# width = 1920
# height = 1080

[audio]
enabled = true
port = {DEFAULT_AUDIO_PORT}
capture = "default"   # microfone enviado ao cliente
playback = "default"  # fone onde se ouve o áudio do cliente
target_latency_ms = 40
"#
            ),
            TemplateRole::Client => format!(
                r#"# multidesk — computador SECUNDÁRIO (ex.: notebook com Discord)
name = "{name}"
secret = "{secret}"

[client]
server = "192.168.0.10:{DEFAULT_CONTROL_PORT}"
reconnect_secs = 3

[audio]
enabled = true
port = 0
# Áudio do sistema deste computador enviado ao fone do principal.
# "loopback" captura a saída padrão (Windows/WASAPI).
capture = "loopback"
# Microfone do principal reproduzido aqui. Aponte para um cabo virtual
# (ex.: "CABLE Input" do VB-Audio) e selecione-o como microfone no Discord.
playback = "default"
target_latency_ms = 40
"#
            ),
        }
    }
}

/// Nome padrão deste computador (nome do host, em minúsculas).
pub fn default_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "multidesk".into())
}

/// Papel para geração de modelo de configuração.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateRole {
    Server,
    Client,
}

/// Seleção de dispositivo de áudio a partir do texto da configuração.
///
/// - `"default"`: dispositivo padrão do sistema.
/// - `"loopback"` ou `"loopback:<nome>"`: captura do que está tocando em uma
///   saída (suportado nativamente no Windows via WASAPI).
/// - qualquer outro texto: primeiro dispositivo cujo nome contém o texto
///   (sem diferenciar maiúsculas/minúsculas).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceSelector {
    Default,
    Named(String),
    Loopback(Option<String>),
}

impl FromStr for DeviceSelector {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        if s.is_empty() {
            return Err(Error::Config("nome de dispositivo de áudio vazio".into()));
        }
        if s.eq_ignore_ascii_case("default") {
            return Ok(Self::Default);
        }
        if s.eq_ignore_ascii_case("loopback") {
            return Ok(Self::Loopback(None));
        }
        if let Some(rest) = s.strip_prefix("loopback:") {
            let rest = rest.trim();
            return Ok(Self::Loopback((!rest.is_empty()).then(|| rest.to_string())));
        }
        Ok(Self::Named(s.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_template_parses() {
        let text = Config::template(TemplateRole::Server, "desktop", &SharedKey::generate());
        let cfg = Config::from_toml_str(&text).unwrap();
        assert_eq!(cfg.name, "desktop");
        assert_eq!(cfg.server.neighbors[0].edge, Edge::Right);
        assert_eq!(cfg.server.listen.port(), DEFAULT_CONTROL_PORT);
    }

    #[test]
    fn client_template_parses() {
        let text = Config::template(TemplateRole::Client, "notebook", &SharedKey::generate());
        let cfg = Config::from_toml_str(&text).unwrap();
        assert_eq!(cfg.client.server.as_deref(), Some("192.168.0.10:24800"));
        assert_eq!(cfg.audio.capture.parse::<DeviceSelector>().unwrap(), DeviceSelector::Loopback(None));
    }

    #[test]
    fn rejects_duplicate_edges_and_bad_secret() {
        let secret = SharedKey::generate().to_hex();
        let dup = format!(
            "name='a'\nsecret='{secret}'\n[[server.neighbors]]\nname='b'\nedge='left'\n[[server.neighbors]]\nname='c'\nedge='left'\n"
        );
        assert!(Config::from_toml_str(&dup).is_err());
        assert!(Config::from_toml_str("name='a'\nsecret='123'\n").is_err());
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let text = Config::template(TemplateRole::Server, "desktop", &SharedKey::generate());
        let cfg = Config::from_toml_str(&text).unwrap();
        let dir = std::env::temp_dir().join(format!("multidesk-test-{}", std::process::id()));
        let path = dir.join(CONFIG_FILE);
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), cfg);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn device_selector_parsing() {
        assert_eq!("default".parse::<DeviceSelector>().unwrap(), DeviceSelector::Default);
        assert_eq!(
            "loopback:Speakers".parse::<DeviceSelector>().unwrap(),
            DeviceSelector::Loopback(Some("Speakers".into()))
        );
        assert_eq!(
            "CABLE Input".parse::<DeviceSelector>().unwrap(),
            DeviceSelector::Named("CABLE Input".into())
        );
        assert!("  ".parse::<DeviceSelector>().is_err());
    }
}
