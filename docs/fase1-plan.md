# Nidal: plan detallado de la Fase 1 (MVP single-node, API y CLI)

> Fuente de verdad: `docs/nidal_arquitectura_y_roadmap.md`. Este plan desarrolla la Fase 1 de la sección 5 y respeta los no-objetivos de la sección 1.2: nada de contenedores, HA, almacenamiento distribuido, live migration, Firecracker ni arquitecturas distintas de x86_64.
> Fecha: 2026-12-16. Punto de partida: un esqueleto con `Cargo.toml` de workspace, `nidal-common` (`VERSION`, `Health`), `nidal-control` (`router()` con `GET /api/health`), `nidal-agent` vacío, `nidal-server` en HTTP 127.0.0.1:8080 y `nidal-cli`, que solo imprime la versión.

**Entregable de la fase:** `nidal vm create --image debian-13 --cpu 2 --ram 2048` y SSH a la VM en menos de 15 s, con la imagen ya descargada.

## Tabla resumen

Leyenda de entorno:
- **P**: puro. Basta con Linux/WSL sin privilegios ni binarios externos, y corre en el CI estándar.
- **H**: necesita herramientas del host (`qemu-img`, `xorriso`, `nft`) pero no root.
- **K**: necesita `/dev/kvm`.
- **R**: necesita root (CAP_NET_ADMIN y `systemd-run` en modo sistema).

| ID | Tarea | Crate o archivos principales | Depende de | Est. | Entorno | Paralelizable |
|---|---|---|---|---|---|---|
| T00 | Comprobación del entorno (WSL: systemd, KVM, bridge, tun, nft) | `scripts/check-env.sh` | — | 0,5 d | R | Sí (ola 0) |
| T01 | Configuración de `nidal-server` (clap) y logs (tracing) | `nidal-server` | — | 0,5 d | P | Sí (ola 1) |
| T02 | SQLite + sqlx + migración inicial + proyecto `default` | `migrations/`, `nidal-control/src/db.rs` | — | 1 d | P | Sí (ola 1) |
| T03 | Tipos de dominio, validación y trait `NodeApi` | `nidal-common` | — | 1 d | P | Sí (ola 1) |
| T04 | Generador tipado de argumentos de QEMU + snapshots | `nidal-agent/src/qemu.rs` | T03 (solo `Firmware`) | 1 d | P | Sí (ola 1) |
| T05 | Cliente QMP propio | `nidal-agent/src/qmp.rs` | — | 1 d | P | Sí (ola 1) |
| T06 | Almacenamiento en directorio (imágenes, overlays qcow2, VARS de OVMF) | `nidal-agent/src/storage.rs` | — | 1 d | H | Sí (ola 1) |
| T07 | cloud-init NoCloud (render + ISO seed) | `nidal-agent/src/cloudinit.rs` | — | 1 d | P / H | Sí (ola 1) |
| T08 | Red: bridge, tap al bridge, ip_forward y NAT | `nidal-agent/src/net.rs` | T00 | 1,5 d | R | Sí (ola 2) |
| T09 | Agente: ciclo de vida con systemd + QMP (implementa `NodeApi`) | `nidal-agent/src/lib.rs`, `systemd.rs` | T03–T08 | 2 d | K + R | No (ola 3) |
| T09b | (Condicional) lanzador alternativo sin systemd | `nidal-agent/src/systemd.rs` | T00, T09 | 0,5 d | K + R | Solo si T00 falla |
| T10 | Autenticación: argon2, sesión por cookie, tokens de API | `nidal-control/src/auth.rs` | T02 | 2 d | P | Sí (ola 2) |
| T11 | HTTPS con CA local + certificado autofirmado (rcgen + axum-server) | `nidal-server/src/tls.rs` | T01 | 1 d | P | Sí (ola 2) |
| T12 | API REST de VMs e imágenes + OpenAPI (utoipa) + IPAM | `nidal-control/src/api/*` | T02, T03, T10 | 2 d | P | Sí (ola 3) |
| T13 | Reconciliación al arrancar y periódica | `nidal-control/src/reconcile.rs` | T02, T03, T12 | 1 d | P | Sí (ola 4) |
| T14 | Ensamblado en `nidal-server` | `nidal-server/src/main.rs` | T09, T11, T12, T13 | 0,5 d | K + R | No (ola 5) |
| T15 | CLI `nidal` (login, vm create/list/start/stop/delete) | `nidal-cli` | T11, T12 | 1 d | P | Sí (ola 4) |
| T16 | Script para descargar y verificar la imagen `debian-13` | `scripts/fetch-image.sh` | — | 0,25 d | H | Sí (ola 1) |
| T17 | Test E2E del entregable (SSH < 15 s, supervivencia de QEMU) | `tests/e2e-fase1.sh` | T14, T15, T16 | 1 d | K + R | No (ola 6) |
| T18 | CI en GitHub Actions (unitarios + E2E con KVM) | `.github/workflows/ci.yml` | T02 (job 1), T17 (job 2) | 1 d | — | Job 1 desde la ola 2 |

Total orientativo: unos 21 días de trabajo, dentro de las 8 semanas que da la hoja de ruta, con margen para imprevistos de QEMU y de red.

### Olas de ejecución (orden por dependencias)

```
Ola 0: T00
Ola 1: T01  T02  T03  T04  T05  T06  T07  T16           (todas en paralelo)
Ola 2: T08 (T00)   T10 (T02)   T11 (T01)   T18-job1 (T02)
Ola 3: T09 (T03..T08)   T12 (T02,T03,T10)
Ola 4: T13 (T12)   T15 (T11,T12)   [T09b si T00 lo exige]
Ola 5: T14
Ola 6: T17 -> T18-job2
```

Cambio respecto al orden propuesto: la seguridad (T10, T11) va antes que la API de VMs (T12), porque el roadmap pide autenticación "desde el primer endpoint". Así ningún handler de VMs nace sin protección. La reconciliación (T13) va después de la API porque comparte con ella el estado y el candado por instancia.

---

## 0. Decisiones de diseño que fija este plan

Están ya decididas para que el programador no tenga que elegir. Las que necesitan confirmación del usuario están en la sección "Decisiones abiertas".

1. **El agente no tiene estado ni base de datos.** `nidal-agent` recibe en cada llamada la especificación completa de la instancia (`InstanceSpec`) y observa el host: systemd, QMP y el sistema de archivos. La DB es exclusiva de `nidal-control`. Así la frontera ya está lista para pasar a gRPC en la Fase 4.
2. **Trait `NodeApi` en `nidal-common`**, con `async-trait` para poder usar `Arc<dyn NodeApi>`. Tiene ya dos implementaciones: el agente real y un `FakeNode` en los tests de `nidal-control`. Sin el fake no se podrían probar la API ni la reconciliación sin KVM.
3. **QEMU se lanza como servicio transitorio de systemd**, no como `--scope`: `systemd-run --unit nidal-vm-<uuid> --collect ...`. Con un servicio, el padre es PID 1, el proceso vive en su propio cgroup y sobrevive a la caída del agente sin depender de `-daemonize`. El estado se consulta con `systemctl show`. El roadmap admite las dos opciones ("`systemd-run --scope` o unidad transitoria").
4. **El tap lo crea QEMU, no el agente.** El kernel no permite crear tun/tap por rtnetlink (`tun` rechaza `RTM_NEWLINK`; hace falta el ioctl `TUNSETIFF`). QEMU, como root, crea el tap con `-netdev tap,ifname=...,script=no,downscript=no` y arranca congelado con `-S`. El agente, vía **rtnetlink**, lo engancha al bridge y lo levanta, y después envía `cont` por QMP. El tap desaparece con QEMU, así que no hay taps huérfanos que limpiar.
5. **Sin servidor DHCP.** La IP es estática, asignada por IPAM en la DB y entregada por el `network-config` de NoCloud. Esto evita dnsmasq y ahorra segundos de arranque.
6. **Cliente QMP propio.** El crate `qapi` (0.15.0) no publica desde 2024-09-09, y el protocolo es pequeño: JSON por líneas, saludo, `qmp_capabilities` y respuestas en orden sin OOB. Se abre una conexión por operación.
7. **YAML de cloud-init generado con `serde_json`.** JSON es YAML válido: `#cloud-config\n` seguido del objeto JSON sirve para user-data, y lo mismo vale para meta-data y network-config. No hace falta `serde_yaml`, y desaparece el riesgo de inyección de YAML.
8. **La ISO seed se genera con `xorriso`**, que ya está instalado y está en Debian. Se adjunta a la VM como un segundo disco virtio-blk de solo lectura: NoCloud busca la etiqueta `cidata` en cualquier dispositivo de bloque.
9. **NAT con `nft -f -`** y una tabla propia `ip nidal`, que se reemplaza de forma atómica e idempotente. El `nftables` gestionado por instancia sigue siendo de la Fase 3.
10. **Las operaciones de VM son síncronas en el handler**, con un candado por instancia. La tabla `tasks` se crea en la migración, como pidió el usuario, pero el historial de tareas con progreso es un punto explícito de la Fase 2 y no se usa todavía.
11. **Rutas del host:** `--data-dir` (por defecto `/var/lib/nidal`) contiene `nidal.db`, `tls/`, `images/<nombre>.qcow2` e `instances/<uuid>/{disk0.qcow2, seed.iso, OVMF_VARS.fd}`. `--run-dir` (por defecto `/run/nidal`) contiene `<uuid>/{qmp.sock, serial.sock}`. **En WSL nada de esto puede estar en `/mnt/c`**: los sockets Unix y los bloqueos de SQLite no funcionan bien en drvfs. Solo el código vive en `/mnt/c`.
12. **Firmware por defecto: BIOS (SeaBIOS)**, que arranca más rápido. UEFI está soportado en el generador y en el almacenamiento, con VARS copiados por VM.

## 1. Versiones de crates verificadas (docs.rs / crates.io, 2026-12-16)

| Crate | Versión | Features / notas |
|---|---|---|
| `sqlx` | **0.9** (0.9.1) | `default-features = false`, features `runtime-tokio`, `sqlite` (incluye SQLite *bundled*, sin depender de la libsqlite del sistema), `migrate`, `macros`. `sqlx::migrate!("../../migrations")` embebe las migraciones. `sqlx-cli` 0.9 para `cargo sqlx prepare`. Ojo: sqlx codifica `uuid::Uuid` como BLOB en SQLite; usar `TEXT` con `uuid::fmt::Hyphenated` o `String`. |
| `axum` | **0.8** (0.8.9) | Rutas con `{id}` (no `:id`). `Router<()>` tras `.with_state`. |
| `axum-extra` | **0.12** | Feature `cookie` (`CookieJar`). |
| `utoipa` | **6** (6.0.0) | Features `axum_extras`, `uuid`. |
| `utoipa-axum` | **0.3** | `OpenApiRouter::new().routes(routes!(h)).split_for_parts()`. |
| `rtnetlink` | **0.24** (0.24.0) | `new_connection()`, `LinkBridge::new(name)` (ya lo crea en estado up), `LinkMessageBuilder::controller(idx)` / `.up()`, `handle.address().add(...)`. **No crea taps** (ver decisión 4). Confirmar en docs.rs al implementar cómo se construye un `LinkUnspec` para modificar un enlace existente por índice. |
| `argon2` | **0.6** (0.6.0) | Argon2id con parámetros por defecto: `Argon2::default().hash_password(pw)?` genera la sal internamente (requiere la feature `getrandom`) y `PasswordHash::new` + `verify_password` comprueban. La API cambió respecto a 0.5: no hay `SaltString`/`OsRng` en el ejemplo. |
| `axum-server` | **0.9** (0.9.2) | Feature `tls-rustls` (proveedor aws-lc-rs). `axum_server::bind_rustls(addr, RustlsConfig)`, apagado ordenado con `Handle`. Compatible con axum 0.8 vía `into_make_service`. |
| `rcgen` | **0.14** (0.14.12) | `CertificateParams::new(sans)`, `.is_ca`, `.self_signed(&key)`, `.signed_by(&pubkey, &Issuer)`. |
| `qapi` | 0.15.0 (2024-09) | **No se usa**: se hace un cliente propio (decisión 6). |
| `reqwest` | **0.13** | Feature `json`. `ClientBuilder::add_root_certificate` para la CA de Nidal. |
| `clap` | **4.6** | Features `derive`, `env`. |
| `async-trait` | 0.1 | Para `dyn NodeApi`. |
| `uuid` | 1 | Features `v4`, `serde`. |
| `sha2` | **0.11** | Hash de tokens opacos. |
| `serde_json` | 1 | QMP y cloud-init. |
| `tracing` / `tracing-subscriber` | 0.1 / 0.3 | Logs. |
| `insta` (dev) | **1.49** | Snapshots del generador de QEMU. |
| `tempfile` (dev) | 3 | Directorios temporales en tests. |
| `tokio` | 1 | Añadir features `process`, `fs`, `time`, `io-util`, `sync`. |

QMP (documentación oficial de QEMU): al conectar llega el saludo `{"QMP": {...}}`. Después hay que enviar `{"execute":"qmp_capabilities"}` y esperar `{"return":{}}`. Los comandos tienen la forma `{"execute": "...", "arguments": {...}, "id": ...}` y la respuesta es `{"return": ...}` o `{"error": {"class": "...", "desc": "..."}}`. Entre respuestas pueden llegar eventos `{"event": "...", "data": ..., "timestamp": ...}`. Sin OOB, las respuestas llegan en orden. Comandos que se usan: `system_powerdown`, `stop`, `cont`, `quit` y `query-status` (`status` ∈ `running`, `paused`, `shutdown`, `internal-error`, `io-error`, `guest-panicked`, ...).

---

## 2. Tareas

### T00. Comprobación del entorno (WSL y CI)

- **Objetivo:** confirmar antes de escribir código de sistema que el entorno soporta todo lo necesario.
- **Archivos:** `scripts/check-env.sh` (bash; termina con código ≠ 0 si falta algo y explica cómo arreglarlo).
- **Comprueba:**
  1. systemd como PID 1: `[ "$(ps -p 1 -o comm=)" = systemd ]` y `systemctl is-system-running` (vale `running` o `degraded`). Si falla en WSL: añadir `[boot]\nsystemd=true` a `/etc/wsl.conf` y ejecutar `wsl --shutdown` desde Windows. Si no se puede activar, ejecutar **T09b**.
  2. `/dev/kvm` legible y escribible.
  3. `sudo ip link add nidalchk0 type bridge && sudo ip link del nidalchk0`.
  4. `sudo ip tuntap add mode tap nidalchk1 && sudo ip link del nidalchk1` (módulo tun).
  5. `sudo nft list ruleset` (nf_tables en el kernel de WSL) y `nft` instalado.
  6. `qemu-system-x86_64 --version`, `qemu-img --version`, `xorriso -version`, `/usr/share/OVMF/OVMF_CODE_4M.fd` y `/usr/share/OVMF/OVMF_VARS_4M.fd`.
  7. `--data-dir` y `--run-dir` en ext4/tmpfs, no en drvfs: `stat -f -c %T <dir>` no debe devolver `v9fs` ni `9p`.
  8. Avisar si `wslinfo --networking-mode` devuelve `mirrored` (no probado con bridge + NAT).
  9. Avisar si hay iptables/nft con política `FORWARD DROP` (típico con Docker).
- **Aceptación:** `sudo bash scripts/check-env.sh` termina con 0 en la WSL de desarrollo y el resultado se anota en el PR (en especial si systemd está activo).
- **Dependencias:** ninguna. **Entorno:** R.

### T01. Configuración de `nidal-server` y logs

- **Objetivo:** sustituir la dirección fija por argumentos y añadir logs.
- **Archivos:** `crates/nidal-server/Cargo.toml`, `crates/nidal-server/src/main.rs`, `Cargo.toml` (añadir `clap`, `tracing` y `tracing-subscriber` a `workspace.dependencies`).
- **Contenido:** `struct Config` con clap derive y `env`:
  - `--data-dir` (`NIDAL_DATA_DIR`, por defecto `/var/lib/nidal`)
  - `--run-dir` (`/run/nidal`)
  - `--listen` (`0.0.0.0:8443`)
  - `--tls-san` (repetible)
  - `--vm-dns` (por defecto `1.1.1.1,9.9.9.9`)

  `tracing_subscriber::fmt().with_env_filter(...)`. En esta tarea sigue sirviendo HTTP; TLS llega en T11.
- **Aceptación:** `nidal-server --help` lista las opciones; `NIDAL_DATA_DIR=/tmp/x nidal-server` crea el directorio y registra un log con la configuración efectiva.
- **Dependencias:** ninguna. **Entorno:** P.

### T02. SQLite, sqlx y migración inicial

- **Objetivo:** persistencia con migraciones embebidas y `project_id` en todas las tablas de recursos.
- **Archivos:**
  - `migrations/0001_init.sql`
  - `crates/nidal-control/src/db.rs` (`pub async fn connect(path) -> SqlitePool` con `create_if_missing(true)`, `journal_mode(Wal)`, `foreign_keys(true)` y `sqlx::migrate!("../../migrations").run(&pool)`)
  - `crates/nidal-control/Cargo.toml`
  - `.sqlx/` (caché offline, en el repositorio)
  - `.env.example` con `DATABASE_URL=sqlite://$HOME/nidal-dev.db`
- **Esquema** (IDs `TEXT` con UUID con guiones; fechas `INTEGER` en segundos Unix; `STRICT` en todas las tablas):
  - `projects(id PK, name UNIQUE, created_at)`. La migración inserta `default` con un UUID fijo, que se expone como constante `DEFAULT_PROJECT_ID` en `nidal-common`.
  - `users(id PK, username UNIQUE, password_hash, created_at)` y `sessions(token_hash PK, user_id FK ON DELETE CASCADE, expires_at)`: son identidad, no recursos, así que no llevan `project_id` (ver la decisión abierta D9).
  - `api_tokens(id PK, project_id FK, user_id FK, name, token_hash UNIQUE, created_at, last_used_at NULL, revoked_at NULL)`.
  - `images(id PK, project_id FK, name, format, path, size_bytes, created_at, UNIQUE(project_id,name))`.
  - `networks(id PK, project_id FK, name, bridge, cidr, gateway, UNIQUE(project_id,name))`. La migración inserta `default`: bridge `nidalbr0`, cidr `10.77.0.0/24`, gateway `10.77.0.1` (ver D3).
  - `instances(id PK, project_id FK, name, vcpus, memory_mb, firmware CHECK IN ('bios','uefi'), image_id FK, disk_gb, cloud_user, ssh_keys (JSON text), desired_state CHECK IN ('running','stopped'), observed_state CHECK IN ('running','stopped','paused','error'), created_at, UNIQUE(project_id,name))`.
  - `volumes(id PK, project_id FK, instance_id FK NULL ON DELETE CASCADE, path, size_bytes, backing_image_id FK NULL)`.
  - `nics(id PK, project_id FK, instance_id FK ON DELETE CASCADE, network_id FK, mac UNIQUE, ip, UNIQUE(network_id, ip))`.
  - `tasks(id PK, project_id FK, kind, target_id NULL, status CHECK IN ('queued','running','succeeded','failed'), error NULL, user_id FK NULL, created_at, finished_at NULL)`. No se usa en la Fase 1.
- **Flujo de sqlx:** las consultas con `sqlx::query!`/`query_as!`. Tras cada cambio de SQL hay que ejecutar `cargo sqlx prepare --workspace` y subir `.sqlx/`. El CI compila con `SQLX_OFFLINE=true`.
- **Aceptación:** `cargo test -p nidal-control db::` con tests sobre `sqlite::memory:`:
  - (a) las migraciones se aplican dos veces sin error;
  - (b) existen el proyecto y la red `default`;
  - (c) un test recorre `sqlite_master` y `pragma_table_info` y falla si alguna tabla que no sea `projects`, `users`, `sessions` o `_sqlx_migrations` carece de `project_id`.
- **Dependencias:** ninguna. **Entorno:** P.

### T03. Tipos de dominio, validación y trait `NodeApi`

- **Objetivo:** un único vocabulario compartido por el agente, el control y la CLI.
- **Archivos:** `crates/nidal-common/src/lib.rs` (o los módulos `model.rs`, `validate.rs` y `node.rs`) y `crates/nidal-common/Cargo.toml` (`utoipa`, `uuid`, `async-trait`, `anyhow`).
- **Contenido:**
  - Enums `Firmware { Bios, Uefi }`, `DesiredState { Running, Stopped }` y `ObservedState { Running, Stopped, Paused, Error }`, todos con serde en minúsculas y `ToSchema`.
  - DTO de entrada de la API: `CreateInstanceRequest { name: Option<String>, image: String, vcpus: u32, memory_mb: u32, disk_gb: Option<u32> (por defecto 10), firmware: Option<Firmware>, user: Option<String> (por defecto "nidal"), ssh_keys: Vec<String> }`.
  - DTO de salida de la API: `Instance { id, name, vcpus, memory_mb, firmware, image, ip, desired_state, observed_state }`.
  - Especificación para el agente: `InstanceSpec { id: Uuid, name, vcpus, memory_mb, firmware, image: String, disk_gb, nic: NicSpec { mac, ip_cidr, gateway, dns: Vec<String>, bridge }, user, ssh_keys }`. El nombre del tap se deriva: `nv` + 12 hex del id. La unidad también: `nidal-vm-<id>`.
  - `NetworkSpec { bridge, gateway_cidr, cidr }`.
  - `fn validate(&CreateInstanceRequest) -> Result<(), Vec<FieldError>>`:
    - nombre de hostname `^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$`;
    - `vcpus` 1..=64; `memory_mb` 256..=262144; `disk_gb` 1..=2048;
    - `user` `^[a-z_][a-z0-9_-]{0,31}$` y distinto de `root`;
    - al menos una clave SSH, cada una de una sola línea y empezando por `ssh-ed25519 `, `ssh-rsa `, `ecdsa-sha2-` o `sk-`.
  - Trait:
    ```rust
    #[async_trait::async_trait]
    pub trait NodeApi: Send + Sync {
        async fn ensure_network(&self, net: &NetworkSpec) -> anyhow::Result<()>;
        async fn list_images(&self) -> anyhow::Result<Vec<ImageInfo>>;      // name, path, size
        async fn create_instance(&self, spec: &InstanceSpec) -> anyhow::Result<()>; // disco + seed (+ VARS)
        async fn start(&self, spec: &InstanceSpec) -> anyhow::Result<()>;
        async fn shutdown(&self, id: Uuid, timeout: Duration) -> anyhow::Result<()>; // ACPI
        async fn destroy(&self, id: Uuid) -> anyhow::Result<()>;
        async fn pause(&self, id: Uuid) -> anyhow::Result<()>;
        async fn resume(&self, id: Uuid) -> anyhow::Result<()>;
        async fn delete_instance(&self, id: Uuid) -> anyhow::Result<()>;     // borra archivos
        async fn observe(&self, id: Uuid) -> anyhow::Result<ObservedState>;
        async fn list_live(&self) -> anyhow::Result<Vec<Uuid>>;
    }
    ```
- **Aceptación:** `cargo test -p nidal-common` con una tabla de casos válidos e inválidos de `validate`. Entre ellos, una clave con `\n` y un nombre `-abc` deben rechazarse.
- **Dependencias:** ninguna. **Entorno:** P.

### T04. Generador tipado de argumentos de QEMU

- **Objetivo:** una función pura `fn qemu_args(cfg: &QemuConfig) -> Vec<String>` que solo admite el conjunto cerrado de dispositivos.
- **Archivos:** `crates/nidal-agent/src/qemu.rs`, `crates/nidal-agent/src/snapshots/*.snap`, `crates/nidal-agent/Cargo.toml` (`insta` como dependencia de desarrollo).
- **`QemuConfig`:** `name`, `vcpus`, `memory_mb`, `firmware` (`Bios` | `Uefi { code: PathBuf, vars: PathBuf }`), `disk: PathBuf`, `seed: PathBuf`, `tap: String`, `mac: String`, `qmp_sock` y `serial_sock`. No tiene campos de texto libre que acaben en la línea de comandos sin validar. El nombre ya viene validado por T03, y las rutas las construye el agente. Hay que rechazar (o hacer `assert!`) rutas con `,`, que rompen la sintaxis de opciones de QEMU.
- **Salida esperada (orden fijo):**
  ```
  -name guest=<name> -no-user-config -nodefaults
  -machine q35,accel=kvm -cpu host -smp <vcpus> -m <memory_mb>
  -display none -S
  -qmp unix:<qmp_sock>,server=on,wait=off
  -chardev socket,id=serial0,path=<serial_sock>,server=on,wait=off -serial chardev:serial0
  -drive file=<disk>,if=none,id=disk0,format=qcow2 -device virtio-blk-pci,drive=disk0,bootindex=1
  -drive file=<seed>,if=none,id=seed0,format=raw,readonly=on -device virtio-blk-pci,drive=seed0
  -netdev tap,id=net0,ifname=<tap>,script=no,downscript=no -device virtio-net-pci,netdev=net0,mac=<mac>
  -device virtio-rng-pci
  [uefi] -drive if=pflash,format=raw,unit=0,readonly=on,file=<code> -drive if=pflash,format=raw,unit=1,file=<vars>
  ```
  `virtio-rng-pci` es el único añadido al conjunto de la sección 3: acelera la entropía en el arranque (claves de host SSH) y ayuda a los 15 s. Todas las opciones deben ser válidas tanto en QEMU 8.2 (Ubuntu 24.04) como en la versión de Debian 13.
- **Aceptación:** `cargo test -p nidal-agent qemu` con dos snapshots de `insta` (`bios` y `uefi`) y un test que comprueba que una ruta con `,` se rechaza. Además, en Linux con QEMU, una comprobación manual que no debe dar error de sintaxis: `qemu-system-x86_64 <args BIOS sin -S> -machine q35,accel=tcg` con discos de 1 MiB, cerrado inmediatamente con `timeout 2`.
- **Dependencias:** T03 (solo el enum `Firmware`; si T03 no está, se crea primero el enum). **Entorno:** P.

### T05. Cliente QMP propio

- **Objetivo:** hablar QMP sobre cualquier `AsyncRead + AsyncWrite`, para poder probarlo sin QEMU.
- **Archivos:** `crates/nidal-agent/src/qmp.rs`.
- **API:**
  - `Qmp::handshake(stream) -> Result<Qmp<S>>`: lee el saludo, envía `qmp_capabilities` y espera `return`.
  - `async fn execute(&mut self, cmd: &str, args: Option<Value>) -> Result<Value>`: escribe una línea JSON, lee líneas y **descarta las que tienen `"event"`**. Si llega `error`, devuelve `Err` con `class` y `desc`.
  - `Qmp::connect_unix(path)` para el uso real, con un timeout de 5 s por operación (`tokio::time::timeout`).

  Sin hilo de fondo ni multiplexación: una conexión por operación.
- **Aceptación:** `cargo test -p nidal-agent qmp` con un servidor falso sobre `tokio::io::duplex` que cubre:
  - (a) saludo, capabilities y `query-status`;
  - (b) un evento `STOP` intercalado antes de la respuesta;
  - (c) una respuesta `error` que se convierte en `Err` con la clase;
  - (d) un saludo inválido que da error.
- **Dependencias:** ninguna. **Entorno:** P.

### T06. Almacenamiento en directorio

- **Objetivo:** imágenes base y discos copy-on-write.
- **Archivos:** `crates/nidal-agent/src/storage.rs`.
- **Funciones:**
  - `list_images(data_dir)`: lista `images/*.qcow2`; el nombre es el nombre del archivo sin extensión. El tamaño virtual se lee con `qemu-img info --output=json`.
  - `create_disk(image_path, dst, size_gb)`: `qemu-img create -f qcow2 -F qcow2 -b <base> <dst> <size>G`. Si `size_gb` es menor que el tamaño virtual de la base, se devuelve un error claro.
  - `copy_ovmf_vars(dst)`: copia `/usr/share/OVMF/OVMF_VARS_4M.fd` como constante con la ruta.
  - `remove_instance_dir(id)`.

  Los comandos se lanzan con `tokio::process::Command` pasando los argumentos por separado, nunca a través de una shell.
- **Aceptación:** `cargo test -p nidal-agent storage` (marcado `#[ignore]` si no existe `qemu-img`, o con salida temprana documentada). Crea una base de 64 MiB en un `tempfile` y un overlay de 1 GiB, y comprueba que `qemu-img info --output=json` del overlay contiene `backing-filename` igual a la base y `virtual-size` igual a 1 GiB. Otro test comprueba que pedir menos tamaño que la base da error.
- **Dependencias:** ninguna. **Entorno:** H.

### T07. cloud-init NoCloud

- **Objetivo:** que la VM arranque con hostname, usuario, claves e IP estática.
- **Archivos:** `crates/nidal-agent/src/cloudinit.rs`.
- **Funciones:**
  - `render(spec) -> (meta_data, user_data, network_config)`, funciones puras con `serde_json`:
    - meta-data: `{"instance-id": <uuid>, "local-hostname": <name>}`.
    - user-data: `#cloud-config\n` + `{"users":[{"name":user,"sudo":"ALL=(ALL) NOPASSWD:ALL","shell":"/bin/bash","ssh_authorized_keys":[...]}],"ssh_pwauth":false,"package_update":false}`.
    - network-config v2: `{"version":2,"ethernets":{"nic0":{"match":{"macaddress":mac},"set-name":"eth0","addresses":[ip_cidr],"routes":[{"to":"default","via":gw}],"nameservers":{"addresses":dns}}}}`.
  - `build_seed(dir, out)`: escribe los tres archivos en un directorio temporal y ejecuta `xorriso -as mkisofs -o <out> -V cidata -J -r <dir>`.
- **Aceptación:**
  - P: `cargo test -p nidal-agent cloudinit::render` comprueba que cada salida se parsea como JSON (quitando la cabecera `#cloud-config`) y que una clave con comillas o `\n` acaba escapada.
  - H: un test de `build_seed`, `#[ignore]` si falta `xorriso`, comprueba que `xorriso -indev seed.iso -ls` muestra los tres archivos y que `blkid seed.iso` da `LABEL="cidata"`.
- **Dependencias:** ninguna. **Entorno:** P / H.

### T08. Red: bridge, tap y NAT

- **Objetivo:** que las VMs tengan red hacia el host y salida a Internet.
- **Archivos:** `crates/nidal-agent/src/net.rs` y `crates/nidal-agent/Cargo.toml` (`rtnetlink`).
- **Funciones:**
  - `ensure_bridge(net: &NetworkSpec)`:
    - si `nidalbr0` no existe, se crea con `LinkBridge::new`;
    - se le añade `gateway/prefix`, ignorando `EEXIST`;
    - se levanta;
    - `fs::write("/proc/sys/net/ipv4/ip_forward", "1")`;
    - NAT aplicado con `nft -f -` en una sola transacción:
      ```
      table ip nidal {}
      delete table ip nidal
      table ip nidal {
        chain postrouting { type nat hook postrouting priority srcnat; ip saddr <cidr> ip daddr != <cidr> masquerade; }
      }
      ```
  - `attach_tap(tap, bridge)`: resuelve los índices con `handle.link().get().match_name(...)` y hace `link().set(...)` con `.controller(br_idx).up()`. Reintenta hasta 2 s, porque el tap lo crea QEMU.
- **Aceptación:** tests `#[ignore]` ejecutados como root con `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER='sudo -E' cargo test -p nidal-agent net -- --ignored`:
  - (a) `ensure_bridge` dos veces seguidas sin error (idempotencia);
  - (b) `ip -j addr show nidalbr0` contiene `10.77.0.1/24`;
  - (c) `nft -j list table ip nidal` contiene `masquerade`;
  - (d) con un tap creado a mano (`ip tuntap add mode tap ntest0`), `attach_tap` deja `master nidalbr0` y estado UP. Al terminar, el test borra el tap.
- **Dependencias:** T00. **Entorno:** R.

### T09. Agente: ciclo de vida con systemd y QMP

- **Objetivo:** `nidal_agent::Agent { data_dir, run_dir }` implementa `NodeApi`.
- **Archivos:** `crates/nidal-agent/src/lib.rs` y `crates/nidal-agent/src/systemd.rs`.
- **Comportamiento:**
  - `create_instance`: crea `instances/<id>/`, el disco (T06), la seed (T07) y los VARS si es UEFI.
  - `start`:
    1. limpia y crea `run_dir/<id>/`;
    2. construye los argumentos (T04);
    3. `systemd-run --unit nidal-vm-<id> --collect --quiet --description "Nidal VM <name>" -- /usr/bin/qemu-system-x86_64 <args>`;
    4. espera el `qmp.sock` (sondeo cada 50 ms, máximo 5 s);
    5. `attach_tap` (T08);
    6. QMP `cont`.

    Si algo falla, `systemctl stop` de la unidad y devuelve el error.
  - `shutdown`: QMP `system_powerdown` y espera a que `systemctl show nidal-vm-<id>.service -p ActiveState --value` deje de ser `active`, hasta `timeout`. Si se agota, devuelve un error de tipo "timeout". QEMU se lanza **sin** `-no-shutdown`, así que sale cuando el invitado se apaga.
  - `destroy`: QMP `quit` y, si falla, `systemctl stop nidal-vm-<id>.service`.
  - `pause` / `resume`: QMP `stop` / `cont`.
  - `observe`: si la unidad no está `active`, devuelve `Stopped`. Si lo está, hace `query-status`: `running` → `Running`, `paused` → `Paused`, cualquier otro valor o QMP inaccesible → `Error`.
  - `list_live`: `systemctl list-units --type=service --all --plain --no-legend 'nidal-vm-*'`, quedándose con los que están `active`.
  - `delete_instance`: hace `destroy` si está viva y después `remove_instance_dir`.
  - `ensure_network` y `list_images` delegan en T08 y T06.
- **Aceptación** (`#[ignore]`, root + KVM, imagen en `NIDAL_TEST_IMAGE`):
  - (a) `create_instance` + `start`: `observe` devuelve `Running` y `systemctl is-active nidal-vm-<id>` da `active`;
  - (b) `pause` → `Paused`, `resume` → `Running`;
  - (c) `shutdown(60s)` → `Stopped` y la unidad desaparece;
  - (d) `start` + `destroy` → `Stopped` en menos de 2 s;
  - (e) `delete_instance` borra el directorio.

  Además: `ps -o cgroup= -p <pid de qemu>` muestra `nidal-vm-<id>.service` y no el cgroup del proceso de test.
- **Dependencias:** T03, T04, T05, T06, T07, T08. **Entorno:** K + R.

### T09b. (Condicional) Lanzador sin systemd

- **Solo si T00 demuestra que systemd no puede activarse** en la WSL de desarrollo. En CI y en Debian siempre hay systemd.
- **Objetivo:** un `enum Launcher { Systemd, Direct }` elegido al arrancar según si PID 1 es systemd. `Direct` lanza QEMU con `-daemonize -pidfile run_dir/<id>/qemu.pid`. `observe` y `list_live` leen el pidfile y comprueban `/proc/<pid>`, y `destroy` usa `kill`.
- **Limitación aceptada:** en modo `Direct`, QEMU queda en el cgroup del agente. Se deja un comentario `shortcut: sin cgroup propio, solo para desarrollo sin systemd`.
- **Aceptación:** los mismos casos (a) a (e) de T09 con `NIDAL_LAUNCHER=direct`.
- **Dependencias:** T00, T09. **Entorno:** K + R.

### T10. Autenticación: sesiones, tokens y argon2

- **Objetivo:** ningún endpoint, salvo `GET /api/health` y `POST /api/auth/login`, responde sin credenciales.
- **Archivos:** `crates/nidal-control/src/auth.rs` y `crates/nidal-control/Cargo.toml` (`argon2`, `sha2`, `axum-extra` con la feature `cookie`, `getrandom`).
- **Contenido:**
  - `hash_password` y `verify_password` con argon2id y parámetros por defecto. Si el usuario no existe, se verifica contra un hash ficticio para igualar tiempos.
  - Token opaco: 32 bytes de `getrandom`, en hexadecimal, con prefijo `nidal_`. En la DB solo se guarda `sha256(token)`. Para un secreto aleatorio de 256 bits basta SHA-256, y permite buscar por índice.
  - Extractor `AuthUser` (`FromRequestParts`): primero mira `Authorization: Bearer <token>` (`api_tokens` con `revoked_at IS NULL`, y actualiza `last_used_at`) y luego la cookie `nidal_session` (`sessions` con `expires_at > now`). Si no hay credencial válida, responde 401 con un cuerpo JSON genérico.
  - Endpoints:
    - `POST /api/auth/login {username,password}` → 204 con `Set-Cookie: nidal_session=<token>; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=43200`;
    - `POST /api/auth/logout`;
    - `GET /api/auth/me`;
    - `GET /api/tokens` y `POST /api/tokens {name}`, que devuelve el token **una sola vez**;
    - `DELETE /api/tokens/{id}`, que marca `revoked_at`.
  - `bootstrap_admin(pool)`: si `users` está vacía, crea `admin` con `NIDAL_ADMIN_PASSWORD` o, si no está definida, con una contraseña aleatoria que se registra una sola vez con `warn!` (ver D2).
- **Aceptación:** `cargo test -p nidal-control auth` con `tower::ServiceExt::oneshot` sobre una DB en memoria:
  - (a) login correcto → la cookie tiene `HttpOnly`, `Secure` y `SameSite=Strict`;
  - (b) contraseña incorrecta → 401;
  - (c) un token creado da acceso a `/api/auth/me` y, después de revocarlo, 401;
  - (d) una sesión caducada da 401;
  - (e) la DB no contiene el token en claro.
- **Dependencias:** T02. **Entorno:** P.

### T11. HTTPS con certificado autofirmado

- **Objetivo:** el servidor escucha solo en HTTPS. El certificado se genera en el primer arranque.
- **Archivos:** `crates/nidal-server/src/tls.rs`, `crates/nidal-server/src/main.rs` y `crates/nidal-server/Cargo.toml` (`axum-server` con `tls-rustls`, `rcgen`). Se elimina el `shortcut` de HTTP en `main.rs`.
- **Contenido:**
  - Si `data_dir/tls/` no existe, se genera una **CA local** (`CertificateParams::new(vec![])`, `is_ca = IsCa::Ca(BasicConstraints::Unconstrained)`, `self_signed`) y un certificado hoja firmado por ella con SAN `localhost`, `127.0.0.1`, el hostname y cada `--tls-san`. Se escriben `ca.pem` (0644), `cert.pem` (0644) y `key.pem` (0600, creado ya con ese modo mediante `OpenOptions::mode`). La CA es la que la CLI añadirá como raíz: rustls rechaza un certificado hoja autofirmado usado como ancla de confianza, y así se evita ese problema.
  - Servir con `axum_server::bind_rustls(listen, RustlsConfig::from_pem_file(cert, key))` y `Handle` para el apagado ordenado con Ctrl-C/SIGTERM.
- **Aceptación:**
  - `curl --cacert $DATA/tls/ca.pem https://localhost:8443/api/health` devuelve `{"status":"ok",...}`;
  - `curl http://localhost:8443/api/health` falla;
  - un segundo arranque reutiliza los archivos (el `sha256sum` no cambia);
  - `stat -c %a key.pem` da `600`.
- **Dependencias:** T01. **Entorno:** P. Necesita un compilador de C para `aws-lc-rs`: `build-essential`.

### T12. API REST de VMs e imágenes con OpenAPI

- **Objetivo:** toda acción pasa por una API documentada, autenticada y validada.
- **Archivos:** `crates/nidal-control/src/lib.rs` (`AppState { pool, node: Arc<dyn NodeApi>, locks, cfg }`; `router(state) -> Router` construido con `OpenApiRouter`), `crates/nidal-control/src/api/instances.rs`, `api/images.rs`, `api/mod.rs`, y los tests con `FakeNode` en `crates/nidal-control/src/testutil.rs`.
- **Endpoints** (todos con `#[utoipa::path]`, en el proyecto `default`; `{id}` acepta UUID o nombre):
  - `GET /api/openapi.json`;
  - `GET /api/images`;
  - `GET /api/instances` y `GET /api/instances/{id}`;
  - `POST /api/instances`:
    1. valida con T03 (400 con la lista de errores por campo);
    2. comprueba que la imagen existe (404);
    3. si no hay nombre, genera `vm-<6 hex>`;
    4. en una transacción: inserta la instancia, el volumen y la NIC, con IPAM (primera IP libre desde `.2`, excluyendo el gateway y el broadcast, protegida por `UNIQUE(network_id, ip)`) y MAC `52:54:00:xx:xx:xx` aleatoria, reintentando si hay colisión;
    5. `node.create_instance` + `node.start`;
    6. `desired_state=running` y `observed_state` desde `observe`;
    7. responde 201 con la instancia, incluida la IP.

    Si algo falla tras el insert, se compensa con `delete_instance` y se borran las filas.
  - `POST /api/instances/{id}/start`;
  - `POST /api/instances/{id}/stop` con cuerpo opcional `{force: bool}`: ACPI con espera de 30 s; si vence, 409 indicando que se use `force`. Con `force` hace `destroy`. En ambos casos `desired_state=stopped`;
  - `POST /api/instances/{id}/pause` y `/resume`;
  - `DELETE /api/instances/{id}`: `delete_instance` + borrado de filas en cascada.

  Un candado por instancia (`Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>`) serializa las operaciones sobre una misma VM. Las imágenes se registran en la DB en la reconciliación (T13), no hay subida por API.
- **Aceptación:** `cargo test -p nidal-control api` con `FakeNode`:
  - (a) crear → 201 con IP `10.77.0.2`, la segunda → `.3`;
  - (b) `vcpus: 0` → 400;
  - (c) imagen inexistente → 404;
  - (d) start, stop, pause, resume y delete cambian los estados como corresponde y `delete` libera la IP;
  - (e) **un test recorre todas las operaciones de `openapi.json` y comprueba que, sin credenciales, todas devuelven 401** salvo `health`, `login` y `openapi.json`;
  - (f) el JSON de OpenAPI es válido y contiene `/api/instances`.
- **Dependencias:** T02, T03, T10. **Entorno:** P.

### T13. Reconciliación

- **Objetivo:** que la DB refleje la realidad del host al arrancar y cada 30 s.
- **Archivos:** `crates/nidal-control/src/reconcile.rs`.
- **Comportamiento:** `reconcile(state, boot: bool)`:
  1. `node.ensure_network(default)`;
  2. `node.list_images()`: hace upsert en `images` y marca como no disponibles (o borra, si ninguna instancia las usa) las que ya no existen en disco;
  3. para cada instancia, tomando su candado: `observe` y actualizar `observed_state`. Reglas:
     - `boot && desired=running && observed=stopped` → `start` (autoarranque tras reiniciar el host);
     - `!boot && desired=running && observed=stopped` → `desired=stopped`, porque el invitado se apagó desde dentro (ver D5);
     - `observed=error` → se registra en el log;
  4. `list_live()` menos los IDs de la DB son unidades huérfanas: se registran con `warn!` y **no se matan**.

  `spawn_periodic(state)` usa `tokio::time::interval(30s)`. Un fallo en una instancia no corta el ciclo.
- **Aceptación:** `cargo test -p nidal-control reconcile` con `FakeNode` programable que cubre las cuatro reglas, más un test de que una imagen nueva en `list_images` aparece en `GET /api/images`.
- **Dependencias:** T02, T03, T12. **Entorno:** P.

### T14. Ensamblado de `nidal-server`

- **Objetivo:** un único binario con el control, el agente y TLS.
- **Archivos:** `crates/nidal-server/src/main.rs` y `crates/nidal-server/Cargo.toml` (añade `nidal-agent`).
- **Arranque:** crear `data_dir` y `run_dir` → `db::connect` → `bootstrap_admin` → `Agent::new(...)` como `Arc<dyn NodeApi>` → `reconcile(boot=true)` → `spawn_periodic` → `bind_rustls`. Si no se ejecuta como root, aborta con un mensaje claro (`nix` no hace falta: basta con comprobar `std::env::var("USER")` o, mejor, intentar `ensure_network` y propagar el error).
- **Aceptación:**
  1. `sudo -E nidal-server --data-dir /var/lib/nidal-dev` arranca y crea `nidalbr0` y la tabla `nft`;
  2. tras crear una VM, `Ctrl-C` al servidor deja `systemctl is-active nidal-vm-<id>` en `active`;
  3. al volver a arrancar, `GET /api/instances/<id>` muestra `observed_state=running` sin reiniciar la VM (el uptime de la VM no se reinicia).
- **Dependencias:** T09, T11, T12, T13. **Entorno:** K + R.

### T15. CLI `nidal`

- **Objetivo:** el comando del entregable.
- **Archivos:** `crates/nidal-cli/src/main.rs`, `crates/nidal-cli/src/config.rs` y `crates/nidal-cli/Cargo.toml` (`clap`, `reqwest`, `serde_json`, `tokio`).
- **Comandos:**
  - `nidal login --server https://host:8443 --ca-cert <ruta> [--user admin]`: pide la contraseña sin eco (`rpassword` o lectura de stdin con un aviso; ver D2) y llama a `POST /api/auth/login`. Con la cookie hace `POST /api/tokens {name: "cli@<hostname>"}` y guarda `{server, ca_cert, token}` en `~/.config/nidal/config.json` con permisos 0600.
  - `nidal vm create --image <img> --cpu <n> --ram <MiB> [--name] [--disk <GiB>] [--firmware bios|uefi] [--user] [--ssh-key <ruta.pub>]...`. Si no se pasa `--ssh-key`, usa `~/.ssh/id_ed25519.pub` o, si no existe, `~/.ssh/id_rsa.pub`. Imprime el nombre, el estado, la IP y `ssh <user>@<ip>`.
  - `nidal vm list`, en tabla.
  - `nidal vm start|stop [--force]|delete <nombre|id>`.

  Los errores de la API se muestran con su mensaje y la CLI sale con código ≠ 0.
- **Aceptación:**
  - P: `cargo test -p nidal-cli` cubre el parseo de clap (`vm create --image debian-13 --cpu 2 --ram 2048` produce la estructura esperada) y la lectura y escritura de la configuración en un `tempdir`.
  - E2E: lo cubre T17.
- **Dependencias:** T11, T12. **Entorno:** P.

### T16. Imagen `debian-13`

- **Objetivo:** dejar la imagen "ya descargada" de forma reproducible.
- **Archivos:** `scripts/fetch-image.sh`.
- **Contenido:** descarga `https://cloud.debian.org/images/cloud/trixie/latest/debian-13-genericcloud-amd64.qcow2` y `SHA512SUMS`, verifica con `sha512sum -c --ignore-missing` y mueve el archivo a `<data-dir>/images/debian-13.qcow2`. Es idempotente: si el hash coincide, no vuelve a descargar.
- **Aceptación:** `sudo bash scripts/fetch-image.sh /var/lib/nidal-dev` termina con 0 dos veces seguidas, la segunda sin descargar.
- **Dependencias:** ninguna. **Entorno:** H.

### T17. Test E2E del entregable

- **Objetivo:** demostrar el entregable y la supervivencia de las VMs.
- **Archivos:** `tests/e2e-fase1.sh`. Es un script y no un test de Cargo, porque el `Cargo.toml` raíz es un manifiesto virtual y `tests/` en la raíz no se compilaría.
- **Pasos:**
  1. Se asume `nidal-server` en marcha con `NIDAL_ADMIN_PASSWORD` y la imagen ya en su sitio.
  2. `nidal login`.
  3. `t0=$(date +%s.%N)`; `nidal vm create --image debian-13 --cpu 2 --ram 2048 --ssh-key <clave temporal>`.
  4. Bucle `ssh -o StrictHostKeyChecking=no -o ConnectTimeout=1 -i <clave> nidal@<ip> true` hasta que funcione o se alcance `$MAX_SECS`.
  5. Imprime el tiempo y falla si supera `MAX_SECS` (por defecto 15).
  6. Comprueba salida a Internet: `ssh ... getent hosts deb.debian.org`.
  7. Mata el servidor con SIGTERM, comprueba que SSH sigue respondiendo, lo arranca de nuevo y comprueba que `nidal vm list` muestra `running`.
  8. `nidal vm stop`, `nidal vm start` y SSH de nuevo.
  9. `nidal vm delete`; la unidad y `instances/<id>` ya no existen.
- **Aceptación:** `sudo -E bash tests/e2e-fase1.sh` termina con 0 en la WSL de desarrollo con `MAX_SECS=15`, y el tiempo medido se anota en el PR.
- **Dependencias:** T14, T15, T16. **Entorno:** K + R.

### T18. CI en GitHub Actions

- **Objetivo:** tests unitarios en cada push y una VM real en CI.
- **Archivos:** `.github/workflows/ci.yml`.
- **Jobs:**
  - **`check`** (`ubuntu-24.04`): `cargo fmt --check`, `cargo clippy --workspace -- -D warnings` y `cargo test --workspace` con `SQLX_OFFLINE=true`. Instala `qemu-utils` y `xorriso` para que los tests H corran. Ejecuta `cargo sqlx prepare --workspace --check` contra una DB creada con `sqlx migrate run`.
  - **`e2e`** (`ubuntu-24.04`, `needs: check`):
    - instala `qemu-system-x86 qemu-utils ovmf xorriso nftables`;
    - activa KVM con la regla udev documentada por GitHub (`KERNEL=="kvm", GROUP="kvm", MODE="0666", OPTIONS+="static_node=kvm"` en `/etc/udev/rules.d/99-kvm4all.rules`, seguida de `udevadm control --reload-rules` y `udevadm trigger --name-match=kvm`);
    - guarda la imagen en `actions/cache`, con el hash de `SHA512SUMS` como clave;
    - `cargo build`;
    - `sudo -E ./target/debug/nidal-server ... &`;
    - `sudo -E MAX_SECS=60 bash tests/e2e-fase1.sh`. En CI se usa un umbral holgado y se informa del tiempo; ver D8.
    - Al terminar, se suben como artefacto los logs del servidor y el `journalctl -u 'nidal-vm-*'`.
- **Aceptación:** el workflow pasa en verde en un PR y el job `e2e` muestra en el log "SSH listo en X s".
- **Dependencias:** T02 (job `check`) y T17 (job `e2e`).

---

## 3. Qué se puede probar dónde

| Entorno | Tareas | Cómo |
|---|---|---|
| Cualquier Linux/WSL sin privilegios (P) | T01, T02, T03, T04, T05, T07 (render), T10, T11, T12, T13, T15 | `cargo test --workspace`. El workspace solo compila en Linux (rtnetlink y sockets Unix); el desarrollo en Windows se hace siempre desde WSL con `CARGO_TARGET_DIR=~/nidal-target`. |
| Linux con binarios del host, sin root (H) | T06, T07 (seed), T16 | Hacen falta `qemu-img`, `xorriso` y `curl`. |
| Root / CAP_NET_ADMIN (R) | T00, T08 | `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER='sudo -E' cargo test -p nidal-agent -- --ignored`, que compila como usuario y ejecuta como root, así `~/nidal-target` no queda con archivos de root. |
| KVM + root (K+R) | T09, T09b, T14, T17, job `e2e` de T18 | `/dev/kvm`, systemd del sistema y la imagen `debian-13`. |

## 4. Riesgos

1. **Objetivo de 15 s.** Depende del arranque de Debian, cloud-init y la generación de claves SSH. Mitigaciones ya incluidas: SeaBIOS, `-cpu host`, `virtio-rng`, IP estática sin DHCP y `package_update: false`. Si no basta, se mide con `systemd-analyze` y `cloud-init analyze` dentro de la VM antes de tocar nada más. En CI la virtualización anidada es más lenta (D8).
2. **Particularidades de WSL.** systemd puede no estar activo (T00/T09b). drvfs no sirve para sockets ni para SQLite (decisión 11). Hay que verificar nf_tables en el kernel 6.6 de WSL (T00), y el modo de red `mirrored` no está probado.
3. **Efectos globales en el host:** `ip_forward=1`, la tabla `nft ip nidal` y la subred `10.77.0.0/24`, que puede chocar con la LAN (D3). Si Docker está instalado, su `FORWARD DROP` puede cortar la salida de las VMs; se documenta y no se resuelve en esta fase.
4. **QEMU corre como root** en la Fase 1. Bajar privilegios con `-run-with user=` (QEMU ≥ 9.1) o `-runas` (8.2) depende de la versión y complica el acceso al tap y a los discos. Queda fuera; mitigan el riesgo los sockets Unix, la validación estricta y la ausencia de texto libre en la línea de comandos.
5. **Versiones de QEMU:** 8.2.2 en el desarrollo y la de Debian 13 en producción (10.x, a verificar). El generador usa solo opciones estables y válidas en ambas; hay que repetir la comprobación manual de T04 con la versión de Debian cuando exista el `.deb`.
6. **TLS autofirmado en la CLI:** se usa CA + hoja precisamente porque rustls/webpki no acepta una hoja autofirmada como raíz. Si aparecen problemas de proveedor criptográfico (aws-lc-rs en `axum-server` y lo que traiga `reqwest`), se fija un único proveedor o se instala explícitamente con `CryptoProvider::install_default`.
7. **sqlx con macros:** compilar exige `DATABASE_URL` o la caché `.sqlx/`. Olvidar `cargo sqlx prepare` rompe el CI; el job `check` lo detecta con `--check`.
8. **Semántica de apagado:** la regla "apagado desde dentro → desired=stopped" falla en un caso límite: si el invitado se apaga mientras el servidor está caído, al volver se tomará como reinicio del host y la VM arrancará (D5).
9. **Desviación del roadmap:** la reconciliación vive en `nidal-control` (escribe la DB) usando la observación del agente. El roadmap dice que "el agente corrige la DB", pero eso rompería la separación de la Fase 4 (D10).

## 5. Decisiones (aceptadas por el usuario el 2026-12-16 tal como se recomiendan abajo)

> Comprobado en la WSL de desarrollo: systemd es PID 1 y está `running`, así que T09b no hace falta. `nftables` instalado; el ruleset estaba vacío.

- **D1. Trait `NodeApi` con `async-trait` y `dyn`.** Recomendado: sí, ya tiene dos implementaciones (la real y `FakeNode`). La alternativa son genéricos en `AppState<N>`, que complican `utoipa-axum`.
- **D2. Arranque del primer admin.** Recomendado: `NIDAL_ADMIN_PASSWORD` si está definida y, si no, una contraseña aleatoria que se registra una sola vez en el log. ¿Hace falta también una gestión de usuarios (cambiar contraseña) en la Fase 1? El plan la deja fuera. Para leer la contraseña sin eco en la CLI: ¿se acepta la dependencia `rpassword`?
- **D3. Subred y DNS por defecto.** Se propone `10.77.0.0/24` y DNS `1.1.1.1,9.9.9.9` (configurable con `--vm-dns`). ¿Se prefieren otros valores, o leer el DNS del host?
- **D4. Dirección de escucha por defecto.** Se propone `0.0.0.0:8443`, al ser HTTPS con autenticación. La alternativa más conservadora es `127.0.0.1:8443`.
- **D5. Apagado desde el invitado y autoarranque.** Se propone: apagado desde dentro → `desired=stopped`; al arrancar el servidor, las VMs con `desired=running` se encienden. ¿Es la semántica deseada?
- **D6. Firmware por defecto:** BIOS por velocidad. ¿O UEFI, por parecerse más a una nube?
- **D7. Usuario por defecto en la VM:** `nidal`, uniforme entre imágenes. ¿O el usuario por defecto de cada imagen (`debian`)?
- **D8. Umbral de 15 s en CI.** Se propone validar los 15 s en el entorno de referencia (WSL/servidor) y usar 60 s en GitHub Actions, informando del tiempo. ¿Basta así?
- **D9. `project_id` en "todas las tablas".** El plan lo pone en todas las tablas de recursos (incluidas `api_tokens` y `tasks`), pero no en `projects`, `users` ni `sessions`, siguiendo la sección 4 del roadmap ("tablas de recursos"). La tabla de roles por proyecto se añadirá en la Fase 3 como tabla nueva, sin tocar las existentes. ¿Es correcto?
- **D10. Dónde vive la reconciliación:** en el control, con la observación del agente (recomendado), o en el agente con acceso a la DB, como dice literalmente el roadmap.

## 6. Fuera de alcance a propósito

- Web UI, VNC y consolas por WebSocket (Fase 2). La consola serie queda en un socket Unix solo para depurar con `socat`.
- Instalación desde ISO y Windows (Fase 2).
- Métricas y telemetría (Fase 2).
- Historial de tareas con progreso (Fase 2). La tabla `tasks` existe, pero no se usa.
- Descarga de imágenes por API. En la Fase 1 se usa el script T16 y la reconciliación detecta los archivos.
- RBAC, roles, cuotas y varios proyectos (Fase 3). Solo existe `default`.
- LVM-thin, snapshots, backups y firewall por instancia (Fase 3). Solo hay NAT global.
- Servidor DHCP: la IP es estática por cloud-init.
- Varios discos o NICs por VM. El esquema ya lo permite (`volumes` y `nics` son 1:N), pero la API y el agente usan uno de cada.
- virtio-scsi: el generador solo emite virtio-blk.
- Tabla `nodes` y registro de nodos (Fase 4).
- Bajar privilegios de QEMU y limitar las capacidades de la unidad systemd del servidor.
- Rate limiting del login.
- Endpoints de gestión de usuarios.
- Swagger UI: solo `openapi.json`.
- Paquete `.deb` y unidad systemd de `nidal-server` (empaquetado, en paralelo desde la Fase 2). En la Fase 1 se ejecuta con `sudo`.
- `pause` y `resume` en la CLI (están en la API).
- `nidal vm ssh`.
- Compilación nativa en Windows.
- Agente invitado (`qemu-ga`).
- Copia de seguridad de la DB antes de migrar: la primera migración no la necesita, y se tratará cuando exista la `0002`.

---

URLs consultadas:
- https://docs.rs/sqlx/latest/sqlx/
- https://docs.rs/crate/sqlx/latest/features
- https://docs.rs/axum/latest/axum/
- https://docs.rs/utoipa/latest/utoipa/
- https://docs.rs/utoipa-axum/latest/utoipa_axum/
- https://docs.rs/rtnetlink/latest/rtnetlink/
- https://docs.rs/rtnetlink/latest/rtnetlink/struct.LinkTun.html
- https://docs.rs/rtnetlink/latest/rtnetlink/struct.LinkBridge.html
- https://docs.rs/rtnetlink/latest/rtnetlink/struct.LinkMessageBuilder.html
- https://docs.rs/qapi/latest/qapi/
- https://crates.io/api/v1/crates/qapi
- https://docs.rs/argon2/latest/argon2/
- https://docs.rs/axum-server/latest/axum_server/
- https://docs.rs/rcgen/latest/rcgen/
- https://docs.rs/rcgen/latest/rcgen/struct.CertificateParams.html
- https://crates.io/api/v1/crates?ids[]=reqwest&ids[]=clap&ids[]=insta&... (versiones de reqwest, clap, insta, sha2, axum-extra, tokio-rustls y otros)
- https://www.qemu.org/docs/master/interop/qmp-spec.html
- https://www.qemu.org/docs/master/interop/qemu-qmp-ref.html
- https://www.freedesktop.org/software/systemd/man/latest/systemd-run.html
- https://blog.github.com/changelog/2024-04-02-github-actions-hardware-accelerated-android-virtualization-now-available/
- https://cloud.debian.org/images/cloud/trixie/latest/

Lo que no se verificó en la documentación:
- La firma exacta para modificar un enlace existente en rtnetlink 0.24: está anotada en T08 para confirmarla en docs.rs.
- El constructor de `Issuer` en rcgen 0.14.
- Las features exactas de TLS de reqwest 0.13.
- La versión de QEMU que trae Debian 13.

Que el kernel no permite crear un tap por rtnetlink es conocimiento del código del kernel, no algo leído en la documentación. Si no fuera cierto, la decisión 4 seguiría funcionando igual.