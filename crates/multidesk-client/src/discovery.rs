//! Busca de hosts na rede local (lado cliente da descoberta).

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use multidesk_core::discovery::{DiscoveryMessage, HostInfo, MAX_DATAGRAM};
use multidesk_core::{DEFAULT_CONTROL_PORT, PROTOCOL_VERSION};
use tokio::net::UdpSocket;

/// Um host que respondeu à descoberta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundHost {
    pub info: HostInfo,
    /// Endereço TCP para conectar (IP de origem da resposta + porta anunciada).
    pub addr: SocketAddr,
}

impl FoundHost {
    /// O host fala a mesma versão de protocolo que este cliente?
    pub fn compatible(&self) -> bool {
        self.info.version == PROTOCOL_VERSION
    }
}

/// Envia sondas em broadcast e coleta as respostas por `wait`.
///
/// Usa o broadcast global e o de cada interface IPv4 (no Windows o global
/// costuma sair por uma interface só). Também sonda o próprio computador,
/// útil para testes.
pub async fn discover(port: u16, wait: Duration) -> std::io::Result<Vec<FoundHost>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.set_broadcast(true)?;
    let probe = DiscoveryMessage::probe().encode();

    let mut targets = vec![Ipv4Addr::BROADCAST, Ipv4Addr::LOCALHOST];
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if let Some(b) = v4.broadcast {
                    if !v4.ip.is_loopback() && !targets.contains(&b) {
                        targets.push(b);
                    }
                }
            }
        }
    }
    for ip in &targets {
        if let Err(e) = socket.send_to(&probe, (*ip, port)).await {
            tracing::trace!(%ip, %e, "falha ao enviar sonda");
        }
    }

    let mut found: BTreeMap<String, FoundHost> = BTreeMap::new();
    let mut buf = [0u8; MAX_DATAGRAM];
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let recv = tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await;
        let (len, from) = match recv {
            Err(_) => break,
            Ok(Ok(r)) => r,
            // Erros de ICMP de sondas anteriores (comuns no Windows) são ignorados.
            Ok(Err(_)) => continue,
        };
        if let Some(DiscoveryMessage::Announce(info)) = DiscoveryMessage::decode(&buf[..len]) {
            let addr = SocketAddr::new(from.ip(), info.port);
            // Prefere um endereço da rede local ao loopback do próprio computador.
            let keep_existing = found
                .get(&info.device_id)
                .is_some_and(|f| !f.addr.ip().is_loopback() && from.ip().is_loopback());
            if !keep_existing {
                found.insert(info.device_id.clone(), FoundHost { info, addr });
            }
        }
    }
    let mut hosts: Vec<FoundHost> = found.into_values().collect();
    hosts.sort_by(|a, b| a.info.name.cmp(&b.info.name));
    Ok(hosts)
}

/// Completa um endereço digitado pelo usuário com a porta padrão.
///
/// `"192.168.0.10"` → `"192.168.0.10:24800"`; `"fe80::1"` → `"[fe80::1]:24800"`;
/// endereços que já têm porta (ou nomes com porta) ficam como estão.
pub fn with_default_port(input: &str) -> String {
    let input = input.trim();
    if input.parse::<SocketAddr>().is_ok() {
        return input.to_string();
    }
    match input.parse::<IpAddr>() {
        Ok(ip) => SocketAddr::new(ip, DEFAULT_CONTROL_PORT).to_string(),
        Err(_) if input.contains(':') => input.to_string(),
        Err(_) => format!("{input}:{DEFAULT_CONTROL_PORT}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_port_is_added_only_when_missing() {
        assert_eq!(with_default_port("192.168.0.10"), "192.168.0.10:24800");
        assert_eq!(with_default_port(" 192.168.0.10:9000 "), "192.168.0.10:9000");
        assert_eq!(with_default_port("fe80::1"), "[fe80::1]:24800");
        assert_eq!(with_default_port("desktop.local"), "desktop.local:24800");
        assert_eq!(with_default_port("desktop.local:9000"), "desktop.local:9000");
    }

    #[tokio::test]
    async fn discovers_a_responder_on_localhost() {
        let responder = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = responder.local_addr().unwrap().port();
        let info =
            HostInfo { version: PROTOCOL_VERSION, device_id: "x".into(), name: "pc".into(), port: 4242 };
        let announce = DiscoveryMessage::Announce(info.clone()).encode();
        tokio::spawn(async move {
            let mut buf = [0u8; MAX_DATAGRAM];
            loop {
                let (len, from) = responder.recv_from(&mut buf).await.unwrap();
                if DiscoveryMessage::decode(&buf[..len]) == Some(DiscoveryMessage::probe()) {
                    responder.send_to(&announce, from).await.unwrap();
                }
            }
        });
        let hosts = discover(port, Duration::from_millis(400)).await.unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].info, info);
        assert_eq!(hosts[0].addr.port(), 4242);
        assert!(hosts[0].compatible());
    }
}
