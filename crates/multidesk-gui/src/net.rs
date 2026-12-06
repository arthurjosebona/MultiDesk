//! Endereços IP locais exibidos no topo da interface.

use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Intervalo entre atualizações da lista de IPs.
const REFRESH: Duration = Duration::from_secs(5);

/// Um endereço de uma interface de rede.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalIp {
    pub ip: IpAddr,
    pub interface: String,
}

/// Lista de IPs locais com atualização periódica.
#[derive(Debug, Default)]
pub struct LocalIps {
    ips: Vec<LocalIp>,
    refreshed: Option<Instant>,
}

impl LocalIps {
    /// Endereços atuais, atualizando-os se a lista estiver velha.
    pub fn get(&mut self) -> &[LocalIp] {
        if self.refreshed.is_none_or(|t| t.elapsed() >= REFRESH) {
            self.ips = discover();
            self.refreshed = Some(Instant::now());
        }
        &self.ips
    }
}

/// Endereços úteis para outro computador da rede local alcançar este.
///
/// Exclui loopback e IPv6 de enlace local; IPv4 vem primeiro, e endereços
/// privados (192.168.x, 10.x, 172.16-31.x) antes dos demais.
pub fn discover() -> Vec<LocalIp> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut ips: Vec<LocalIp> = ifaces
        .into_iter()
        .filter(|i| !i.is_loopback())
        .map(|i| LocalIp { ip: i.ip(), interface: i.name })
        .filter(|l| is_useful(l.ip))
        .collect();
    ips.sort_by_key(|l| (is_virtual(&l.interface), rank(l.ip), l.ip));
    ips.dedup_by(|a, b| a.ip == b.ip);
    tracing::trace!(?ips, "endereços locais");
    ips
}

fn is_useful(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => !v4.is_loopback() && !v4.is_unspecified() && !v4.is_link_local(),
        // fe80::/10 (enlace local) exige o índice da interface e confunde o usuário.
        IpAddr::V6(v6) => !v6.is_loopback() && !v6.is_unspecified() && (v6.segments()[0] & 0xffc0) != 0xfe80,
    }
}

/// Ordem de preferência: redes domésticas (192.168.x) primeiro, depois
/// 10.x, 172.16-31.x (comum em adaptadores virtuais), IPv4 público e IPv6.
fn rank(ip: IpAddr) -> u8 {
    match ip {
        IpAddr::V4(v4) => match v4.octets() {
            [192, 168, ..] => 0,
            [10, ..] => 1,
            _ if v4.is_private() => 2,
            _ => 3,
        },
        IpAddr::V6(_) => 4,
    }
}

/// Adaptadores virtuais (WSL, Hyper-V, VMs, Docker, VPNs) raramente são o
/// caminho entre dois computadores da mesma rede; ficam por último.
fn is_virtual(interface: &str) -> bool {
    const MARKERS: [&str; 13] = [
        "teredo",
        "vethernet",
        "wsl",
        "hyper-v",
        "virtualbox",
        "vmware",
        "vmnet",
        "docker",
        "br-",
        "virbr",
        "veth",
        "radmin",
        "hamachi",
    ];
    let name = interface.to_lowercase();
    MARKERS.iter().any(|m| name.contains(m))
}

/// Endereços para destacar na interface: IPv4 de adaptadores físicos.
///
/// Se não houver nenhum, cai para qualquer IPv4 e, por fim, para os dois
/// primeiros endereços da lista.
pub fn primary(ips: &[LocalIp]) -> Vec<LocalIp> {
    let pick = |f: &dyn Fn(&LocalIp) -> bool| ips.iter().filter(|i| f(i)).cloned().collect::<Vec<_>>();
    let physical = pick(&|i| i.ip.is_ipv4() && !is_virtual(&i.interface));
    if !physical.is_empty() {
        return physical;
    }
    let v4 = pick(&|i| i.ip.is_ipv4());
    if !v4.is_empty() {
        return v4;
    }
    ips.iter().take(2).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_ranks_addresses() {
        assert!(!is_useful("127.0.0.1".parse().unwrap()));
        assert!(!is_useful("169.254.10.1".parse().unwrap()));
        assert!(!is_useful("fe80::1".parse().unwrap()));
        assert!(is_useful("192.168.0.10".parse().unwrap()));
        assert!(is_useful("2001:db8::1".parse().unwrap()));
        assert!(rank("192.168.0.10".parse().unwrap()) < rank("8.8.8.8".parse().unwrap()));
        assert!(rank("8.8.8.8".parse().unwrap()) < rank("2001:db8::1".parse().unwrap()));
        assert!(rank("192.168.1.9".parse().unwrap()) < rank("172.18.176.1".parse().unwrap()));
        assert!(is_virtual("vEthernet (WSL (Hyper-V firewall))"));
        assert!(!is_virtual("Wi-Fi"));

        let ip = |a: &str, i: &str| LocalIp { ip: a.parse().unwrap(), interface: i.into() };
        let list = [ip("192.168.1.9", "Wi-Fi"), ip("2804::1", "Wi-Fi"), ip("172.18.0.1", "vEthernet (WSL)")];
        assert_eq!(primary(&list), vec![list[0].clone()]);
        assert_eq!(primary(&list[1..]), vec![list[2].clone()]);
    }
}
