//! La red del propio equipo, con systemd-networkd (docs/fase64-plan.md): leer sus ficheros, comprobar una nueva y
//! escribirla.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use nidal_common::{
    FilePreview, HostNetwork, NetIface, NetKind, NetLive, NetPreview, Trial, TrialKind,
    cidrs_overlap, net_contains, parse_net,
};
use serde_json::Value;

use crate::guard::{self, FileChange};
use crate::services::{loaded, run};

const DIR: &str = "/etc/systemd/network";
/// Lo que enseña la pantalla del equipo: lleva el nombre de la interfaz con la dirección.
const ISSUE: &str = "/etc/issue.d/nidal.issue";
const HEADER: &str =
    "# Lo escribe Nidal desde «Red del equipo»: si lo cambias a mano, puede dejar de entenderlo.\n";
const BOND_MODES: [&str; 7] = [
    "balance-rr",
    "active-backup",
    "balance-xor",
    "broadcast",
    "802.3ad",
    "balance-tlb",
    "balance-alb",
];
const HASHES: [&str; 3] = ["layer2", "layer2+3", "layer3+4"];

type Ini = Vec<(String, Vec<(String, String)>)>;

fn ini(text: &str) -> Ini {
    let mut out: Ini = vec![];
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push((name.into(), vec![]));
        } else if let Some((k, v)) = line
            .split_once('=')
            .filter(|_| !line.starts_with(['#', ';']))
            && let Some(section) = out.last_mut()
        {
            section.1.push((k.trim().into(), v.trim().into()));
        }
    }
    out
}

fn yes(v: &str) -> bool {
    matches!(v, "yes" | "true" | "1" | "on")
}

/// Lo que dicen los ficheros (nombre y texto). `Err`, por qué no se entiende: cambiarlo perdería algo.
fn parse(files: &[(String, String)]) -> Result<Vec<NetIface>, String> {
    let mut all: BTreeMap<String, NetIface> = BTreeMap::new();
    let mut ports: Vec<(String, String)> = vec![];
    let mut vlans: Vec<(String, String)> = vec![];
    let mut seen = HashSet::new();
    for (file, text) in files {
        let sections = ini(text);
        let get = |section: &str, key: &str| {
            let mut pairs = sections
                .iter()
                .filter(|(s, _)| s == section)
                .flat_map(|(_, p)| p);
            pairs.find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };
        let device = file.ends_with(".netdev");
        let name = get(if device { "NetDev" } else { "Match" }, "Name");
        let name = name
            .filter(|n| valid_name(n))
            .ok_or_else(|| format!("{file} no dice a qué interfaz se refiere"))?;
        if !seen.insert((device, name.clone())) {
            return Err(format!("hay dos ficheros para {name}"));
        }
        let iface = all.entry(name.clone()).or_insert_with(|| NetIface {
            name: name.clone(),
            ..Default::default()
        });
        for (section, pairs) in &sections {
            for (key, value) in pairs {
                let number = || value.parse().map_err(|_| format!("{file}: {key}={value}"));
                match (device, section.as_str(), key.as_str()) {
                    (true, "NetDev", "Name") | (false, "Match", "Name") => {}
                    (true, "NetDev", "MACAddress") if value == "none" => {}
                    (true, "Bond", "MIIMonitorSec") => {}
                    (true, "NetDev", "Kind") => {
                        iface.kind = match value.as_str() {
                            "bridge" => NetKind::Bridge,
                            "bond" => NetKind::Bond,
                            "vlan" => NetKind::Vlan,
                            _ => return Err(format!("{file}: {key}={value}")),
                        }
                    }
                    (true, "VLAN", "Id") => iface.vlan = Some(number()? as u16),
                    (true, "Bond", "Mode") => iface.bond_mode = Some(value.clone()),
                    (true, "Bond", "TransmitHashPolicy") => iface.hash_policy = Some(value.clone()),
                    (false, "Link", "MTUBytes") => iface.mtu = Some(number()?),
                    (false, "Network", "DHCP") if yes(value) || value == "ipv4" => {
                        iface.dhcp = true
                    }
                    (false, "Network", "DHCP") if value == "no" => {}
                    (false, "Network", "Address") => iface.addresses.push(value.clone()),
                    (false, "Network", "Gateway") => iface.gateways.push(value.clone()),
                    (false, "Network", "DNS") => iface
                        .dns
                        .extend(value.split_whitespace().map(str::to_owned)),
                    (false, "Network", "Bridge" | "Bond") => {
                        ports.push((value.clone(), name.clone()))
                    }
                    (false, "Network", "VLAN") => vlans.push((value.clone(), name.clone())),
                    // Lo que se escribe para que un puente sin tarjetas o sin dirección no frene el arranque.
                    (false, "Network", "ConfigureWithoutCarrier" | "LinkLocalAddressing") => {}
                    (false, "Link", "RequiredForOnline") => {}
                    (_, "X-Nidal", "Comment") => iface.comment = value.clone(),
                    _ => {
                        return Err(format!(
                            "{file} tiene algo que Nidal no sabe cambiar: {key}={value}"
                        ));
                    }
                }
            }
        }
    }
    for (master, port) in ports {
        let master = all
            .get_mut(&master)
            .ok_or(format!("{port} va en {master}, que no está"))?;
        master.ports.push(port);
    }
    for (vlan, parent) in vlans {
        let vlan = all
            .get_mut(&vlan)
            .ok_or(format!("{parent} lleva {vlan}, que no está"))?;
        vlan.parent = Some(parent);
    }
    Ok(all.into_values().collect())
}

/// Los ficheros de una configuración ya comprobada, por nombre.
fn render(ifaces: &[NetIface]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for i in ifaces {
        let master = ifaces.iter().find(|m| m.ports.contains(&i.name));
        let vlans: Vec<_> = ifaces
            .iter()
            .filter(|v| v.parent.as_ref() == Some(&i.name))
            .collect();
        let comment = match i.comment.is_empty() {
            true => String::new(),
            false => format!("\n[X-Nidal]\nComment={}\n", i.comment),
        };
        let kind = match i.kind {
            NetKind::Nic => None,
            // Sin dirección propia, toma la de su primera tarjeta, y el router le da la misma IP.
            NetKind::Bridge => Some("bridge\nMACAddress=none\n".to_owned()),
            NetKind::Bond => {
                let hash = i
                    .hash_policy
                    .as_ref()
                    .map(|h| format!("TransmitHashPolicy={h}\n"));
                let mode = i.bond_mode.as_deref().unwrap_or(BOND_MODES[1]);
                Some(format!(
                    "bond\n\n[Bond]\nMode={mode}\nMIIMonitorSec=100ms\n{}",
                    hash.unwrap_or_default()
                ))
            }
            NetKind::Vlan => Some(format!(
                "vlan\n\n[VLAN]\nId={}\n",
                i.vlan.unwrap_or_default()
            )),
        };
        if let Some(kind) = &kind {
            out.insert(
                format!("10-nidal-{}.netdev", i.name),
                format!("{HEADER}[NetDev]\nName={}\nKind={kind}", i.name),
            );
        }
        let has_ip = i.dhcp || !i.addresses.is_empty();
        // Una tarjeta sin nada que decir se queda sin fichero, como estaba.
        if kind.is_none()
            && master.is_none()
            && !has_ip
            && vlans.is_empty()
            && i.mtu.is_none()
            && i.comment.is_empty()
        {
            continue;
        }
        let mut link: Vec<String> = i.mtu.map(|m| format!("MTUBytes={m}")).into_iter().collect();
        let mut net = vec![];
        if !has_ip {
            // Que el arranque no espere a una dirección que no va a tener.
            link.push("RequiredForOnline=no".into());
            net.push("LinkLocalAddressing=no".to_owned());
        }
        if i.kind != NetKind::Nic {
            net.push("ConfigureWithoutCarrier=yes".into());
        }
        if i.dhcp {
            net.push("DHCP=yes".into());
        }
        for (key, values) in [
            ("Address", &i.addresses),
            ("Gateway", &i.gateways),
            ("DNS", &i.dns),
        ] {
            net.extend(values.iter().map(|v| format!("{key}={v}")));
        }
        if let Some(m) = master {
            let key = if m.kind == NetKind::Bond {
                "Bond"
            } else {
                "Bridge"
            };
            net.push(format!("{key}={}", m.name));
        }
        net.extend(vlans.iter().map(|v| format!("VLAN={}", v.name)));
        let link = if link.is_empty() {
            String::new()
        } else {
            format!("[Link]\n{}\n\n", link.join("\n"))
        };
        out.insert(
            format!("10-nidal-{}.network", i.name),
            format!(
                "{HEADER}[Match]\nName={}\n\n{link}[Network]\n{}\n{comment}",
                i.name,
                net.join("\n")
            ),
        );
    }
    out
}

/// Nombres del kernel: hasta 15 letras, cifras, puntos y guiones.
fn valid_name(n: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b".-_".contains(&b);
    !n.is_empty()
        && n.len() <= 15
        && n != "lo"
        && n.bytes().all(ok)
        && n.as_bytes()[0].is_ascii_alphanumeric()
}

/// Los puentes y las tarjetas que Nidal crea para las VMs.
fn is_ours(n: &str) -> bool {
    n.starts_with("nidal")
        || ["nv", "nt", "ni"]
            .iter()
            .any(|p| n.strip_prefix(p).is_some_and(|r| r.len() >= 12))
}

/// ¿Vale esta red? `nics`: las tarjetas que hay. `taken`: las subredes de las redes internas de las VMs.
fn check(ifaces: &[NetIface], nics: &[&str], taken: &[String]) -> Result<(), String> {
    let mut by_name: HashMap<&str, &NetIface> = HashMap::new();
    for i in ifaces {
        let n = i.name.as_str();
        let simple = n
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && n.as_bytes().first().is_some_and(u8::is_ascii_lowercase);
        if by_name.insert(n, i).is_some() {
            return Err(format!("{n} está dos veces"));
        }
        if i.kind == NetKind::Nic {
            if !nics.contains(&n) {
                return Err(format!("este equipo no tiene la tarjeta {n}"));
            }
        } else if !valid_name(n) || !simple || is_ours(n) || nics.contains(&n) {
            return Err(format!(
                "{n} no vale como nombre: minúsculas y cifras, hasta 15, empezando por letra y sin usar"
            ));
        }
        if i.comment.contains(['\n', '\r']) || i.comment.chars().count() > 200 {
            return Err(format!(
                "{n}: el comentario va en una línea de hasta 200 caracteres"
            ));
        }
        if i.mtu.is_some_and(|m| !(1280..=65520).contains(&m)) {
            return Err(format!("{n}: el MTU va de 1280 a 65520"));
        }
        for list in [&i.addresses, &i.gateways, &i.dns] {
            if list.len() > 8 {
                return Err(format!("{n}: demasiadas direcciones"));
            }
        }
    }
    let mut master: HashMap<&str, &str> = HashMap::new();
    for i in ifaces {
        let n = i.name.as_str();
        let of = |name: &str| {
            by_name
                .get(name)
                .copied()
                .ok_or(format!("{n} usa {name}, que no está"))
        };
        if !matches!(i.kind, NetKind::Bridge | NetKind::Bond) && !i.ports.is_empty() {
            return Err(format!("{n} no puede llevar otras dentro"));
        }
        for p in &i.ports {
            let port = of(p)?;
            if port.kind == NetKind::Bridge || i.kind == NetKind::Bond && port.kind != NetKind::Nic
            {
                return Err(format!("{p} no puede ir dentro de {n}"));
            }
            if let Some(other) = master.insert(p, n) {
                return Err(format!("{p} está en {other} y en {n}"));
            }
            if port.dhcp || !port.addresses.is_empty() || !port.gateways.is_empty() {
                return Err(format!("{p} va dentro de {n}: la dirección se pone en {n}"));
            }
        }
        match i.kind {
            NetKind::Vlan => {
                if !i.vlan.is_some_and(|v| (1..=4094).contains(&v)) {
                    return Err(format!("{n}: la etiqueta va de 1 a 4094"));
                }
                let parent = i
                    .parent
                    .as_deref()
                    .ok_or(format!("{n}: falta sobre qué interfaz va"))?;
                if of(parent)?.kind == NetKind::Vlan {
                    return Err(format!("{n}: una VLAN no va sobre otra"));
                }
                let same =
                    |o: &&NetIface| o.name != i.name && o.parent == i.parent && o.vlan == i.vlan;
                if ifaces.iter().any(|o| o.kind == NetKind::Vlan && same(&o)) {
                    return Err(format!(
                        "ya hay otra VLAN {} sobre {parent}",
                        i.vlan.unwrap_or_default()
                    ));
                }
            }
            NetKind::Bond => {
                if i.bond_mode
                    .as_deref()
                    .is_some_and(|m| !BOND_MODES.contains(&m))
                    || i.hash_policy
                        .as_deref()
                        .is_some_and(|h| !HASHES.contains(&h))
                {
                    return Err(format!("{n}: modo o reparto no válidos"));
                }
                if i.ports.is_empty() {
                    return Err(format!("{n}: una unión necesita alguna tarjeta"));
                }
            }
            _ => {}
        }
    }
    // Un puente que lleva dentro una VLAN suya se mandaría todo a sí mismo.
    for v in ifaces.iter().filter(|i| i.kind == NetKind::Vlan) {
        let (mut at, mut steps) = (v.parent.as_deref(), 0);
        while let Some(p) = at {
            if master.get(v.name.as_str()) == Some(&p) || steps > ifaces.len() {
                return Err(format!("{} va sobre {p} y a la vez dentro de él", v.name));
            }
            (at, steps) = (master.get(p).copied(), steps + 1);
        }
    }
    let mut nets: Vec<(&str, (IpAddr, u8))> = vec![];
    let mut families = [false; 2];
    for i in ifaces {
        let n = i.name.as_str();
        let mut mine = vec![];
        for a in &i.addresses {
            let net = parse_net(a).filter(|_| a.contains('/'));
            let net = net
                .filter(|(ip, _)| !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast());
            let net = net.ok_or(format!(
                "{n}: {a} no vale; se escribe con su prefijo, como 192.168.1.10/24"
            ))?;
            if let (IpAddr::V4(ip), len) = net {
                let host = u32::from(ip) & (u32::MAX.checked_shr(len.into()).unwrap_or(0));
                if len == 0 || len < 31 && (host == 0 || host == u32::MAX >> len) {
                    return Err(format!(
                        "{n}: {a} es la dirección de la red o la de difusión, no la de un equipo"
                    ));
                }
            }
            for (other, o) in &nets {
                if net_contains(*o, net.0) || net_contains(net, o.0) {
                    return Err(format!("{n}: {a} se cruza con la red de {other}"));
                }
            }
            if let IpAddr::V4(ip) = net.0
                && let Some(t) = taken.iter().find(|t| {
                    nidal_common::parse_cidr4(t).is_some_and(|t| cidrs_overlap((ip, net.1), t))
                })
            {
                return Err(format!(
                    "{n}: {a} se cruza con {t}, la de una red interna de las VMs"
                ));
            }
            mine.push(net);
        }
        for g in &i.gateways {
            let ip: IpAddr = g
                .parse()
                .map_err(|_| format!("{n}: {g} no es una puerta de enlace"))?;
            let link_local = matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local());
            if !link_local && !mine.iter().any(|net| net_contains(*net, ip) && net.0 != ip) {
                return Err(format!(
                    "{n}: la puerta {g} no está en la red de ninguna de sus direcciones"
                ));
            }
            if std::mem::replace(&mut families[usize::from(ip.is_ipv6())], true) {
                return Err(
                    "solo puede haber una puerta de enlace IPv4 y otra IPv6 en todo el equipo"
                        .into(),
                );
            }
        }
        if i.dns.iter().any(|d| d.parse::<IpAddr>().is_err()) {
            return Err(format!("{n}: algún servidor DNS no es una IP"));
        }
        nets.extend(mine.into_iter().map(|m| (n, m)));
    }
    if nets.is_empty() && !ifaces.iter().any(|i| i.dhcp) {
        return Err("el equipo se quedaría sin ninguna dirección: nadie podría entrar".into());
    }
    Ok(())
}

/// `Err`: la red la lleva otro programa.
async fn check_networkd() -> anyhow::Result<Result<(), String>> {
    let units = loaded(&["systemd-networkd.service", "NetworkManager.service"]).await?;
    let active = |n: &str| units.iter().any(|(u, s)| u.starts_with(n) && s == "active");
    if active("NetworkManager") {
        return Ok(Err("la red de este equipo la lleva NetworkManager".into()));
    }
    let netplan = std::fs::read_dir("/etc/netplan").is_ok_and(|mut d| d.next().is_some());
    if netplan {
        return Ok(Err("la red de este equipo la lleva netplan".into()));
    }
    if !active("systemd-networkd") {
        return Ok(Err(
            "la red de este equipo no la lleva systemd-networkd".into()
        ));
    }
    Ok(Ok(()))
}

/// Los ficheros que hay. `Err`: alguno no se puede entender.
fn files_in(dir: &Path) -> anyhow::Result<Result<Vec<(String, String)>, String>> {
    let mut out = vec![];
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ok(out)),
        r => r?,
    };
    for e in entries {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type()?.is_dir() {
            return Ok(Err(format!(
                "{name} es una carpeta con ajustes que Nidal no sabe cambiar"
            )));
        }
        if name.ends_with(".network") || name.ends_with(".netdev") {
            out.push((name, std::fs::read_to_string(e.path())?));
        }
    }
    out.sort();
    Ok(Ok(out))
}

fn parse_live(json: &str) -> anyhow::Result<Vec<NetLive>> {
    let links: Vec<Value> = serde_json::from_str(json).context("salida de ip")?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let one = |l: &Value| {
        let flags = l["flags"].as_array().cloned().unwrap_or_default();
        let has = |f: &str| flags.iter().any(|x| x == f);
        let addr = |a: &Value| {
            (a["scope"] != "link").then(|| format!("{}/{}", text(&a["local"]), a["prefixlen"]))
        };
        NetLive {
            name: text(&l["ifname"]),
            mac: text(&l["address"]),
            up: has("UP") && has("LOWER_UP"),
            addresses: l["addr_info"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(addr)
                .collect(),
            master: l["master"].as_str().map(str::to_owned),
        }
    };
    Ok(links.iter().map(one).filter(|l| l.name != "lo").collect())
}

async fn live() -> anyhow::Result<Vec<NetLive>> {
    parse_live(&run("ip", &["-j", "addr"]).await?)
}

fn physical() -> Vec<String> {
    let Ok(dirs) = std::fs::read_dir("/sys/class/net") else {
        return vec![];
    };
    let mut nics: Vec<String> = dirs
        .flatten()
        .filter(|d| d.path().join("device").exists())
        .map(|d| d.file_name().to_string_lossy().into_owned())
        .collect();
    nics.sort();
    nics
}

pub async fn read() -> anyhow::Result<HostNetwork> {
    let live = live().await?;
    let parsed = match check_networkd().await? {
        Ok(()) => files_in(Path::new(DIR))?.and_then(|f| parse(&f)),
        Err(why) => Err(why),
    };
    let (read_only, mut ifaces) = match parsed {
        Ok(ifaces) => (None, ifaces),
        Err(why) => (Some(why), vec![]),
    };
    let nics = physical();
    for name in &nics {
        if !ifaces.iter().any(|i| i.name == *name) {
            ifaces.push(NetIface {
                name: name.clone(),
                ..Default::default()
            });
        }
    }
    ifaces
        .sort_by(|a, b| (a.kind != NetKind::Nic, &a.name).cmp(&(b.kind != NetKind::Nic, &b.name)));
    // Las de las VMs no dicen nada de la red del equipo.
    let live = live
        .into_iter()
        .filter(|l| !is_ours(&l.name) && !l.name.contains('@'))
        .collect();
    Ok(HostNetwork {
        read_only,
        ifaces,
        live,
    })
}

/// Los ficheros que cambian para pasar a `new`, ya comprobada.
async fn plan(new: &[NetIface]) -> anyhow::Result<Vec<FileChange>> {
    if let Err(why) = check_networkd().await? {
        bail!(why);
    }
    let old = files_in(Path::new(DIR))?.map_err(anyhow::Error::msg)?;
    let before = parse(&old).map_err(anyhow::Error::msg)?;
    let all = live().await?;
    let bridges = all.iter().filter(|l| l.name.starts_with("nidal"));
    let taken: Vec<String> = bridges.flat_map(|l| l.addresses.clone()).collect();
    let nics = physical();
    let nics: Vec<&str> = nics.iter().map(String::as_str).collect();
    check(new, &nics, &taken).map_err(anyhow::Error::msg)?;
    // Lo mismo dicho de otra manera no es un cambio.
    if render(&before) == render(new) {
        bail!("no hay ningún cambio que aplicar");
    }
    let mut rendered = render(new);
    let mut out: Vec<FileChange> = old
        .into_iter()
        .map(|(name, text)| FileChange {
            new: rendered.remove(&name),
            path: Path::new(DIR).join(name),
            old: Some(text),
        })
        .collect();
    out.extend(rendered.into_iter().map(|(name, text)| FileChange {
        path: Path::new(DIR).join(name),
        old: None,
        new: Some(text),
    }));
    out.extend(around(&before, new, &all));
    out.retain(|f| f.old != f.new);
    Ok(out)
}

/// Lo demás que nombra la interfaz o la dirección del equipo: la pantalla y `/etc/hosts`.
fn around(before: &[NetIface], new: &[NetIface], live: &[NetLive]) -> Vec<FileChange> {
    let main = |all: &[NetIface]| {
        let gate = all.iter().find(|i| !i.gateways.is_empty());
        gate.or(all.iter().find(|i| i.dhcp || !i.addresses.is_empty()))
            .cloned()
    };
    let (Some(was), Some(is)) = (main(before), main(new)) else {
        return vec![];
    };
    let mut out = vec![];
    let mut change = |path: &str, edit: &dyn Fn(&str) -> String| {
        if let Ok(old) = std::fs::read_to_string(path) {
            let new = Some(edit(&old));
            out.push(FileChange {
                path: path.into(),
                old: Some(old),
                new,
            });
        }
    };
    change(ISSUE, &|t| {
        t.replace(&format!("{{{}}}", was.name), &format!("{{{}}}", is.name))
    });
    let ip = |i: &NetIface| {
        i.addresses
            .iter()
            .filter_map(|a| parse_net(a))
            .find(|(ip, _)| ip.is_ipv4())
            .map(|(ip, _)| ip.to_string())
    };
    let _ = live;
    if let Some(old_ip) = ip(&was) {
        let new_ip = ip(&is).unwrap_or_else(|| "127.0.1.1".into());
        let line = |l: &str| match l.split_whitespace().next() {
            Some(first) if first == old_ip => l.replacen(&old_ip, &new_ip, 1),
            _ => l.to_owned(),
        };
        change("/etc/hosts", &|t| {
            t.lines().map(|l| line(l) + "\n").collect()
        });
    }
    out
}

pub async fn preview(new: &[NetIface]) -> anyhow::Result<NetPreview> {
    let files = plan(new).await?;
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let gone = |l: &NetLive| {
        let in_new = |m: &String| {
            new.iter()
                .any(|i| i.name == *m && i.kind == NetKind::Bridge)
        };
        is_ours(&l.name)
            && l.master.as_ref().is_some_and(|m| {
                !m.starts_with("nidal")
                    && !in_new(m.split('.').next().map(str::to_owned).as_ref().unwrap_or(m))
            })
    };
    let cut_vms = live().await?.iter().filter(|l| gone(l)).count() as u32;
    let files = files.into_iter().map(|f| FilePreview {
        path: text(&f.path),
        old: f.old,
        new: f.new,
    });
    Ok(NetPreview {
        files: files.collect(),
        cut_vms,
    })
}

pub async fn apply(data_dir: &Path, new: &[NetIface]) -> anyhow::Result<Trial> {
    let files = plan(new).await?;
    guard::start(data_dir, TrialKind::Network, files).await
}

/// Lo que hay que deshacer a mano al pasar de unos ficheros a otros (antes y después de cada uno): interfaces que se
/// borran, y las que dejan su puente o su unión. systemd-networkd solo añade.
fn leftovers(sides: &[(Option<String>, Option<String>)]) -> (Vec<String>, Vec<String>) {
    let get = |text: &Option<String>, section: &str, keys: &[&str]| {
        let sections = ini(text.as_deref().unwrap_or_default());
        let mut pairs = sections
            .into_iter()
            .filter(|(s, _)| s == section)
            .flat_map(|(_, p)| p);
        pairs
            .find(|(k, _)| keys.contains(&k.as_str()))
            .map(|(_, v)| v)
    };
    let kinds = |t: &Option<String>| {
        ["VLAN", "Bond"].map(|s| {
            ini(t.as_deref().unwrap_or_default())
                .into_iter()
                .find(|x| x.0 == s)
        })
    };
    let mut devices: BTreeMap<String, [Option<String>; 2]> = BTreeMap::new();
    let mut masters: BTreeMap<String, [Option<String>; 2]> = BTreeMap::new();
    for (from, to) in sides {
        for (at, text) in [from, to].into_iter().enumerate() {
            if let Some(name) = get(text, "NetDev", &["Name"]) {
                let what = format!("{:?} {:?}", get(text, "NetDev", &["Kind"]), kinds(text));
                devices.entry(name).or_default()[at] = Some(what);
            }
            if let Some(name) = get(text, "Match", &["Name"]) {
                masters.entry(name).or_default()[at] = get(text, "Network", &["Bridge", "Bond"]);
            }
        }
    }
    let gone = devices
        .into_iter()
        .filter(|(_, [a, b])| a.is_some() && a != b)
        .map(|(n, _)| n)
        .collect();
    let loose = masters
        .into_iter()
        .filter(|(_, [a, b])| a.is_some() && a != b)
        .map(|(n, _)| n)
        .collect();
    (gone, loose)
}

/// Hace que el equipo use los ficheros que ya están escritos.
pub async fn reload(sides: &[(Option<String>, Option<String>)]) -> anyhow::Result<()> {
    let (gone, loose) = leftovers(sides);
    for name in gone {
        let _ = run("ip", &["link", "del", "dev", &name]).await;
    }
    run("networkctl", &["reload"]).await?;
    // Después de leer los ficheros nuevos: antes, networkd la volvería a meter donde estaba.
    for name in loose {
        // Puede no estar ya.
        let _ = run("ip", &["link", "set", "dev", &name, "nomaster"]).await;
    }
    let files = files_in(Path::new(DIR))?.map_err(anyhow::Error::msg)?;
    let names: Vec<String> = parse(&files)
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .map(|i| i.name)
        .collect();
    // Las que se acaban de crear tardan un momento en estar.
    for _ in 0..20 {
        if names
            .iter()
            .all(|n| Path::new("/sys/class/net").join(n).exists())
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    for name in names {
        if let Err(e) = run("networkctl", &["reconfigure", &name]).await {
            tracing::warn!("{name}: {e:#}");
        }
    }
    Ok(())
}

/// Un puente br0 por DHCP con la primera tarjeta con cable: los ficheros que cambian, y la tarjeta.
pub fn simple() -> anyhow::Result<(Vec<FileChange>, String)> {
    let nics = physical();
    let cable = |n: &&String| {
        std::fs::read_to_string(format!("/sys/class/net/{n}/carrier"))
            .is_ok_and(|c| c.trim() == "1")
    };
    let nic = nics
        .iter()
        .find(cable)
        .or(nics.first())
        .context("este equipo no tiene ninguna tarjeta de red")?;
    let ifaces = [
        NetIface {
            name: nic.clone(),
            ..Default::default()
        },
        NetIface {
            name: "br0".into(),
            kind: NetKind::Bridge,
            dhcp: true,
            ports: vec![nic.clone()],
            ..Default::default()
        },
    ];
    let mut rendered = render(&ifaces);
    let mut out = vec![];
    if let Ok(dir) = std::fs::read_dir(DIR) {
        for e in dir.flatten() {
            let (name, path): (String, PathBuf) =
                (e.file_name().to_string_lossy().into_owned(), e.path());
            if name.ends_with(".network") || name.ends_with(".netdev") {
                out.push(FileChange {
                    old: std::fs::read_to_string(&path).ok(),
                    new: rendered.remove(&name),
                    path,
                });
            }
        }
    }
    out.extend(rendered.into_iter().map(|(name, text)| FileChange {
        path: Path::new(DIR).join(name),
        old: None,
        new: Some(text),
    }));
    Ok((out, nic.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nic(name: &str) -> NetIface {
        NetIface {
            name: name.into(),
            ..Default::default()
        }
    }
    fn bridge(name: &str, ports: &[&str], address: &str) -> NetIface {
        NetIface {
            kind: NetKind::Bridge,
            ports: ports.iter().map(|p| (*p).to_owned()).collect(),
            addresses: vec![address.into()],
            ..nic(name)
        }
    }
    fn vlan(name: &str, parent: &str, tag: u16) -> NetIface {
        NetIface {
            kind: NetKind::Vlan,
            parent: Some(parent.into()),
            vlan: Some(tag),
            ..nic(name)
        }
    }
    fn files(ifaces: &[NetIface]) -> Vec<(String, String)> {
        render(ifaces).into_iter().collect()
    }

    #[test]
    fn what_is_written_is_read_back() {
        let mut br0 = bridge("br0", &["bond0"], "192.168.1.10/24");
        br0.gateways = vec!["192.168.1.1".into()];
        br0.dns = vec!["9.9.9.9".into(), "1.1.1.1".into()];
        br0.comment = "Red de casa".into();
        let bond = NetIface {
            kind: NetKind::Bond,
            ports: vec!["eno1".into(), "eno2".into()],
            bond_mode: Some("802.3ad".into()),
            hash_policy: Some("layer3+4".into()),
            mtu: Some(9000),
            ..nic("bond0")
        };
        let mut v = vlan("vlan30", "br0", 30);
        v.dhcp = true;
        let all = vec![bond, br0, nic("eno1"), nic("eno2"), v];
        check(&all, &["eno1", "eno2"], &[]).unwrap();
        assert_eq!(parse(&files(&all)).unwrap(), all);
        let text = &render(&all)["10-nidal-eno1.network"];
        assert!(
            text.contains("Bond=bond0\n") && text.contains("RequiredForOnline=no"),
            "{text}"
        );
    }

    /// Lo que escribe el instalador.
    #[test]
    fn the_installer_files_are_understood() {
        let f = |n: &str, t: &str| (n.to_owned(), t.to_owned());
        let mut installed = vec![
            f(
                "10-br0.netdev",
                "[NetDev]\nName=br0\nKind=bridge\nMACAddress=none\n",
            ),
            f(
                "10-nidal.network",
                "[Match]\nName=br0\n\n[Network]\nAddress=10.0.0.5/24\nGateway=10.0.0.1\nDNS=1.1.1.1\n",
            ),
            f(
                "20-nidal-port.network",
                "[Match]\nName=eno1\n\n[Network]\nBridge=br0\n",
            ),
        ];
        let got = parse(&installed).unwrap();
        assert_eq!(
            (got[0].ports.join(","), got[0].gateways.join(",")),
            ("eno1".into(), "10.0.0.1".into())
        );
        for (extra, why) in [
            (
                "[Match]\nName=en*\n[Network]\nDHCP=yes\n",
                "no dice a qué interfaz",
            ),
            (
                "[Match]\nName=eno2\n[Network]\nIPMasquerade=both\n",
                "IPMasquerade=both",
            ),
            (
                "[Match]\nName=br0\n[Network]\nDHCP=yes\n",
                "dos ficheros para br0",
            ),
            (
                "[Match]\nName=eno2\n[Network]\nBridge=br7\n",
                "br7, que no está",
            ),
        ] {
            installed.push(f("90-otro.network", extra));
            let e = parse(&installed).unwrap_err();
            assert!(e.contains(why), "{e}");
            installed.pop();
        }
    }

    #[test]
    fn a_network_that_leaves_the_user_out_is_refused() {
        let nics = ["eno1", "eno2"];
        let ok = bridge("br0", &["eno1"], "192.168.1.10/24");
        let with = |edit: &dyn Fn(&mut Vec<NetIface>)| {
            let mut all = vec![nic("eno1"), nic("eno2"), ok.clone()];
            edit(&mut all);
            check(&all, &nics, &["10.77.0.1/24".into()])
        };
        assert_eq!(with(&|_| {}), Ok(()));
        let bad = |edit: &dyn Fn(&mut Vec<NetIface>), why: &str| {
            let e = with(edit);
            assert!(e.as_ref().is_err_and(|e| e.contains(why)), "{why}: {e:?}");
        };
        bad(&|a| a[2].addresses.clear(), "sin ninguna dirección");
        bad(&|a| a[2].addresses = vec!["192.168.1.10".into()], "prefijo");
        bad(
            &|a| a[2].addresses = vec!["192.168.1.0/24".into()],
            "la dirección de la red",
        );
        bad(
            &|a| a[2].addresses = vec!["192.168.1.255/24".into()],
            "difusión",
        );
        bad(
            &|a| a[2].addresses = vec!["10.77.0.9/16".into()],
            "red interna",
        );
        bad(
            &|a| a[2].gateways = vec!["192.168.2.1".into()],
            "no está en la red",
        );
        bad(
            &|a| a[2].gateways = vec!["192.168.1.1".into(), "192.168.1.2".into()],
            "solo puede haber una puerta",
        );
        bad(&|a| a[0].dhcp = true, "la dirección se pone en br0");
        bad(&|a| a[2].ports.push("eno9".into()), "eno9, que no está");
        bad(&|a| a.push(nic("eno9")), "no tiene la tarjeta eno9");
        bad(
            &|a| a.push(bridge("br1", &["eno1"], "10.1.0.1/24")),
            "está en br0 y en br1",
        );
        bad(
            &|a| a[1].addresses = vec!["192.168.1.20/24".into()],
            "se cruza con la red de",
        );
        bad(&|a| a.push(vlan("vlan5", "br0", 0)), "de 1 a 4094");
        bad(
            &|a| a.extend([vlan("a", "br0", 5), vlan("b", "br0", 5)]),
            "ya hay otra VLAN 5",
        );
        bad(
            &|a| {
                a.push(NetIface {
                    kind: NetKind::Bond,
                    ..nic("bond0")
                })
            },
            "necesita alguna tarjeta",
        );
        bad(&|a| a[2].mtu = Some(100), "MTU");
        bad(&|a| a[2].comment = "x\n[Network]".into(), "una línea");
        for name in [
            "Br1",
            "nidalbr0",
            "br-1",
            "eno1",
            "",
            "abcdefghijklmnop",
            "a b",
        ] {
            assert!(
                with(&|a| a.push(bridge(name, &[], "10.1.0.1/24"))).is_err(),
                "{name}"
            );
        }
        // Una VLAN de br0 dentro de br0.
        bad(
            &|a| {
                a.push(vlan("v5", "br0", 5));
                a[2].ports.push("v5".into());
            },
            "a la vez dentro",
        );
        assert_eq!(
            with(&|a| {
                a.push(vlan("v5", "eno2", 5));
                a[2].ports.push("v5".into());
            }),
            Ok(())
        );
    }

    #[test]
    fn only_what_goes_away_is_removed_by_hand() {
        let side = |a: &[NetIface], b: &[NetIface]| {
            let (mut a, mut b) = (render(a), render(b));
            let names: HashSet<String> = a.keys().chain(b.keys()).cloned().collect();
            let both: Vec<_> = names
                .into_iter()
                .map(|n| (a.remove(&n), b.remove(&n)))
                .collect();
            leftovers(&both)
        };
        let ip = "192.168.1.10/24";
        let old = [
            nic("eno1"),
            nic("eno2"),
            bridge("br0", &["eno1"], ip),
            vlan("v5", "br0", 5),
        ];
        let mut new = old.clone();
        new[2].addresses = vec!["192.168.1.11/24".into()];
        assert_eq!(
            side(&old, &new),
            (vec![], vec![]),
            "cambiar la IP no toca el puente de las VMs"
        );
        new[3].vlan = Some(6);
        assert_eq!(side(&old, &new).0, ["v5"]);
        let moved = [nic("eno1"), nic("eno2"), bridge("br1", &["eno1"], ip)];
        assert_eq!(
            side(&old, &moved),
            (vec!["br0".into(), "v5".into()], vec!["eno1".into()])
        );
    }

    #[test]
    fn reads_the_live_state() {
        let json = r#"[{"ifname":"lo","flags":["UP","LOWER_UP"],"addr_info":[]},
            {"ifname":"eno1","flags":["BROADCAST","UP"],"master":"br0","address":"aa:bb:cc:dd:ee:01","addr_info":[]},
            {"ifname":"br0","flags":["UP","LOWER_UP"],"address":"aa:bb:cc:dd:ee:01","addr_info":[
              {"family":"inet","local":"192.168.1.10","prefixlen":24,"scope":"global"},
              {"family":"inet6","local":"fe80::1","prefixlen":64,"scope":"link"}]}]"#;
        let live = parse_live(json).unwrap();
        assert_eq!(live.len(), 2);
        assert_eq!(
            (live[0].up, live[0].master.as_deref()),
            (false, Some("br0"))
        );
        assert_eq!(live[1].addresses, ["192.168.1.10/24"]);
    }
}
