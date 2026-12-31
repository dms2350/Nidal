# Nidal — Arquitectura y Plan de Desarrollo de una Plataforma de Virtualización Ligera en Rust

> **Nombre de trabajo:** *Nidal* (nido donde se resguardan las máquinas). Binarios con prefijo `nidal-` y CLI `nidal`.
> Alternativas libres en crates.io a fecha 2026-12-16: *Oxivisor*, *Ferrohost*, *CorralVM*. Antes de publicar, verificar dominio, GitHub y registro de marcas.

## 1. Visión del Producto y Propuesta de Valor

Construir un **plano de gestión de virtualización ligero y seguro en memoria**, escrito en **Rust**, para administrar máquinas virtuales KVM en servidores Linux, desde un *homelab* de un nodo hasta un clúster pequeño.

* **Huella de gestión mínima:** un binario de gestión por nodo, sin intérpretes ni runtimes de terceros (Perl, Python, Node, JVM). El sistema base (Debian + QEMU) es la única dependencia.
* **API-First:** toda acción de la Web UI y de la CLI pasa por la misma API REST documentada (OpenAPI). Nada es exclusivo de la interfaz.
* **Proyectos desde el día uno:** todos los recursos pertenecen a un proyecto (`project_id`) desde la primera migración; RBAC y cuotas llegan después sin migraciones dolorosas.
* **Observabilidad incluida:** métricas en tiempo real de CPU, RAM, disco y red por VM sin desplegar Prometheus/Grafana.
* **Instalación *bare-metal*:** ISO booteable con instalador TUI que deja el servidor listo para arrancar desde su disco.

### 1.1 Posicionamiento frente a alternativas

| Proyecto | Qué ofrece | Por qué Nidal |
| ----- | ----- | ----- |
| Incus (fork de LXD, Go) | VMs + contenedores, API REST, clúster, proyectos | El competidor más cercano. Nidal apuesta por una UX tipo nube más simple, foco solo en VMs y un único binario en Rust. |
| Cockpit + libvirt | Ligero, ya instalado en muchas distros | No es multinodo ni multi-tenant; depende de libvirt. |
| OpenNebula / OpenStack | Nube privada completa | Demasiado pesado para homelab o VPS pequeño. |

> Si la motivación principal es aprender Rust/sistemas, decirlo aquí también es válido: condiciona cuánto alcance tiene sentido.

### 1.2 No-objetivos (v1)

Fuera de alcance hasta tener un núcleo estable. Cualquiera puede volver a la hoja de ruta, pero no se diseña para ellos ahora:

* **Imágenes OCI** y contenedores con privilegios. Los contenedores Linux sin privilegios (LXC) estaban fuera y se adelantaron a la v0.65: son una fila más de `instances` (docs/fase65-plan.md).
* **Alta disponibilidad** (quórum, *fencing*, reinicio automático en otro nodo).
* **Almacenamiento distribuido** (Ceph, GlusterFS).
* **Live migration.**
* **Firecracker** y otros VMM especializados.
* **Soporte para hardware no x86_64.**

## 2. Arquitectura General del Sistema

Tres capas desacopladas. En modo **single-node** las tres viven en el mismo binario (`nidal-server`) y se hablan con llamadas en proceso a través de un *trait*; en modo **clúster** (Fase 4) el agente se separa y la frontera de ese trait se implementa sobre gRPC.

```
+-------------------------------------------------------------------+
|                        CAPA DE PRESENTACIÓN                       |
|      Web UI (SvelteKit estático)      <--->   CLI `nidal` (Rust)  |
+---------------------------------+---------------------------------+
                                  | HTTPS (REST / WebSockets)
+---------------------------------v---------------------------------+
|                    PLANO DE CONTROL (control plane)               |
|  - API, autenticación (sesiones / tokens) y RBAC por proyecto     |
|  - Cola de tareas asíncronas y planificador de nodos              |
|  - Base de datos de estado (SQLite en v1)                         |
+---------------------------------+---------------------------------+
                                  | trait `NodeApi`: en proceso (v1)
                                  | o gRPC + mTLS (clúster)
+---------------------------------v---------------------------------+
|                      AGENTE DE NODO (node agent)                  |
|  +--------------------+  +-------------------+  +---------------+ |
|  | Gestor hipervisor  |  | Gestor storage    |  | Gestor red    | |
|  | (QEMU vía QMP)     |  | (dir+qcow2 / LVM) |  | (bridge/VLAN) | |
|  +---------+----------+  +---------+---------+  +-------+-------+ |
+------------|-----------------------|--------------------|---------+
             |                       |                    |
+------------v-----------------------v--------------------v---------+
|                        KERNEL LINUX (host)                        |
|        KVM         |      cgroups v2 / namespaces      | netlink  |
+-------------------------------------------------------------------+
```

### Componentes Principales

1. **Agente de nodo (`nidal-agent`)**
   * Habla con el kernel (`netlink`), con QEMU por su socket **QMP** y con las herramientas de almacenamiento.
   * Es la **fuente de verdad del estado en tiempo real**. Al arrancar ejecuta un ciclo de **reconciliación**: inspecciona procesos QEMU vivos, sockets QMP, bridges, taps y volúmenes, y corrige la DB.
   * Los procesos QEMU se lanzan en su propio *scope* de systemd (`systemd-run --scope` o unidad transitoria) para que **sobrevivan a un reinicio o actualización del agente**.
   * Recolecta telemetría de `/proc`, `/sys` y cgroups v2.

2. **Plano de control (`nidal-control`)**
   * Embebido en `nidal-server` en single-node; proceso separado en clúster.
   * Gestiona usuarios, proyectos, permisos, plantillas *cloud-init* y la cola de tareas (creación de discos, clones, backups), con historial persistente.

3. **Web UI y CLI**
   * **Web UI:** SvelteKit con `adapter-static`, embebida con `rust-embed`. Consolas por WebSocket: serie (`xterm.js`) y gráfica (`noVNC` contra el VNC de QEMU).
   * **CLI (`nidal`):** comparte los tipos de `nidal-common`. Se autentica con tokens de API.

4. **Instalador *bare-metal* (`nidal-installer`)**
   * TUI con `ratatui`: selección de disco (con confirmación explícita), red, particionado, volcado del sistema base, GRUB y servicio habilitado.

## 3. Decisiones Técnicas Clave

| Decisión | Elección v1 | Motivo |
| ----- | ----- | ----- |
| Hipervisor | **QEMU/KVM vía QMP** | Consola gráfica VNC, instalación desde ISO, Windows y cualquier SO. Cloud Hypervisor **no tiene salida gráfica** (solo consola serie), lo que choca con noVNC. Se reevalúa como segundo motor tras la v1. |
| Complejidad de QEMU | Generador de argumentos tipado y acotado | Solo un conjunto cerrado de dispositivos (virtio-blk/scsi, virtio-net, q35, OVMF/SeaBIOS); con tests *snapshot* de la línea de comandos generada. |
| Base de datos | **SQLite** (v1); decidir Postgres en Fase 4 | Las macros `sqlx::query!` validan contra un solo motor; soportar dos duplica SQL y migraciones. Si el clúster es objetivo firme, valorar Postgres desde el inicio. |
| Autenticación | **Cookie de sesión** (HttpOnly, Secure, SameSite=Strict) para la UI; **tokens de API** opacos y revocables (hash en DB) para CLI/automatización | JWT no se revoca fácilmente y no aporta nada a una UI servida por el mismo binario. Contraseñas con `argon2`. |
| Almacenamiento v1 | Directorio + `qcow2` | Sin módulos de kernel extra. **LVM-thin** en Fase 3. **ZFS** opcional: en Debian es `contrib` + DKMS (licencia CDDL), lo que complica la ISO. |
| Comunicación nodo-control | Trait en proceso (v1), gRPC + mTLS (Fase 4) | No pagar el coste de gRPC hasta que haya más de un nodo. |
| Métricas | Buffer circular en memoria (~1 h por VM) + SSE/WebSocket | Sin base de series temporales en v1. Exportador Prometheus opcional más adelante. |

### 3.1 Stack

| Capa / Función | Crates / Tecnologías |
| ----- | ----- |
| SO base e ISO | Debian estable mínimo (`debootstrap` / `live-build`) + GRUB (BIOS y UEFI) + `xorriso` |
| Instalador TUI | `ratatui` + `crossterm` |
| Runtime asíncrono | `tokio` |
| API HTTP / WebSockets | `axum` + `tower` + `utoipa` |
| Nodo-control (Fase 4) | `tonic` + `rustls` (mTLS) |
| Persistencia | `sqlx` (SQLite) con migraciones embebidas |
| Redes | `rtnetlink` / `netlink-packet-route` |
| Hipervisor | QEMU vía QMP (crate `qapi` o cliente QMP JSON propio, es un protocolo pequeño) |
| cloud-init | Imagen NoCloud generada en Rust (FAT/ISO9660) o con `xorriso`/`genisoimage` |
| Firewall (Fase 3) | `nftables` vía `nft -j` (JSON) |
| Frontend | SvelteKit (`adapter-static`) + TypeScript + Tailwind + `xterm.js` + `noVNC`, embebido con `rust-embed` |
| Seguridad | `argon2`, `rustls` |

> Verificar el mantenimiento y la versión actual de cada crate (`qapi`, `rtnetlink`) antes de fijar dependencias.

## 4. Modelo de Dominio

Todas las tablas de recursos llevan `project_id` desde la primera migración (con un proyecto `default`).

* **Node:** host registrado (CPU, RAM total/libre, salud, IP, versión del agente).
* **Project:** unidad de aislamiento con cuotas (vCPUs, RAM, almacenamiento, redes). En v1 solo existe `default`.
* **User / ApiToken / Role:** usuario, tokens revocables y rol por proyecto (`Admin`, `Operator`, `Viewer`).
* **Instance (VM):** especificación declarativa (`vcpus`, `memory_mb`, `firmware: bios | uefi`, `disks`, `nics`, `cloud_init`) más **estado deseado** (`running | stopped`) y **estado observado** (`running | stopped | paused | error`) reportado por el agente.
* **StoragePool / Volume / Image:** pool (directorio, LVM-thin), discos de instancias con *snapshots*, e imágenes base o ISOs de instalación.
* **Network:** bridge Linux, VLAN o red NAT aislada, con asignación de MAC e IPAM básico.
* **Task:** operación asíncrona con estado, progreso, logs y usuario que la lanzó.

## 5. Hoja de Ruta por Fases

Cada fase termina en un producto demostrable. Las semanas asumen **una persona a tiempo completo** y son orientativas; se recomienda revisar al cerrar cada fase.

### Fase 1: MVP single-node, API y CLI (semanas 1 a 8)

**Objetivo:** crear, arrancar, parar y borrar VMs Linux en un servidor mediante API REST y CLI, con autenticación.

* Workspace de Cargo (`nidal-common`, `nidal-agent`, `nidal-control`, `nidal-server`, `nidal-cli`).
* SQLite con `sqlx` y migraciones; `project_id` en todas las tablas.
* Login (cookie de sesión) y tokens de API desde el primer endpoint. El servidor escucha solo en HTTPS (certificado autofirmado generado al primer arranque).
* Gestor QEMU: generador de argumentos tipado, lanzamiento en *scope* de systemd y control por QMP (start, stop, shutdown ACPI, pause, destroy).
* **Reconciliación** al arrancar el agente y periódica.
* Almacenamiento en directorio: imágenes cloud `qcow2` como base y discos *copy-on-write* (*backing file*).
* cloud-init NoCloud: usuario, claves SSH, hostname, IP.
* Red: un bridge local con interfaces `tap` por VM vía `rtnetlink` y NAT simple.
* API con `axum` y OpenAPI generado con `utoipa`.
* CI con tests unitarios y un test de integración que arranca una VM real (los runners Linux de GitHub Actions exponen KVM).

**Entregable:** `nidal vm create --image debian-13 --cpu 2 --ram 2048` y conexión SSH a la VM en **menos de 15 s** (imagen ya descargada).

### Fase 2: Web UI, consolas y telemetría (semanas 9 a 16)

**Objetivo:** una experiencia visual fluida y acceso a consola desde el navegador.

* App SvelteKit: dashboard del nodo, listado y detalle de VMs, asistente de creación, discos, imágenes y redes.
* Proxy WebSocket autenticado en `axum` hacia la consola serie (`xterm.js`) y el VNC de QEMU (`noVNC`). El VNC de QEMU escucha solo en un socket Unix, nunca en la red.
* Instalación desde ISO (subida o descarga por URL) para SO sin imagen cloud, incluido Windows (virtio-win como ISO secundaria).
* Colector de métricas por VM (CPU, RAM, disco y red desde cgroups v2 y QMP) con buffer en memoria y streaming por SSE.
* Historial de tareas con progreso y logs (descargas de ISO, clonado de discos).
* `web/build/` embebido con `rust-embed`.

**Entregable:** panel web servido por el binario, con gráficas en vivo y consola gráfica y serie sin configurar nada a mano en el host.

### Fase 3: Almacenamiento avanzado, backups y multi-tenancy (semanas 17 a 24)

**Objetivo:** capacidades de operación diaria para producción en un solo nodo.

* Pools **LVM-thin** (volúmenes, redimensionado, *snapshots* y *rollback*). ZFS como opción si la ISO lo resuelve.
* Snapshots de `qcow2` (internas o externas vía QMP).
* **Backups programados** (completos y comprimidos; incrementales con *dirty bitmaps* de QEMU como mejora posterior) hacia disco local o almacenamiento compatible con S3, con **prueba de restauración**.
* **Multi-tenancy y RBAC:** varios proyectos, roles por proyecto y cuotas aplicadas en la API.
* Firewall por instancia con `nftables` gestionado por el agente.
* Backup y restauración de la propia base de datos de Nidal.

**Entregable:** plataforma lista para producción de nodo único, laboratorios compartidos o pequeños proveedores de VPS.

### Fase 4: Multinodo (semanas 25 a 34)

**Objetivo:** gestionar varios nodos desde un único plano de control.

* Separar `nidal-agent` de `nidal-control`, implementando el trait `NodeApi` sobre **gRPC + mTLS** (`tonic`).
* Decidir la base de datos del clúster (SQLite en el nodo de control vs PostgreSQL) y documentar que el plano de control es un **punto único de fallo** (sin HA en v1).
* Registro de nodos con tokens de un solo uso y emisión automática de certificados.
* Planificador básico por RAM/CPU disponibles y etiquetas.
* Redes *overlay* entre nodos (VXLAN o malla WireGuard).
* **Migración en frío** entre nodos (copia de discos + recreación).

**Entregable:** clúster gestionado centralmente con despliegue distribuido de VMs.

### Empaquetado bare-metal e ISO (en paralelo desde la Fase 2)

**Objetivo:** instalar desde un USB y arrancar desde el disco interno al retirarlo.

* Paquete `.deb` con `nidal-server`, `nidal-cli` y la unidad systemd. Las actualizaciones van por `apt`.
* `nidal-installer` (TUI): disco destino con confirmación explícita, red, particionado (GPT; ESP para UEFI y partición BIOS-boot para legacy), sistema base + `.deb`, GRUB y servicio.
* Script reproducible (`debootstrap`/`live-build` + `xorriso` + GRUB) que genera `nidal-<versión>-amd64.iso`.
* Test automatizado: arrancar la ISO en QEMU con UEFI y con BIOS e instalar de forma desatendida.

**Entregable:** ISO instalable en USB que deja el servidor listo para arrancar desde su disco interno.

### Más allá de la v1 (sin fecha)

Cloud Hypervisor como segundo motor para VMs Linux, live migration sobre almacenamiento compartido, HA, exportador Prometheus.

## 6. Riesgos Técnicos y Mitigaciones

1. **Alcance demasiado grande para el equipo.**
   * *Mitigación:* respetar los no-objetivos; cada fase debe cerrarse con su entregable antes de empezar la siguiente.

2. **Complejidad de QEMU.**
   * *Mitigación:* conjunto cerrado de dispositivos, generador tipado con tests *snapshot* y tests de integración que arrancan VMs reales en CI.

3. **Desincronización entre la DB y el host.**
   * *Mitigación:* el agente es la fuente de verdad; modelo de estado deseado vs observado con reconciliación al arrancar y periódica.

4. **Reinicio del agente que tumba las VMs.**
   * *Mitigación:* QEMU fuera del cgroup del agente (*scope* de systemd); al volver, el agente se reengancha por QMP.

5. **Agente con privilegios de root.**
   * *Mitigación:* validación estricta en la API, autenticación desde la Fase 1, VNC y QMP solo en sockets Unix, operaciones de disco y red aisladas en módulos auditables, y capacidades mínimas en la unidad systemd (`CAP_NET_ADMIN`, acceso a `/dev/kvm`) cuando sea posible.

6. **Errores de particionado o arranque en la instalación.**
   * *Mitigación:* probar siempre la ISO en VM con UEFI y BIOS antes del hardware real y pedir confirmación explícita del disco destino.

7. **Actualizaciones que rompen datos.**
   * *Mitigación:* migraciones de DB versionadas y probadas; backup automático de la DB antes de migrar.

## 7. Estructura del Repositorio

```
nidal/
├── Cargo.toml                  # Workspace de Rust
├── crates/
│   ├── nidal-common/           # Modelos, DTOs, errores, validaciones, trait NodeApi
│   ├── nidal-agent/            # QEMU/QMP, netlink, storage, métricas, reconciliación
│   ├── nidal-control/          # API REST, autenticación, RBAC, tareas, scheduler
│   ├── nidal-server/           # Binario single-node: control + agente + Web UI embebida
│   ├── nidal-cli/              # CLI `nidal`
│   └── nidal-installer/        # Instalador TUI para el USB
├── migrations/                 # Migraciones SQL (sqlx)
├── packaging/
│   ├── deb/                    # Empaquetado .deb y unidad systemd
│   └── iso/                    # Construcción de la ISO (Debian + GRUB + xorriso)
├── web/                        # SvelteKit (adapter-static)
│   ├── src/
│   │   ├── lib/
│   │   │   ├── api/            # Cliente HTTP generado desde OpenAPI y reconexión WebSocket
│   │   │   ├── stores/         # Estado reactivo (nodos, VMs, métricas)
│   │   │   └── components/     # Árbol Datacenter > Nodo > VMs, modales, tablas
│   │   └── routes/
│   │       ├── +layout.svelte  # Navegación principal y barra de estado
│   │       ├── +page.svelte    # Resumen del nodo (carga, RAM, disco)
│   │       ├── vms/            # Listado, creación y detalle (Start/Stop/Console)
│   │       ├── storage/        # Pools, volúmenes, imágenes e ISOs
│   │       └── network/        # Interfaces, bridges y VLANs
│   ├── svelte.config.js        # adapter-static con fallback: 'index.html'
│   └── vite.config.js          # Proxy de /api y /ws hacia el backend en desarrollo
├── tests/                      # Tests de integración (arranque real de VMs)
└── docs/                       # OpenAPI, ADRs y guías de despliegue
```
