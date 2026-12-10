//! Arquivo de configuração (`multidesk.toml`).
//!
//! Cada computador tem o seu próprio arquivo. Não há segredo a copiar entre
//! eles: o pareamento por código de 6 dígitos grava, nos dois lados, uma
//! chave aleatória por dispositivo (`[[server.paired]]` no host e
//! `[client.host]` no cliente). Portas e descoberta ficam em valores
//! automáticos e só precisam ser mexidas em casos avançados.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::crypto::SharedKey;
use crate::input::ScreenSize;
use crate::pairing::{new_device_id, DEVICE_ID_LEN};
use crate::topology::Edge;
use crate::{Error, Result, DEFAULT_AUDIO_PORT, DEFAULT_CONTROL_PORT, DEFAULT_DISCOVERY_PORT};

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
    /// Identificador único deste computador (gerado automaticamente).
    #[serde(default)]
    pub id: String,
    /// Papel lembrado deste computador: o que `multidesk start` (ou um
    /// duplo clique no `multidesk`) inicia em segundo plano. Gravado pela
    /// interface ao iniciar o host ou o cliente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub client: ClientConfig,
    #[serde(default)]
    pub audio: AudioConfig,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub clipboard: ClipboardConfig,
    /// Chave compartilhada manual da v0.2, substituída pelo pareamento.
    /// Aceita na leitura para não quebrar arquivos antigos; nunca gravada.
    #[serde(default, rename = "secret", skip_serializing)]
    pub legacy_secret: Option<String>,
}

/// Parâmetros do modo host (computador principal).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Endereço TCP preferido. Se a porta estiver ocupada, o host usa a
    /// próxima livre e a anuncia pela descoberta.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// Telas vizinhas: qual cliente fica em qual borda desta tela.
    #[serde(default)]
    pub neighbors: Vec<Neighbor>,
    /// Sobrescreve a resolução detectada (útil com múltiplos monitores).
    #[serde(default)]
    pub screen: Option<ScreenSize>,
    /// Iniciar o host ao abrir a interface.
    #[serde(default)]
    pub autostart: bool,
    /// Clientes pareados.
    #[serde(default)]
    pub paired: Vec<PairedClient>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            neighbors: Vec::new(),
            screen: None,
            autostart: false,
            paired: Vec::new(),
        }
    }
}

/// Um cliente posicionado em uma borda da tela do servidor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Neighbor {
    pub name: String,
    pub edge: Edge,
}

/// Cliente pareado com este host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedClient {
    pub id: String,
    pub name: String,
    /// Chave de pareamento em hexadecimal.
    pub key: String,
}

/// Host com o qual este cliente está pareado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedHost {
    pub id: String,
    pub name: String,
    /// Chave de pareamento em hexadecimal.
    pub key: String,
    /// Último endereço `ip:porta` em que o host foi encontrado.
    #[serde(default)]
    pub address: Option<String>,
}

/// Parâmetros do modo cliente (computador controlado).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    /// Endereço fixo do host (`ip` ou `ip:porta`). Normalmente vazio: o host
    /// é encontrado pela descoberta automática.
    #[serde(default)]
    pub server: Option<String>,
    /// Intervalo entre tentativas de reconexão, em segundos.
    #[serde(default = "default_reconnect")]
    pub reconnect_secs: u64,
    /// Conectar ao host pareado ao abrir a interface.
    #[serde(default = "default_true")]
    pub autostart: bool,
    /// Host pareado.
    #[serde(default)]
    pub host: Option<PairedHost>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self { server: None, reconnect_secs: default_reconnect(), autostart: true, host: None }
    }
}

/// Descoberta automática na rede local.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkConfig {
    #[serde(default = "default_true")]
    pub discovery: bool,
    /// Porta UDP de descoberta (igual em todos os computadores).
    #[serde(default = "default_discovery_port")]
    pub discovery_port: u16,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self { discovery: true, discovery_port: DEFAULT_DISCOVERY_PORT }
    }
}

/// Área de transferência compartilhada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardConfig {
    /// Compartilhar o que é copiado (texto e imagens) entre os computadores.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self { enabled: true }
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
    /// Host: dispositivo enviado ao cliente — o microfone (ver [`DeviceSelector`]).
    #[serde(default = "default_device")]
    pub capture: String,
    /// Host: onde o áudio do cliente é reproduzido — o fone.
    #[serde(default = "default_device")]
    pub playback: String,
    /// Cliente: dispositivo enviado ao host — normalmente o som do sistema.
    #[serde(default = "default_client_capture")]
    pub client_capture: String,
    /// Cliente: onde o microfone do host é reproduzido. `"auto"` usa um cabo
    /// virtual (microfone do Discord) se houver e, se não, não reproduz.
    #[serde(default = "default_client_playback")]
    pub client_playback: String,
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
            client_capture: default_client_capture(),
            client_playback: default_client_playback(),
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
fn default_discovery_port() -> u16 {
    DEFAULT_DISCOVERY_PORT
}
fn default_device() -> String {
    "default".into()
}
fn default_client_capture() -> String {
    if cfg!(windows) { "loopback" } else { "default" }.into()
}
fn default_client_playback() -> String {
    "auto".into()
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
        if !self.id.is_empty() && !is_device_id(&self.id) {
            return Err(Error::Config("`id` deve ter 32 caracteres hexadecimais".into()));
        }
        for p in &self.server.paired {
            SharedKey::from_hex(&p.key)
                .map_err(|e| Error::Config(format!("chave do cliente pareado \"{}\": {e}", p.name)))?;
        }
        if let Some(h) = &self.client.host {
            SharedKey::from_hex(&h.key)
                .map_err(|e| Error::Config(format!("chave do host pareado \"{}\": {e}", h.name)))?;
        }
        let mut edges = HashSet::new();
        for n in &self.server.neighbors {
            if !edges.insert(n.edge) {
                return Err(Error::Config(format!("mais de um vizinho na borda {:?}", n.edge)));
            }
        }
        if !(10..=500).contains(&self.audio.target_latency_ms) {
            return Err(Error::Config("`target_latency_ms` deve estar entre 10 e 500".into()));
        }
        for device in [
            &self.audio.capture,
            &self.audio.playback,
            &self.audio.client_capture,
            &self.audio.client_playback,
        ] {
            device.parse::<DeviceSelector>()?;
        }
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

    /// Configuração nova, com valores padrão e identificador gerado.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            id: new_device_id(),
            role: None,
            server: ServerConfig::default(),
            client: ClientConfig::default(),
            audio: AudioConfig::default(),
            network: NetworkConfig::default(),
            clipboard: ClipboardConfig::default(),
            legacy_secret: None,
        }
    }

    /// Gera o identificador do dispositivo se ainda não houver um.
    /// Retorna `true` se a configuração mudou (e deve ser gravada).
    pub fn ensure_id(&mut self) -> bool {
        let changed = self.id.is_empty() || self.legacy_secret.is_some();
        if self.id.is_empty() {
            self.id = new_device_id();
        }
        self.legacy_secret = None;
        changed
    }

    /// Chave de pareamento de um cliente, pelo identificador.
    pub fn paired_client_key(&self, id: &str) -> Option<SharedKey> {
        self.server.paired.iter().find(|p| p.id == id).and_then(|p| SharedKey::from_hex(&p.key).ok())
    }

    /// Papel a iniciar em segundo plano: o lembrado ou, em arquivos sem
    /// `role`, o deduzido dos pareamentos (só um dos lados pareado).
    pub fn effective_role(&self) -> Option<Role> {
        self.role.or(match (self.server.paired.is_empty(), self.client.host.is_some()) {
            (true, true) => Some(Role::Client),
            (false, false) => Some(Role::Host),
            _ => None,
        })
    }

    /// Como um serviço em execução deve reagir a uma configuração nova.
    pub fn reload_kind(&self, new: &Config) -> ReloadKind {
        if self == new {
            return ReloadKind::None;
        }
        let mut a = self.clone();
        let mut b = new.clone();
        for c in [&mut a, &mut b] {
            c.server.neighbors.clear();
            c.server.paired.clear();
            // O endereço lembrado do host é gravado pelo próprio cliente.
            if let Some(h) = c.client.host.as_mut() {
                h.address = None;
            }
        }
        if a == b {
            ReloadKind::Live
        } else {
            ReloadKind::Restart
        }
    }

    /// Registra (ou atualiza) um cliente pareado.
    pub fn add_paired_client(&mut self, client: PairedClient) {
        self.server.paired.retain(|p| p.id != client.id);
        self.server.paired.push(client);
    }

    /// Gera um arquivo de configuração comentado para o papel indicado.
    pub fn template(role: TemplateRole, name: &str) -> String {
        let id = new_device_id();
        let role_name = match role {
            TemplateRole::Server => "host",
            TemplateRole::Client => "client",
        };
        let common = format!(
            r#"name = "{name}"
id = "{id}"   # gerado automaticamente; não copie para outro computador
role = "{role_name}"   # o que `multidesk start` inicia em segundo plano
"#
        );
        match role {
            TemplateRole::Server => format!(
                r#"# multidesk — computador PRINCIPAL (teclado, mouse e headset físicos)
{common}
[server]
# Os clientes são pareados com o código de 6 dígitos exibido pelo host
# (`multidesk server` mostra o código no terminal).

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
capture = "default"   # microfone enviado ao cliente
playback = "default"  # fone onde se ouve o áudio do cliente
target_latency_ms = 40
"#
            ),
            TemplateRole::Client => format!(
                r#"# multidesk — computador SECUNDÁRIO (ex.: notebook com Discord)
{common}
# Pareie com `multidesk pair` (digite o código exibido no host).

[audio]
enabled = true
# Áudio do sistema deste computador enviado ao fone do principal.
# "loopback" captura a saída padrão (Windows/WASAPI).
client_capture = "loopback"
# Microfone do principal reproduzido aqui. "auto" usa um cabo virtual
# (ex.: "CABLE Input" do VB-Audio) se houver; no Discord, escolha
# "CABLE Output" como microfone. "none" não reproduz; "default" toca nos
# alto-falantes.
client_playback = "auto"
target_latency_ms = 40
"#
            ),
        }
    }
}

/// Verifica o formato de um identificador de dispositivo.
pub fn is_device_id(id: &str) -> bool {
    id.len() == DEVICE_ID_LEN * 2 && id.chars().all(|c| c.is_ascii_hexdigit())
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

/// Papel deste computador.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Computador principal (teclado, mouse e headset físicos).
    Host,
    /// Computador controlado pelo host.
    Client,
}

impl Role {
    /// Nome exibido ao usuário.
    pub fn label(self) -> &'static str {
        match self {
            Role::Host => "host",
            Role::Client => "cliente",
        }
    }
}

impl FromStr for Role {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "host" | "server" => Ok(Role::Host),
            "client" | "cliente" => Ok(Role::Client),
            other => Err(Error::Config(format!("papel desconhecido: {other:?}"))),
        }
    }
}

/// Efeito de uma mudança de configuração sobre um serviço em execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadKind {
    /// Nada relevante mudou.
    None,
    /// Só layout ou pareamentos: aplicado sem reiniciar.
    Live,
    /// Áudio, rede, papel etc.: o serviço precisa reiniciar.
    Restart,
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
/// - `"auto"`: na reprodução, o primeiro cabo de áudio virtual encontrado
///   (ver [`virtual_cable`]); sem cabo, nada é reproduzido. Na captura,
///   equivale a `"default"`.
/// - `"none"`: não usar esta direção do áudio.
/// - `"loopback"` ou `"loopback:<nome>"`: captura do que está tocando em uma
///   saída (suportado nativamente no Windows via WASAPI).
/// - qualquer outro texto: primeiro dispositivo cujo nome contém o texto
///   (sem diferenciar maiúsculas/minúsculas).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceSelector {
    Default,
    Auto,
    None,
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
        if s.eq_ignore_ascii_case("auto") {
            return Ok(Self::Auto);
        }
        if s.eq_ignore_ascii_case("none") {
            return Ok(Self::None);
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

/// Trechos de nome que identificam saídas de cabos de áudio virtuais, em
/// ordem de preferência. Tocar o microfone do host nelas faz o som aparecer
/// como microfone para outros programas (ex.: "CABLE Output" no Discord).
const VIRTUAL_CABLES: &[&str] = &[
    "cable input",   // VB-Audio Virtual Cable
    "cable-a input", // VB-Audio Cable A/B
    "cable-b input",
    "voicemeeter input", // VoiceMeeter
    "voicemeeter aux input",
    "virtual audio cable", // VAC (Muzychenko)
    "line 1",
    "multidesk", // sink nulo criado no Linux (`module-null-sink sink_name=multidesk`)
];

/// Nome do lado de gravação (o "microfone") de um cabo virtual a partir do
/// nome da saída: "CABLE Input (VB-Audio…)" → "CABLE Output (VB-Audio…)".
/// Cabos que usam o mesmo nome nos dois lados ficam como estão.
pub fn cable_recording_side(output: &str) -> String {
    match output.to_lowercase().find("input") {
        Some(i) if output.is_char_boundary(i) && output.is_char_boundary(i + 5) => {
            format!("{}Output{}", &output[..i], &output[i + 5..])
        }
        _ => output.to_string(),
    }
}

/// Escolhe, entre os nomes das saídas de áudio, o cabo virtual a usar.
pub fn virtual_cable<'a>(outputs: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let outputs: Vec<&str> = outputs.into_iter().collect();
    VIRTUAL_CABLES
        .iter()
        .find_map(|needle| outputs.iter().find(|name| name.to_lowercase().contains(needle)).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_selectors_parse() {
        assert_eq!("AUTO".parse::<DeviceSelector>().unwrap(), DeviceSelector::Auto);
        assert_eq!(" none ".parse::<DeviceSelector>().unwrap(), DeviceSelector::None);
        assert_eq!("Fone".parse::<DeviceSelector>().unwrap(), DeviceSelector::Named("Fone".into()));
    }

    #[test]
    fn virtual_cable_prefers_vb_cable_and_ignores_real_devices() {
        let outputs = [
            "Alto-falantes (Realtek(R) Audio)",
            "Voicemeeter Input (VB-Audio)",
            "CABLE Input (VB-Audio Virtual Cable)",
        ];
        assert_eq!(virtual_cable(outputs), Some("CABLE Input (VB-Audio Virtual Cable)"));
        assert_eq!(virtual_cable(["Alto-falantes (Realtek(R) Audio)", "Fones de ouvido (USB)"]), None);
    }

    #[test]
    fn cable_recording_side_maps_input_to_output() {
        assert_eq!(
            cable_recording_side("CABLE Input (VB-Audio Virtual Cable)"),
            "CABLE Output (VB-Audio Virtual Cable)"
        );
        assert_eq!(
            cable_recording_side("Voicemeeter Input (VB-Audio Voicemeeter VAIO)"),
            "Voicemeeter Output (VB-Audio Voicemeeter VAIO)"
        );
        assert_eq!(cable_recording_side("Line 1 (Virtual Audio Cable)"), "Line 1 (Virtual Audio Cable)");
    }

    #[test]
    fn old_files_get_client_audio_defaults() {
        // Arquivos da v0.3.0 só tinham capture/playback, usados pelos dois papéis.
        let cfg = Config::from_toml_str(
            "name = \"notebook\"\n[audio]\ncapture = \"default\"\nplayback = \"default\"\n",
        )
        .unwrap();
        assert_eq!(cfg.audio.client_playback, "auto");
        assert_eq!(cfg.audio.client_capture, default_client_capture());
    }

    #[test]
    fn example_config_parses() {
        let text = include_str!("../../../config/multidesk.example.toml");
        let cfg = Config::from_toml_str(text).unwrap();
        assert!(cfg.legacy_secret.is_none());
        assert_eq!(cfg.audio.port, 0);
        assert!(cfg.network.discovery);
        assert!(cfg.client.host.is_none());
        assert_eq!(cfg.audio.client_playback, "auto");
    }

    #[test]
    fn server_template_parses() {
        let text = Config::template(TemplateRole::Server, "desktop");
        let cfg = Config::from_toml_str(&text).unwrap();
        assert_eq!(cfg.name, "desktop");
        assert_eq!(cfg.role, Some(Role::Host));
        assert!(is_device_id(&cfg.id));
        assert_eq!(cfg.server.neighbors[0].edge, Edge::Right);
        assert_eq!(cfg.server.listen.port(), DEFAULT_CONTROL_PORT);
        assert_eq!(cfg.audio.port, 0);
        assert!(cfg.network.discovery);
    }

    #[test]
    fn client_template_parses() {
        let text = Config::template(TemplateRole::Client, "notebook");
        let cfg = Config::from_toml_str(&text).unwrap();
        assert_eq!(cfg.role, Some(Role::Client));
        assert!(cfg.client.host.is_none());
        assert!(cfg.client.autostart);
        assert_eq!(
            cfg.audio.client_capture.parse::<DeviceSelector>().unwrap(),
            DeviceSelector::Loopback(None)
        );
        assert_eq!(cfg.audio.client_playback.parse::<DeviceSelector>().unwrap(), DeviceSelector::Auto);
    }

    #[test]
    fn rejects_duplicate_edges_and_bad_keys() {
        let dup = "name='a'\n[[server.neighbors]]\nname='b'\nedge='left'\n[[server.neighbors]]\nname='c'\nedge='left'\n";
        assert!(Config::from_toml_str(dup).is_err());
        let bad = "name='a'\n[[server.paired]]\nid='x'\nname='nb'\nkey='123'\n";
        assert!(Config::from_toml_str(bad).is_err());
        assert!(Config::from_toml_str("name='a'\nid='zz'\n").is_err());
    }

    #[test]
    fn legacy_secret_is_accepted_and_dropped() {
        let mut cfg = Config::from_toml_str(&format!("name='a'\nsecret='{}'\n", "ab".repeat(32))).unwrap();
        assert!(cfg.ensure_id());
        assert!(is_device_id(&cfg.id));
        let text = toml::to_string(&cfg).unwrap();
        assert!(!text.contains("secret"));
        assert!(!cfg.ensure_id());
    }

    #[test]
    fn paired_clients_are_replaced_by_id() {
        let mut cfg = Config::new("desktop");
        let key = SharedKey::generate().to_hex();
        cfg.add_paired_client(PairedClient { id: "1".into(), name: "nb".into(), key: key.clone() });
        cfg.add_paired_client(PairedClient { id: "1".into(), name: "notebook".into(), key });
        assert_eq!(cfg.server.paired.len(), 1);
        assert_eq!(cfg.server.paired[0].name, "notebook");
        assert!(cfg.paired_client_key("1").is_some());
        assert!(cfg.paired_client_key("2").is_none());
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let mut cfg = Config::new("desktop");
        cfg.client.host = Some(PairedHost {
            id: new_device_id(),
            name: "pc".into(),
            key: SharedKey::generate().to_hex(),
            address: Some("192.168.0.10:24800".into()),
        });
        let dir = std::env::temp_dir().join(format!("multidesk-test-{}", std::process::id()));
        let path = dir.join(CONFIG_FILE);
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), cfg);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn role_is_remembered_and_inferred() {
        let mut cfg = Config::new("pc");
        assert_eq!(cfg.effective_role(), None);
        cfg.client.host = Some(PairedHost {
            id: new_device_id(),
            name: "desktop".into(),
            key: SharedKey::generate().to_hex(),
            address: None,
        });
        assert_eq!(cfg.effective_role(), Some(Role::Client));
        cfg.add_paired_client(PairedClient {
            id: "1".into(),
            name: "nb".into(),
            key: SharedKey::generate().to_hex(),
        });
        // Pareado dos dois lados: ambíguo sem papel lembrado.
        assert_eq!(cfg.effective_role(), None);
        cfg.role = Some(Role::Host);
        assert_eq!(cfg.effective_role(), Some(Role::Host));

        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("role = \"host\""));
        assert_eq!(Config::from_toml_str(&text).unwrap().role, Some(Role::Host));
        // Sem papel, a chave nem aparece (arquivos antigos continuam iguais).
        assert!(!toml::to_string(&Config::new("x")).unwrap().contains("role"));
        assert_eq!("server".parse::<Role>().unwrap(), Role::Host);
        assert_eq!("Cliente".parse::<Role>().unwrap(), Role::Client);
        assert!("x".parse::<Role>().is_err());
    }

    #[test]
    fn reload_kind_separates_live_changes_from_restarts() {
        let old = Config::new("desktop");
        assert_eq!(old.reload_kind(&old.clone()), ReloadKind::None);

        let mut layout = old.clone();
        layout.server.neighbors.push(Neighbor { name: "nb".into(), edge: Edge::Right });
        layout.add_paired_client(PairedClient {
            id: "1".into(),
            name: "nb".into(),
            key: SharedKey::generate().to_hex(),
        });
        assert_eq!(old.reload_kind(&layout), ReloadKind::Live);

        let mut audio = old.clone();
        audio.audio.capture = "Headset".into();
        assert_eq!(old.reload_kind(&audio), ReloadKind::Restart);

        let mut role = old.clone();
        role.role = Some(Role::Client);
        assert_eq!(old.reload_kind(&role), ReloadKind::Restart);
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
