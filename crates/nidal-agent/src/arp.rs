//! IP que usa cada VM en una red puente: la da el router, así que Nidal la aprende escuchando
//! los ARP del host (toda VM con red los envía al arrancar y cada pocos minutos con tráfico).

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// MAC (minúsculas, con `:`) → IPv4 vista por última vez.
pub type ArpTable = Arc<Mutex<HashMap<String, Ipv4Addr>>>;

/// Direcciones que se recuerdan. Una VM puede inventarse todas las MAC que quiera.
const MAX_SEEN: usize = 4096;

const ETH_P_ARP: u16 = 0x0806;
const ETH_P_ALL: u16 = 0x0003;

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

/// Apunta la IP y, si cambia, guarda el mapa en `file`: las VMs siguen encendidas aunque Nidal se
/// reinicie, y pueden tardar mucho en volver a enviar un ARP.
fn remember(table: &ArpTable, file: &Path, mac: String, ip: Ipv4Addr) {
    let mut t = table.lock().unwrap();
    // Se empieza de cero: las VMs de verdad vuelven a salir en cuanto envían otro ARP.
    if t.len() >= MAX_SEEN && !t.contains_key(&mac) {
        t.clear();
    }
    if t.insert(mac, ip) != Some(ip)
        && let Err(e) = std::fs::write(file, serde_json::json!(*t).to_string())
    {
        tracing::warn!("no se pudieron guardar las IP vistas: {e}");
    }
}

fn load(file: &Path) -> HashMap<String, Ipv4Addr> {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Hilo que llena `table` con los ARP de todas las interfaces, a partir de lo guardado en `file`.
/// Necesita CAP_NET_RAW: sin ella solo lo registra y la web muestra «esperando tráfico de la VM».
pub fn spawn(table: ArpTable, file: PathBuf) {
    *table.lock().unwrap() = load(&file);
    std::thread::Builder::new()
        .name("nidal-arp".into())
        .spawn(move || {
            if let Err(e) = listen(&table, &file) {
                tracing::warn!("no se pueden ver las IP de las VMs en modo puente: {e}");
            }
        })
        .ok();
}

fn listen(table: &ArpTable, file: &Path) -> std::io::Result<()> {
    // Con ETH_P_ARP solo llegarían los ARP a todos: el puente se queda antes con los que una VM
    // envía al router. ETH_P_ALL los ve en su tap; el filtro descarta el resto en el kernel.
    // SAFETY: llamadas libc con argumentos válidos; el descriptor se usa solo en este hilo.
    let fd = unsafe {
        libc::socket(
            libc::AF_PACKET,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            i32::from(ETH_P_ALL.to_be()),
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // A = protocolo del paquete; si es ARP se acepta entero y si no se descarta.
    let ins = |code: u32, jf, k| libc::sock_filter {
        code: code as u16,
        jt: 0,
        jf,
        k,
    };
    let mut filter = [
        ins(
            libc::BPF_LD | libc::BPF_H | libc::BPF_ABS,
            0,
            (libc::SKF_AD_OFF + libc::SKF_AD_PROTOCOL) as u32,
        ),
        ins(
            libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
            1,
            u32::from(ETH_P_ARP),
        ),
        ins(libc::BPF_RET | libc::BPF_K, 0, u32::MAX),
        ins(libc::BPF_RET | libc::BPF_K, 0, 0),
    ];
    let prog = libc::sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    // SAFETY: `prog` y `filter` viven durante la llamada; el kernel copia el filtro.
    let rc = unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_ATTACH_FILTER,
            (&raw const prog).cast(),
            size_of_val(&prog) as libc::socklen_t,
        )
    };
    if rc < 0 {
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
            remember(table, file, mac, ip);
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
        let tmp = tempfile::tempdir().unwrap();
        spawn(table.clone(), tmp.path().join("arp.json"));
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

    /// Como root: una VM que solo contesta al router (un ARP que no va a todos) también se ve.
    #[test]
    #[ignore = "necesita root y red"]
    fn hears_a_reply_that_the_bridge_forwards() {
        let ip = |args: &str| {
            std::process::Command::new("ip")
                .args(args.split(' '))
                .status()
                .unwrap()
        };
        let clean = || {
            for x in [
                "netns del nidalvm",
                "netns del nidalgw",
                "link del nidalarp",
            ] {
                ip(x);
            }
        };
        clean();
        for x in [
            "link add nidalarp type bridge",
            "link set nidalarp up",
            "netns add nidalvm",
            "netns add nidalgw",
        ] {
            assert!(ip(x).success(), "{x}");
        }
        for (ns, addr) in [("nidalvm", "10.99.99.2/24"), ("nidalgw", "10.99.99.1/24")] {
            for x in [
                format!("link add {ns} type veth peer name eth0 netns {ns}"),
                format!("link set {ns} master nidalarp up"),
                format!("-n {ns} addr add {addr} dev eth0"),
                format!("-n {ns} link set eth0 up"),
            ] {
                assert!(ip(&x).success(), "{x}");
            }
        }
        let table = ArpTable::default();
        let tmp = tempfile::tempdir().unwrap();
        spawn(table.clone(), tmp.path().join("arp.json"));
        std::thread::sleep(std::time::Duration::from_millis(500));
        ip("netns exec nidalgw ping -c2 -W1 10.99.99.2");
        std::thread::sleep(std::time::Duration::from_millis(300));
        clean();
        let vm = Ipv4Addr::new(10, 99, 99, 2);
        assert!(
            table.lock().unwrap().values().any(|i| *i == vm),
            "{table:?}"
        );
    }

    #[test]
    fn learned_ips_survive_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("arp.json");
        assert!(load(&file).is_empty());
        let ip = Ipv4Addr::new(192, 168, 1, 57);
        remember(&ArpTable::default(), &file, "52:54:00:aa:bb:0c".into(), ip);
        assert_eq!(load(&file).get("52:54:00:aa:bb:0c"), Some(&ip));
    }

    #[test]
    fn invented_macs_do_not_grow_the_table_forever() {
        let tmp = tempfile::tempdir().unwrap();
        let (table, ip) = (ArpTable::default(), Ipv4Addr::new(10, 0, 0, 1));
        let full = (0..MAX_SEEN).map(|i| (i.to_string(), ip));
        table.lock().unwrap().extend(full);
        let see = |mac: &str| remember(&table, &tmp.path().join("arp.json"), mac.into(), ip);
        see("0");
        assert_eq!(table.lock().unwrap().len(), MAX_SEEN);
        see("nueva");
        assert_eq!(table.lock().unwrap().len(), 1);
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
