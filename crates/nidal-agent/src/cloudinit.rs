//! cloud-init NoCloud: render de meta-data, user-data y network-config, y la ISO `cidata`.
//!
//! JSON es YAML válido, así que se genera con `serde_json`: el escapado es correcto por
//! construcción y no hay riesgo de inyección de YAML.

use std::path::Path;

use nidal_common::InstanceSpec;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum CloudInitError {
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("xorriso falló ({status}): {stderr}")]
    Xorriso {
        status: std::process::ExitStatus,
        stderr: String,
    },
}

pub struct Rendered {
    pub meta_data: String,
    pub user_data: String,
    pub network_config: String,
}

/// Un disco que ya arrancó en otra VM (clon o imagen guardada) trae su `machine-id`: se renueva una
/// vez, en el primer arranque de la VM nueva.
const NEW_MACHINE_ID: &str = "set -- /var/lib/cloud/instances/*; [ $# -gt 1 ] && command -v systemd-machine-id-setup || exit 0; \
     rm -f /etc/machine-id /var/lib/dbus/machine-id; systemd-machine-id-setup; \
     [ ! -d /var/lib/dbus ] || ln -s /etc/machine-id /var/lib/dbus/machine-id";

/// Usuario y claves cambiados después del primer arranque, si no son los últimos que se aplicaron.
/// cloud-init solo los mira en el primero, y repetir su módulo bloquearía la contraseña que el usuario
/// se haya puesto: solo se usa para crear un usuario nuevo. Las claves se añaden; no quita ninguna.
const UPDATE_USER: &str = r#"set -e
last=/var/lib/cloud/instance/nidal-user; new=$1; u=$2; shift 2
[ "$(cat $last 2>/dev/null)" != "$new" ] || exit 0
if ! ls /var/lib/cloud/instance/sem/config_users* >/dev/null 2>&1; then :
elif ! id "$u" >/dev/null 2>&1; then cloud-init single --name users-groups --frequency always
else
  h=$(getent passwd "$u" | cut -d: -f6); g=$(id -g "$u"); f=$h/.ssh/authorized_keys
  [ -d "$h/.ssh" ] || install -d -m 700 -o "$u" -g "$g" "$h/.ssh"
  [ -e "$f" ] || install -m 600 -o "$u" -g "$g" /dev/null "$f"
  [ -z "$(tail -c 1 "$f")" ] || echo >> "$f"
  for k; do grep -qxF -e "$k" "$f" || printf '%s\n' "$k" >> "$f"; done
  ! command -v restorecon >/dev/null || restorecon -R "$h/.ssh"
fi
echo "$new" > $last
"#;

pub fn render(spec: &InstanceSpec) -> Result<Rendered, serde_json::Error> {
    let meta: Value = json!({ "instance-id": spec.id, "local-hostname": spec.name });
    let who = serde_json::to_vec(&(&spec.user, &spec.ssh_keys))?;
    let who: String = Sha256::digest(&who)[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut update_user = ["sh", "-c", UPDATE_USER, "nidal-user"]
        .map(String::from)
        .to_vec();
    update_user.extend([who, spec.user.clone()]);
    update_user.extend(spec.ssh_keys.iter().cloned());
    let mut user: Value = json!({
        "users": [{
            "name": spec.user,
            "sudo": "ALL=(ALL) NOPASSWD:ALL",
            "shell": "/bin/bash",
            "ssh_authorized_keys": spec.ssh_keys,
        }],
        "ssh_pwauth": false,
        "package_update": false,
        // La red del disco cloud-init se aplica en cada arranque, no solo en el primero: puede cambiar.
        "updates": { "network": { "when": ["boot-new-instance", "boot"] } },
        "bootcmd": [
            ["cloud-init-per", "instance", "nidal-machine-id", "sh", "-c", NEW_MACHINE_ID],
            update_user,
        ],
    });
    if spec.guest_agent {
        // Las imágenes cloud traen vacía la lista de paquetes.
        user["package_update"] = json!(true);
        user["packages"] = json!(["qemu-guest-agent"]);
        // En Debian y Ubuntu no arranca al instalarse, solo en el siguiente encendido.
        user["runcmd"] = json!([["systemctl", "start", "qemu-guest-agent"]]);
    }
    let nic = match (&spec.nic.ip_cidr, &spec.nic.gateway) {
        (Some(ip), Some(gw)) => json!({
            "match": { "macaddress": spec.nic.mac },
            "set-name": "eth0",
            "addresses": [ip],
            "routes": [{ "to": "default", "via": gw }],
            "nameservers": { "addresses": spec.nic.dns },
        }),
        // Red puente: la IP, la ruta y los DNS los da el DHCP de la red física.
        _ => json!({
            "match": { "macaddress": spec.nic.mac },
            "set-name": "eth0",
            "dhcp4": true,
            // Con el identificador por defecto (machine-id), un clon pediría la IP de la origen.
            "dhcp-identifier": "mac",
        }),
    };
    let net: Value = json!({ "version": 2, "ethernets": { "nic0": nic } });
    Ok(Rendered {
        meta_data: serde_json::to_string_pretty(&meta)?,
        user_data: format!("#cloud-config\n{}", serde_json::to_string_pretty(&user)?),
        network_config: serde_json::to_string_pretty(&net)?,
    })
}

/// Escribe los tres archivos en `<out>.d` y genera la ISO con etiqueta `cidata` en `out`. Si ya existe
/// se reescribe el mismo fichero: QEMU lo tiene abierto y el invitado lee el nuevo al reiniciar.
pub async fn build_seed(spec: &InstanceSpec, out: &Path) -> Result<(), CloudInitError> {
    let r = render(spec)?;
    let mut stage = out.as_os_str().to_owned();
    stage.push(".d");
    let stage = std::path::PathBuf::from(stage);
    tokio::fs::create_dir_all(&stage).await?;
    for (name, body) in [
        ("meta-data", &r.meta_data),
        ("user-data", &r.user_data),
        ("network-config", &r.network_config),
    ] {
        tokio::fs::write(stage.join(name), body).await?;
    }
    let iso = stage.with_extension("new");
    let _ = tokio::fs::remove_file(&iso).await;
    let result = Command::new("xorriso")
        .args(["-as", "mkisofs", "-o"])
        .arg(&iso)
        .args(["-V", "cidata", "-J", "-r"])
        .arg(&stage)
        .output()
        .await;
    tokio::fs::remove_dir_all(&stage).await?;
    let output = result?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(CloudInitError::Xorriso {
            status: output.status,
            stderr,
        });
    }
    tokio::fs::copy(&iso, out).await?;
    tokio::fs::remove_file(&iso).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nidal_common::{Firmware, ImageFormat, NicSpec};
    use uuid::Uuid;

    fn spec(key: &str) -> InstanceSpec {
        InstanceSpec {
            id: Uuid::nil(),
            name: "web-1".into(),
            vcpus: 2,
            memory_mb: 2048,
            firmware: Firmware::Bios,
            image: "debian-13".into(),
            image_format: ImageFormat::Qcow2,
            cdroms: [None, None],
            disk_bus: Default::default(),
            nic_model: Default::default(),
            extra_nics: vec![],
            data_disks: vec![],
            port_disks: vec![],
            disk_options: vec![],
            store: None,
            ha: false,
            cpu: None,
            tpm: false,
            secure_boot: false,
            display: Default::default(),
            balloon: false,
            cpu_limit: None,
            usb: vec![],
            folders: vec![],
            rtc_local: false,
            boot_order: vec![],
            guest_agent: false,
            container: None,
            root_hash: None,
            disk_gb: 10,
            nic: NicSpec {
                mac: "52:54:00:aa:bb:cc".into(),
                ip_cidr: Some("10.77.0.2/24".into()),
                gateway: Some("10.77.0.1".into()),
                dns: vec!["1.1.1.1".into(), "9.9.9.9".into()],
                bridge: "nidalbr0".into(),
                options: Default::default(),
            },
            user: "nidal".into(),
            ssh_keys: vec![key.into()],
        }
    }

    #[test]
    fn render_outputs_parse_as_json() {
        let r = render(&spec("ssh-ed25519 AAAA t@h")).unwrap();
        let meta: Value = serde_json::from_str(&r.meta_data).unwrap();
        assert_eq!(meta["local-hostname"], "web-1");
        let body = r.user_data.strip_prefix("#cloud-config\n").unwrap();
        let user: Value = serde_json::from_str(body).unwrap();
        assert_eq!(user["users"][0]["name"], "nidal");
        assert_eq!(user["ssh_pwauth"], false);
        assert_eq!(user["updates"]["network"]["when"][1], "boot");
        let net: Value = serde_json::from_str(&r.network_config).unwrap();
        let nic = &net["ethernets"]["nic0"];
        assert_eq!(nic["addresses"][0], "10.77.0.2/24");
        assert_eq!(nic["routes"][0]["via"], "10.77.0.1");
        assert_eq!(nic["nameservers"]["addresses"][1], "9.9.9.9");
    }

    #[test]
    fn guest_agent_is_installed_only_if_asked() {
        let user = |on| -> Value {
            let mut s = spec("ssh-ed25519 AAAA t@h");
            s.guest_agent = on;
            let r = render(&s).unwrap();
            serde_json::from_str(r.user_data.strip_prefix("#cloud-config\n").unwrap()).unwrap()
        };
        let on = user(true);
        assert_eq!(on["package_update"], true);
        assert_eq!(on["packages"][0], "qemu-guest-agent");
        assert_eq!(on["runcmd"][0][2], "qemu-guest-agent");
        let off = user(false);
        assert_eq!(off["package_update"], false);
        assert!(off.get("packages").is_none() && off.get("runcmd").is_none());
    }

    #[test]
    fn user_update_is_marked_by_its_contents() {
        let cmd = |key: &str| -> Vec<String> {
            let body = render(&spec(key)).unwrap().user_data;
            let v: Value =
                serde_json::from_str(body.strip_prefix("#cloud-config\n").unwrap()).unwrap();
            serde_json::from_value(v["bootcmd"][1].clone()).unwrap()
        };
        let (a, b) = (cmd("ssh-ed25519 AAAA"), cmd("ssh-ed25519 BBBB"));
        assert_ne!(a[4], b[4]);
        assert_eq!(a, cmd("ssh-ed25519 AAAA"));
        assert_eq!(a[5..], ["nidal", "ssh-ed25519 AAAA"]);
    }

    #[test]
    fn bridged_nic_uses_dhcp() {
        let mut s = spec("ssh-ed25519 AAAA t@h");
        (s.nic.ip_cidr, s.nic.gateway) = (None, None);
        let net: Value = serde_json::from_str(&render(&s).unwrap().network_config).unwrap();
        let nic = &net["ethernets"]["nic0"];
        assert_eq!(nic["dhcp4"], true);
        assert_eq!(nic["dhcp-identifier"], "mac");
        assert!(nic.get("addresses").is_none());
    }

    #[test]
    fn hostile_key_stays_escaped() {
        let evil = "ssh-ed25519 AAAA \"x\"\nruncmd: [rm, -rf, /]";
        let r = render(&spec(evil)).unwrap();
        let body = r.user_data.strip_prefix("#cloud-config\n").unwrap();
        let user: Value = serde_json::from_str(body).unwrap();
        assert_eq!(user["users"][0]["ssh_authorized_keys"][0], evil);
        assert!(!body.contains("\nruncmd"));
        assert!(user.get("runcmd").is_none());
    }

    #[tokio::test]
    async fn seed_iso_has_label_and_files() {
        if std::process::Command::new("xorriso")
            .arg("-version")
            .output()
            .is_err()
        {
            eprintln!("xorriso no está instalado: test omitido");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let iso = tmp.path().join("seed.iso");
        build_seed(&spec("ssh-ed25519 AAAA t@h"), &iso)
            .await
            .unwrap();
        assert!(!tmp.path().join("seed.iso.d").exists());
        // QEMU sigue leyendo el mismo fichero cuando se rehace.
        let inode = |p: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap());
        let before = inode(&iso);
        build_seed(&spec("ssh-ed25519 BBBB t@h"), &iso)
            .await
            .unwrap();
        assert_eq!(inode(&iso), before);
        assert!(!tmp.path().join("seed.iso.new").exists());

        let ls = std::process::Command::new("xorriso")
            .arg("-indev")
            .arg(&iso)
            .args(["-ls"])
            .output()
            .unwrap();
        let ls = String::from_utf8_lossy(&ls.stdout);
        for f in ["meta-data", "user-data", "network-config"] {
            assert!(ls.contains(f), "falta {f} en {ls}");
        }
        // Etiqueta de volumen: campo de 32 bytes en el offset 0x8028 del descriptor primario.
        let bytes = std::fs::read(&iso).unwrap();
        assert_eq!(
            std::str::from_utf8(&bytes[0x8028..0x8028 + 6]).unwrap(),
            "cidata"
        );
    }
}
