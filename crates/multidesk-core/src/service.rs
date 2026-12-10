//! Controle do serviço em segundo plano (`multidesk start` / `stop`).
//!
//! O processo que roda o host ou o cliente abre um socket TCP em
//! `127.0.0.1` numa porta qualquer e grava, ao lado da configuração, o
//! arquivo [`SERVICE_FILE`] com o PID, a porta e um token aleatório. Quem
//! quiser consultar ou parar o serviço (a CLI ou a interface) lê esse
//! arquivo e envia uma linha `"<token> <comando>"`. O token impede que
//! outros usuários da máquina parem o serviço; o arquivo fica na pasta de
//! configuração do próprio usuário.
//!
//! O arquivo também serve de trava: se o serviço registrado responde, um
//! segundo serviço não é iniciado. Um arquivo que sobrou de um processo
//! encerrado à força simplesmente não responde e é ignorado.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::config::Role;
use crate::{Error, Result};

/// Arquivo de registro do serviço, ao lado do `multidesk.toml`.
pub const SERVICE_FILE: &str = "multidesk.service";
/// Log do serviço em segundo plano, ao lado do `multidesk.toml`.
pub const LOG_FILE: &str = "multidesk.log";

/// Tempo máximo de uma consulta ao serviço.
const REQUEST_TIMEOUT: Duration = Duration::from_millis(800);
/// Tamanho máximo de uma linha de pedido.
const MAX_LINE: usize = 256;

/// Caminho do arquivo de registro para uma configuração.
pub fn service_file(config_path: &Path) -> PathBuf {
    sibling(config_path, SERVICE_FILE)
}

/// Caminho do log do serviço para uma configuração.
pub fn log_file(config_path: &Path) -> PathBuf {
    sibling(config_path, LOG_FILE)
}

fn sibling(config_path: &Path, name: &str) -> PathBuf {
    match config_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(name),
        _ => PathBuf::from(name),
    }
}

/// Conteúdo do arquivo de registro.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceInfo {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub role: Role,
    /// Início do serviço (segundos desde 1970).
    pub started: u64,
}

impl ServiceInfo {
    fn load(path: &Path) -> Option<Self> {
        toml::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string(self).map_err(|e| Error::Config(e.to_string()))?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, text)?;
        Ok(())
    }
}

/// Comandos aceitos pelo serviço.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Status,
    Stop,
}

/// Estado informado por um serviço em execução.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceStatus {
    pub pid: u32,
    pub role: Role,
    pub started: u64,
}

/// Interpreta uma linha de pedido; `None` se o token não confere.
fn parse_request(line: &str, token: &str) -> Option<Command> {
    let (got, cmd) = line.trim().split_once(' ')?;
    if !constant_time_eq(got.as_bytes(), token.as_bytes()) {
        return None;
    }
    match cmd.trim() {
        "status" => Some(Command::Status),
        "stop" => Some(Command::Stop),
        _ => None,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn role_word(role: Role) -> &'static str {
    match role {
        Role::Host => "host",
        Role::Client => "client",
    }
}

/// Envia um comando ao serviço registrado em `path` e devolve a resposta.
async fn request(path: &Path, command: &str) -> Option<(ServiceInfo, String)> {
    let info = ServiceInfo::load(path)?;
    let exchange = async {
        let mut stream = TcpStream::connect(("127.0.0.1", info.port)).await.ok()?;
        stream.write_all(format!("{} {command}\n", info.token).as_bytes()).await.ok()?;
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).await.ok()?;
        Some(reply)
    };
    let reply = tokio::time::timeout(REQUEST_TIMEOUT, exchange).await.ok()??;
    Some((info, reply.trim().to_string()))
}

/// Consulta o serviço registrado; `None` se nenhum estiver respondendo.
pub async fn query(path: &Path) -> Option<ServiceStatus> {
    let (info, reply) = request(path, "status").await?;
    let mut words = reply.split_whitespace();
    if words.next() != Some("ok") {
        return None;
    }
    let role = words.next()?.parse().ok()?;
    let pid = words.next()?.parse().ok()?;
    Some(ServiceStatus { pid, role, started: info.started })
}

/// Pede ao serviço que pare e espera ele sair (até `wait`).
/// Retorna `true` se havia um serviço e ele parou.
pub async fn stop(path: &Path, wait: Duration) -> bool {
    match request(path, "stop").await {
        Some((_, reply)) if reply == "ok" => {}
        _ => return false,
    }
    let deadline = tokio::time::Instant::now() + wait;
    while tokio::time::Instant::now() < deadline {
        if query(path).await.is_none() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    query(path).await.is_none()
}

/// Lado do serviço: socket de controle e arquivo de registro.
///
/// O arquivo é apagado ao descartar o valor (se ainda for deste processo).
#[derive(Debug)]
pub struct ControlServer {
    listener: TcpListener,
    path: PathBuf,
    info: std::sync::Mutex<ServiceInfo>,
}

impl ControlServer {
    /// Registra este processo como o serviço da configuração. Falha se já
    /// houver outro serviço respondendo.
    pub async fn bind(path: PathBuf, role: Role) -> Result<Self> {
        if let Some(other) = query(&path).await {
            return Err(Error::Config(format!(
                "o multidesk já está rodando em segundo plano como {} (PID {})",
                other.role.label(),
                other.pid
            )));
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let mut token = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut token);
        let info = ServiceInfo {
            pid: std::process::id(),
            port: listener.local_addr()?.port(),
            token: hex::encode(token),
            role,
            started: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        };
        info.save(&path)?;
        Ok(Self { listener, path, info: std::sync::Mutex::new(info) })
    }

    /// Atualiza o papel anunciado (após recarregar a configuração).
    pub fn set_role(&self, role: Role) -> Result<()> {
        let mut info = self.info.lock().unwrap_or_else(|e| e.into_inner());
        if info.role != role {
            info.role = role;
            info.save(&self.path)?;
        }
        Ok(())
    }

    /// Atende consultas até receber `stop`.
    pub async fn run_until_stop(&self) {
        loop {
            let Ok((stream, _)) = self.listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            if self.handle(stream).await == Some(Command::Stop) {
                return;
            }
        }
    }

    async fn handle(&self, stream: TcpStream) -> Option<Command> {
        let (read, mut write) = stream.into_split();
        let mut line = String::new();
        let mut reader = BufReader::new(read).take(MAX_LINE as u64);
        tokio::time::timeout(REQUEST_TIMEOUT, reader.read_line(&mut line)).await.ok()?.ok()?;
        let (token, role, pid) = {
            let info = self.info.lock().unwrap_or_else(|e| e.into_inner());
            (info.token.clone(), info.role, info.pid)
        };
        let command = parse_request(&line, &token);
        let reply = match command {
            Some(Command::Status) => format!("ok {} {pid}\n", role_word(role)),
            Some(Command::Stop) => "ok\n".to_string(),
            None => "erro\n".to_string(),
        };
        let _ = write.write_all(reply.as_bytes()).await;
        let _ = write.shutdown().await;
        command
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        let token = self.info.lock().map(|i| i.token.clone()).unwrap_or_default();
        if ServiceInfo::load(&self.path).is_some_and(|i| i.token == token) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("multidesk-service-{}-{name}", std::process::id()))
            .join(SERVICE_FILE)
    }

    #[test]
    fn files_live_next_to_the_config() {
        let cfg = Path::new("/home/u/.config/multidesk/multidesk.toml");
        assert_eq!(service_file(cfg), Path::new("/home/u/.config/multidesk/multidesk.service"));
        assert_eq!(log_file(cfg), Path::new("/home/u/.config/multidesk/multidesk.log"));
        assert_eq!(service_file(Path::new("multidesk.toml")), Path::new("multidesk.service"));
    }

    #[test]
    fn requests_need_the_token() {
        assert_eq!(parse_request("abc status\n", "abc"), Some(Command::Status));
        assert_eq!(parse_request("abc stop", "abc"), Some(Command::Stop));
        assert_eq!(parse_request("abd stop", "abc"), None);
        assert_eq!(parse_request("stop", "abc"), None);
        assert_eq!(parse_request("abc reboot", "abc"), None);
    }

    #[tokio::test]
    async fn status_stop_and_single_instance() {
        let path = temp_path("cycle");
        assert!(query(&path).await.is_none());

        let server = ControlServer::bind(path.clone(), Role::Host).await.unwrap();
        let serving = tokio::spawn(async move {
            server.run_until_stop().await;
            server
        });

        let status = query(&path).await.unwrap();
        assert_eq!(status.role, Role::Host);
        assert_eq!(status.pid, std::process::id());
        assert!(ControlServer::bind(path.clone(), Role::Client).await.is_err());

        // Token errado não para o serviço.
        let mut info = ServiceInfo::load(&path).unwrap();
        let real = info.clone();
        info.token = "00".repeat(16);
        info.save(&path).unwrap();
        assert!(!stop(&path, Duration::from_millis(200)).await);
        real.save(&path).unwrap();

        assert!(stop(&path, Duration::from_secs(2)).await || serving.is_finished());
        let server = serving.await.unwrap();
        drop(server);
        assert!(!path.exists());
        assert!(query(&path).await.is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn stale_file_is_ignored() {
        let path = temp_path("stale");
        ServiceInfo { pid: 1, port: 1, token: "x".into(), role: Role::Client, started: 0 }
            .save(&path)
            .unwrap();
        assert!(query(&path).await.is_none());
        let server = ControlServer::bind(path.clone(), Role::Client).await.unwrap();
        assert_eq!(ServiceInfo::load(&path).unwrap().pid, std::process::id());
        drop(server);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
