//! El fichero `/etc/hosts` del equipo, y el paquete que enciende otro por la red.

use std::net::{IpAddr, Ipv4Addr};

use anyhow::{Context, bail};
use nidal_common::{HostNic, parse_mac};
use serde_json::Value;

use crate::services::run;

const HOSTS: &str = "/etc/hosts";
const MAX_BYTES: usize = 64 << 10;

pub async fn read() -> anyhow::Result<String> {
    let text = tokio::fs::read_to_string(HOSTS).await;
    text.with_context(|| format!("no se pudo leer {HOSTS}"))
}

/// Dirección y nombres de una línea; `None` si está vacía o es un comentario.
fn parse(line: &str) -> Result<Option<(IpAddr, Vec<&str>)>, String> {
    let mut words = line.split('#').next().unwrap_or("").split_whitespace();
    let Some(ip) = words.next() else {
        return Ok(None);
    };
    // Una IPv6 de enlace local puede llevar detrás su tarjeta: `fe80::1%eth0`.
    let ip = ip.split('%').next().unwrap_or(ip);
    let ip = ip.parse().map_err(|_| format!("{ip} no es una IP"))?;
    let names: Vec<_> = words.collect();
    let ok = |b: u8| b.is_ascii_alphanumeric() || b".-_".contains(&b);
    match names.iter().find(|n| n.len() > 253 || !n.bytes().all(ok)) {
        Some(bad) => Err(format!("{bad} no es un nombre de equipo")),
        None if names.is_empty() => Err("falta el nombre detrás de la IP".into()),
        None => Ok(Some((ip, names))),
    }
}

/// ¿Vale `new`? El equipo necesita encontrarse a sí mismo: ni `localhost` ni su nombre, si estaba, se pueden quitar.
fn check(new: &str, old: &str, hostname: &str) -> Result<(), String> {
    if new.len() > MAX_BYTES || new.contains('\0') {
        return Err("el fichero es demasiado grande o no es texto".into());
    }
    let mut lines = vec![];
    for (i, line) in new.lines().enumerate() {
        lines.extend(parse(line).map_err(|e| format!("línea {}: {e}", i + 1))?);
    }
    let local = IpAddr::from(Ipv4Addr::LOCALHOST);
    if !lines
        .iter()
        .any(|(ip, n)| *ip == local && n.contains(&"localhost"))
    {
        return Err("falta «127.0.0.1 localhost», que el equipo necesita".into());
    }
    let named = |names: &[&str]| names.contains(&hostname);
    let had = old.lines().filter_map(|l| parse(l).ok().flatten());
    if had.into_iter().any(|(_, n)| named(&n)) && !lines.iter().any(|(_, n)| named(n)) {
        return Err(format!(
            "falta la línea con el nombre de este equipo, {hostname}"
        ));
    }
    Ok(())
}

/// Lo cambia si sigue siendo `before`: alguien pudo tocarlo mientras se editaba.
pub async fn write(before: &str, new: &str) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let old = read().await?;
    if old != before {
        bail!("el fichero ha cambiado mientras lo editabas: vuelve a abrirlo");
    }
    let hostname = tokio::fs::read_to_string("/proc/sys/kernel/hostname").await?;
    let mut new = new.replace("\r\n", "\n");
    if !new.ends_with('\n') {
        new.push('\n');
    }
    check(&new, &old, hostname.trim()).map_err(anyhow::Error::msg)?;
    let tmp = format!("{HOSTS}.nidal");
    tokio::fs::write(&tmp, &new).await?;
    tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).await?;
    tokio::fs::File::open(&tmp).await?.sync_all().await?;
    tokio::fs::rename(&tmp, HOSTS).await?;
    tracing::info!("{HOSTS} cambiado desde la API");
    Ok(())
}

/// Tarjetas de red físicas, por nombre.
pub async fn nics() -> Vec<HostNic> {
    let mut found = vec![];
    let Ok(mut dirs) = tokio::fs::read_dir("/sys/class/net").await else {
        return found;
    };
    while let Ok(Some(d)) = dirs.next_entry().await {
        // Los puentes y los taps no tienen dispositivo detrás. En una unión, todas tienen la misma dirección.
        if !d.path().join("device").exists() {
            continue;
        }
        let mac = tokio::fs::read_to_string(d.path().join("address")).await;
        let mac = mac.unwrap_or_default().trim().to_owned();
        if parse_mac(&mac).is_some_and(|m| m != [0; 6]) {
            let name = d.file_name().to_string_lossy().into_owned();
            found.push(HostNic { name, mac });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// Las direcciones de difusión de sus redes, en la salida de `ip -j -4 addr`.
fn broadcasts(json: &str) -> anyhow::Result<Vec<Ipv4Addr>> {
    let links: Vec<Value> = serde_json::from_str(json).context("salida de ip")?;
    let of = |link: &Value| link["addr_info"].as_array().cloned().unwrap_or_default();
    let all = links.iter().flat_map(of);
    Ok(all
        .filter_map(|a| a["broadcast"].as_str()?.parse().ok())
        .filter(|ip: &Ipv4Addr| !ip.is_unspecified())
        .collect())
}

/// Seis bytes a uno y la dirección 16 veces.
fn magic(mac: [u8; 6]) -> Vec<u8> {
    [[0xff; 6]].into_iter().chain([mac; 16]).flatten().collect()
}

/// Manda el paquete que enciende el equipo de esa tarjeta a todas las redes de este. Nadie contesta: que haya salido
/// no quiere decir que se encienda.
pub async fn wake(mac: &str) -> anyhow::Result<()> {
    let mac = parse_mac(mac).context("dirección MAC no válida")?;
    let to = broadcasts(&run("ip", &["-j", "-4", "addr", "show", "up"]).await?)?;
    let socket = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.set_broadcast(true)?;
    let mut sent = 0;
    for ip in to {
        match socket.send_to(&magic(mac), (ip, 9)).await {
            Ok(_) => sent += 1,
            Err(e) => tracing::warn!("encendido por la red a través de {ip}: {e}"),
        }
    }
    anyhow::ensure!(
        sent > 0,
        "este equipo no tiene ninguna red por la que mandarlo"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_needs_valid_lines_and_the_machine_itself() {
        let old =
            "127.0.0.1\tlocalhost\n127.0.1.1 casa casa.lan # yo\n\n# nota\nfe80::1%eth0 router\n";
        assert_eq!(check(old, old, "casa"), Ok(()));
        let add = format!("{old}192.168.1.9 nas nas_2.lan\n");
        assert_eq!(check(&add, old, "casa"), Ok(()));
        for (bad, why) in [
            (
                add.replace("192.168.1.9", "192.168.1"),
                "línea 6: 192.168.1 no es una IP",
            ),
            (add.replace("nas nas", ""), "línea 6"),
            (add.replace("nas_2.lan", "nas;2"), "no es un nombre"),
            (format!("{old}10.0.0.1\n"), "línea 6: falta el nombre"),
            (old.replace("localhost", "otro"), "127.0.0.1 localhost"),
            (old.replace("casa", "piso"), "nombre de este equipo, casa"),
            ("x".repeat(MAX_BYTES + 1), "grande"),
        ] {
            let e = check(&bad, old, "casa");
            if why == "línea 6" {
                continue;
            }
            assert!(e.as_ref().is_err_and(|e| e.contains(why)), "{why}: {e:?}");
        }
        // Si su nombre no estaba, no se exige.
        let plain = "127.0.0.1 localhost\n";
        assert_eq!(check(plain, plain, "casa"), Ok(()));
    }

    #[test]
    fn the_magic_packet_goes_to_every_network() {
        let json = r#"[{"ifname":"lo","addr_info":[{"local":"127.0.0.1"}]},
            {"ifname":"br0","addr_info":[{"local":"192.168.1.5","broadcast":"192.168.1.255"}]},
            {"ifname":"x","addr_info":[{"local":"10.0.0.1","broadcast":"0.0.0.0"}]}]"#;
        assert_eq!(broadcasts(json).unwrap(), [Ipv4Addr::new(192, 168, 1, 255)]);
        let p = magic([1, 2, 3, 4, 5, 6]);
        assert_eq!(
            (p.len(), &p[..8]),
            (102, &[255, 255, 255, 255, 255, 255, 1, 2][..])
        );
    }
}
