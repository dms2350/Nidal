<p align="center">
  <img src="docs/assets/logo.svg" alt="Logo de Nidal: un nido con tres huevos" width="160">
</p>

# Nidal

Plataforma de virtualización ligera escrita en Rust para gestionar máquinas virtuales KVM en servidores Linux, desde un *homelab* de un nodo hasta un clúster pequeño.

> **Estado: experimental (Fase 1 completada).** Funciona en un solo nodo y por API/CLI. Todavía no tiene interfaz web y no está pensado para producción.

## Qué hace hoy

- Crea, arranca, apaga, pausa y borra VMs con **QEMU/KVM**. Cada VM corre como servicio de systemd y **sobrevive a reinicios del servidor de Nidal**.
- Discos **qcow2** copy-on-write sobre imágenes cloud y configuración inicial con **cloud-init** (usuario, claves SSH, hostname, IP fija).
- Red con **bridge + NAT** y asignación automática de IPs.
- **API REST** con documentación OpenAPI (`/api/openapi.json`), servida solo por **HTTPS** con certificado propio.
- Login con cookie de sesión y **tokens de API** revocables.
- **Reconciliación**: al arrancar y cada 30 s, Nidal compara la base de datos con lo que corre de verdad en el host.
- CLI `nidal`.

```
$ nidal vm create --name web --image debian-13 --cpu 2 --ram 2048
web Running ip=10.77.0.2
ssh nidal@10.77.0.2
```

En las pruebas, la VM acepta SSH entre 7 y 10 s después del `create`.

## Requisitos

- Linux x86_64 con KVM (`/dev/kvm`) y systemd. Probado en **Debian 13** y en **WSL2** con Ubuntu 24.04.
- Ejecutar `nidal-server` como **root**: gestiona bridges, NAT y procesos de QEMU.

En Debian o Ubuntu:

```bash
sudo apt install -y qemu-system-x86 qemu-utils ovmf xorriso nftables build-essential git curl
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust estable (edición 2024)
```

`build-essential` es necesario: Rust usa el compilador de C del sistema para enlazar.

Si el host tiene **Docker**, este deja la política `FORWARD` del cortafuegos en `DROP` y las VMs se quedan sin Internet. Nidal todavía no lo gestiona solo; permite el tráfico del bridge con:

```bash
sudo iptables -I FORWARD -i nidalbr0 -j ACCEPT
sudo iptables -I FORWARD -o nidalbr0 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
```

`scripts/check-env.sh` comprueba todo lo anterior:

```bash
sudo bash scripts/check-env.sh /var/lib/nidal
```

## Inicio rápido

```bash
# 1. Descargar y compilar
git clone https://github.com/dms2350/Nidal.git && cd Nidal
cargo build --release

# 2. Descargar y verificar la imagen de Debian 13
sudo bash scripts/fetch-image.sh /var/lib/nidal

# 3. Arrancar el servidor (escucha en https://0.0.0.0:8443)
sudo NIDAL_ADMIN_PASSWORD='cambia-esto' ./target/release/nidal-server --data-dir /var/lib/nidal

# 4. En otra terminal: iniciar sesión con la CLI
NIDAL_PASSWORD='cambia-esto' ./target/release/nidal login \
  --server https://localhost:8443 --ca-cert /var/lib/nidal/tls/ca.pem

# 5. Crear una VM (usa ~/.ssh/id_ed25519.pub por defecto)
./target/release/nidal vm create --image debian-13 --cpu 2 --ram 2048
./target/release/nidal vm list
```

Si no defines `NIDAL_ADMIN_PASSWORD`, el servidor genera una contraseña aleatoria para el usuario `admin` y la muestra una sola vez en el log.

Opciones del servidor: `nidal-server --help`. Todas admiten variable de entorno (`NIDAL_DATA_DIR`, `NIDAL_LISTEN`, `NIDAL_VM_DNS`, …).

## Estructura

| Crate | Qué contiene |
|---|---|
| `nidal-common` | Tipos compartidos, validación de entradas y el trait `NodeApi` entre control y agente |
| `nidal-agent` | QEMU/QMP, systemd, discos, cloud-init y red |
| `nidal-control` | Base de datos SQLite, autenticación, API REST y reconciliación |
| `nidal-server` | Binario único: control + agente + HTTPS |
| `nidal-cli` | CLI `nidal` |

Arquitectura, decisiones y hoja de ruta: [docs/nidal_arquitectura_y_roadmap.md](docs/nidal_arquitectura_y_roadmap.md). Plan detallado de la Fase 1: [docs/fase1-plan.md](docs/fase1-plan.md).

## Desarrollo

```bash
cargo fmt --all --check
SQLX_OFFLINE=true cargo clippy --workspace --all-targets -- -D warnings
SQLX_OFFLINE=true cargo test --workspace
```

- Las consultas SQL se comprueban en compilación con sqlx. Si cambias alguna, regenera la caché con `cargo sqlx prepare --workspace -- --all-targets` y sube `.sqlx/`.
- Los tests que necesitan root y KVM están marcados `#[ignore]`.
- El test de extremo a extremo arranca un servidor, crea una VM real y comprueba SSH, reinicios y borrado:

  ```bash
  sudo -E MAX_SECS=15 bash tests/e2e-fase1.sh
  ```

## Hoja de ruta

- **Fase 1** — MVP de un nodo, API y CLI. ✅
- **Fase 2** — Interfaz web, consolas VNC y serie en el navegador, métricas en vivo, instalación desde ISO.
- **Fase 3** — LVM-thin, snapshots, backups, varios proyectos con RBAC y cuotas, firewall por VM.
- **Fase 4** — Multinodo.
- **ISO instalable** desde USB, en paralelo a partir de la Fase 2.

## Licencia

Nidal se distribuye bajo la [GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0). Puedes usarlo, modificarlo y redistribuirlo; si ofreces una versión modificada a otros a través de la red, debes publicar su código fuente bajo la misma licencia.
