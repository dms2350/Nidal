//! IP que usa cada VM en una red puente: la da el router, así que Nidal la aprende escuchando
//! los ARP del host (toda VM con red los envía al arrancar y cada pocos minutos con tráfico).

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

/// MAC (minúsculas, con `:`) → IPv4 vista por última vez.
// shortcut: el mapa vive en memoria; tras reiniciar nidal-server queda vacío hasta el siguiente ARP
// de cada VM. Si molesta, guardarlo en la DB.
pub type ArpTable = Arc<Mutex<HashMap<String, Ipv4Addr>>>;

const ETH_P_ARP: u16 = 0x0806;

/// Remitente de un paquete ARP Ethernet/IPv4 (cabecera ARP sin la de enlace), si es una IP útil.
pub fn parse(pkt: &[u8]) -> Option<(String, Ipv4Addr)> {
    // htype=1 (Ethernet), ptype=0x0800 (IPv4), hlen=6, plen=4.
    if pkt.len() < 28 || pkt[0..6] != [0, 1, 8, 0, 6, 4] {
        return None;
    }
    let mac = pkt[8..14]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":");
    let ip = Ipv4Addr::new(pkt[14], pkt[15], pkt[16], pkt[17]);
    // 0.0.0.0: sondeo de conflicto (RFC 5227); 169.254/16: sin DHCP todavía.
    (!ip.is_unspecified() && !ip.is_link_local() && !ip.is_broadcast()).then_some((mac, ip))
}

/// Hilo que llena `table` con los ARP de todas las interfaces. Necesita CAP_NET_RAW: sin ella
/// solo lo registra y la web muestra «esperando tráfico de la VM».
pub fn spawn(table: ArpTable) {
    std::thread::Builder::new()
        .name("nidal-arp".into())
        .spawn(move || {
            if let Err(e) = listen(&table) {
                tracing::warn!("no se pueden ver las IP de las VMs en modo puente: {e}");
            }
        })
        .ok();
}

fn listen(table: &ArpTable) -> std::io::Result<()> {
    // SAFETY: llamadas libc con argumentos válidos; el descriptor se usa solo en este hilo.
    let fd = unsafe {
        libc::socket(
            libc::AF_PACKET,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            i32::from(ETH_P_ARP.to_be()),
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buf = [0u8; 128];
    loop {
        // SAFETY: `buf` es válido para `buf.len()` bytes.
        let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if let Some((mac, ip)) = parse(&buf[..n as usize]) {
            table.lock().unwrap().insert(mac, ip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arp(sha: [u8; 6], spa: [u8; 4]) -> Vec<u8> {
        let mut p = vec![0, 1, 8, 0, 6, 4, 0, 1];
        p.extend(sha);
        p.extend(spa);
        p.extend([0; 6]);
        p.extend([192, 168, 1, 1]);
        p
    }

    #[test]
    fn reads_sender_mac_and_ip() {
        let p = arp([0x52, 0x54, 0, 0xaa, 0xbb, 0x0c], [192, 168, 1, 57]);
        assert_eq!(
            parse(&p),
            Some(("52:54:00:aa:bb:0c".into(), Ipv4Addr::new(192, 168, 1, 57)))
        );
    }

    /// Como root: vacía la caché ARP y hace ping a la puerta de enlace; su respuesta debe verse.
    #[test]
    #[ignore = "necesita root y red"]
    fn hears_real_arp() {
        use std::process::Command;
        let route = Command::new("ip")
            .args(["-4", "route", "show", "default"])
            .output()
            .unwrap();
        let route = String::from_utf8(route.stdout).unwrap();
        let gw: Ipv4Addr = route.split_whitespace().nth(2).unwrap().parse().unwrap();
        let table = ArpTable::default();
        spawn(table.clone());
        std::thread::sleep(std::time::Duration::from_millis(200));
        Command::new("ip")
            .args(["neigh", "flush", "all"])
            .status()
            .unwrap();
        Command::new("ping")
            .args(["-c1", "-W1", &gw.to_string()])
            .status()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            table.lock().unwrap().values().any(|ip| *ip == gw),
            "{table:?}"
        );
    }

    #[test]
    fn ignores_probes_link_local_and_garbage() {
        let mac = [0x52, 0x54, 0, 1, 2, 3];
        assert_eq!(parse(&arp(mac, [0, 0, 0, 0])), None);
        assert_eq!(parse(&arp(mac, [169, 254, 3, 4])), None);
        assert_eq!(parse(&arp(mac, [10, 0, 0, 1])[..20]), None);
        let mut ipv6ish = arp(mac, [10, 0, 0, 1]);
        ipv6ish[3] = 0xdd;
        assert_eq!(parse(&ipv6ish), None);
    }
}
