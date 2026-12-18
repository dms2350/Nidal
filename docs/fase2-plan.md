# Nidal: plan detallado de la Fase 2 (Web UI, consolas y telemetría)

> Fuente de verdad: `docs/nidal_arquitectura_y_roadmap.md`. Este plan desarrolla la Fase 2 de la sección 5 y la parte del ".deb" de "Empaquetado bare-metal e ISO". Respeta los no-objetivos de la sección 1.2: no hay contenedores, HA, almacenamiento distribuido, live migration, Firecracker ni arquitecturas distintas de x86_64.
> Fecha: 2026-12-16. Punto de partida: la Fase 1 implementada entera (`docs/fase1-plan.md`, decisiones D1–D10 aceptadas). Commit base `26806af`.
> Principio que se mantiene: **Node.js solo se usa para compilar**. El binario `nidal-server` sigue sin runtimes de terceros, porque la UI se embebe ya compilada.

**Entregable de la fase:** un panel web servido por el binario, con gráficas en vivo y consola gráfica y serie, sin configurar nada a mano en el host. Además, un `.deb` instalable en Debian 13 limpio.

## Tabla resumen

Leyenda de entorno:
- **P**: puro. Basta Linux/WSL sin privilegios y corre en el CI estándar.
- **H**: necesita binarios del host (`qemu-img`, `xorriso`, `nc`).
- **K**: necesita `/dev/kvm`.
- **R**: necesita root.
- **N**: necesita Node.js (solo para compilar la UI).

| ID | Tarea | Crate o archivos principales | Depende de | Est. | Entorno | Paralelizable |
|---|---|---|---|---|---|---|
| T20 | Preparación del entorno: Node 24 en WSL, `nc` y `check-env.sh` | `scripts/check-env.sh`, `web/.nvmrc` | — | 0,25 d | N | Ola 0 |
| T21 | Migración `0002` y copia de seguridad de la DB antes de migrar | `migrations/0002_fase2.sql`, `nidal-control/src/db.rs` | — | 1 d | P | Sí (ola 1) |
| T22 | Tipos comunes y ampliación del trait `NodeApi` (más los stubs y el `FakeNode`) | `nidal-common`, `nidal-agent/src/lib.rs`, `nidal-control/src/testutil.rs` | — | 1 d | P | Sí (ola 1) |
| T23 | Generador QEMU: VNC por socket Unix, VGA, usb-tablet, 2 CD-ROM y seed opcional | `nidal-agent/src/qemu.rs` | — | 1 d | P (+H manual) | Sí (ola 1) |
| T24 | Comprobación de `Origin` (CSRF/CSWSH) en `AuthUser` | `nidal-control/src/auth.rs`, `error.rs` | — | 0,5 d | P | Sí (ola 1) |
| T25 | `FORWARD DROP` de Docker resuelto en el agente | `nidal-agent/src/net.rs`, `ci.yml`, `README.md` | — | 0,5 d | R | Sí (ola 1) |
| T26 | Tareas asíncronas: runner, API, cancelación y recuperación al arrancar | `nidal-control/src/tasks.rs`, `api/tasks.rs`, `reconcile.rs` | T21, T22 | 1,5 d | P | Sí (ola 2) |
| T27 | Agente: almacén de ISOs (subida en streaming, validación y borrado) | `nidal-agent/src/storage.rs` | T22 | 1 d | P/H | Sí (ola 2) |
| T28 | Agente: descarga por URL con protección SSRF | `nidal-agent/src/download.rs` | T22 | 1,5 d | P | Sí (ola 2) |
| T29 | Agente: contadores de métricas (cgroups v2, QMP, sysfs, /proc) | `nidal-agent/src/metrics.rs` | T22 | 1 d | P (+K) | Sí (ola 2) |
| T30 | Agente: `open_console` (serie y VNC) | `nidal-agent/src/lib.rs` | T22, T23 | 0,5 d | P (+K) | Sí (ola 2) |
| T31 | API de ISOs: subida, descarga como tarea y borrado | `nidal-control/src/api/images.rs` | T26, T27, T28 | 1 d | P | Sí (ola 3) |
| T32 | VMs desde ISO y cambio de CD en caliente | `nidal-control/src/api/instances.rs`, `nidal-agent/src/lib.rs`, `nidal-cli` | T21, T22, T23, T27 | 1,5 d | P (+K) | Sí (ola 3) |
| T33 | Colector de métricas, buffer de 1 h y SSE | `nidal-control/src/metrics.rs`, `api/metrics.rs` | T29 | 1,5 d | P | Sí (ola 3) |
| T34 | Proxy WebSocket autenticado hacia la consola serie y el VNC | `nidal-control/src/api/console.rs` | T24, T30 | 1,5 d | P | Sí (ola 3) |
| T35 | Clonado de disco a imagen (tarea con progreso) | `nidal-agent/src/storage.rs`, `api/instances.rs` | T26 | 1 d | H | Sí (ola 3) |
| T36 | APIs de solo lectura: nodo, redes y volúmenes | `nidal-control/src/api/node.rs` | T29 | 0,5 d | P | Sí (ola 3) |
| T37 | Exportación de OpenAPI y comprobación de deriva | `nidal-control/src/lib.rs`, `nidal-server/src/main.rs`, `web/src/lib/api/openapi.json` | T31–T36 | 0,5 d | P | No (ola 4) |
| T38 | E2E del backend de la Fase 2 | `tests/e2e-fase2.sh`, `tests/lib.sh`, `ci.yml` | T25, T31–T37, T41 | 1,5 d | K + R | No (ola 4) |
| T40 | Esqueleto de `web/` (SvelteKit 3, TS, Tailwind 4, Vitest, adapter-static) | `web/` | T20 | 0,5 d | N | Sí (ola 1) |
| T41 | UI embebida en `nidal-server` con rust-embed, fallback SPA y CSP | `nidal-server/src/web.rs` | T40 | 1 d | P | Sí (ola 2) |
| T42 | CI: job `web` y e2e con la UI embebida | `.github/workflows/ci.yml` | T40 | 0,5 d | — | Sí (ola 2) |
| T43 | Cliente de API con tipos generados, login, layout y navegación | `web/src/lib/api/*`, `web/src/routes/+layout.svelte`, `login/` | T37, T41 | 1 d | N | No (ola 5) |
| T44 | Dashboard del nodo, listado de VMs y gráficas SVG en vivo | `web/src/routes/+page.svelte`, `vms/`, `lib/components/Chart.svelte`, `lib/stores/metrics.svelte.ts` | T43, T33, T36 | 1,5 d | N | Sí (ola 6) |
| T45 | Asistente de creación (imagen cloud o ISO, más virtio-win) | `web/src/routes/vms/new/` | T43, T32 | 1 d | N | Sí (ola 6) |
| T46 | Imágenes e ISOs: listado, subida con progreso, descarga por URL y borrado | `web/src/routes/images/` | T43, T31 | 1 d | N | Sí (ola 6) |
| T47 | Historial de tareas: lista, detalle con log y cancelación | `web/src/routes/tasks/` | T43, T26 | 0,5 d | N | Sí (ola 6) |
| T48 | Discos y redes (solo lectura) | `web/src/routes/storage/`, `network/` | T43, T36 | 0,5 d | N | Sí (ola 6) |
| T49 | Detalle de VM: acciones, gráficas, CD-ROM y "guardar como imagen" | `web/src/routes/vms/[id]/` | T44, T32, T35 | 1 d | N | No (ola 7) |
| T50 | Consola serie con xterm.js | `web/src/lib/components/SerialConsole.svelte` | T49, T34 | 0,5 d | N | Sí (ola 8) |
| T51 | Consola gráfica con noVNC | `web/src/lib/components/VncConsole.svelte` | T49, T34 | 1 d | N | Sí (ola 8) |
| T55 | Paquete `.deb` (cargo-deb) con unidad systemd | `crates/nidal-server/Cargo.toml`, `packaging/deb/*`, `scripts/build-deb.sh` | — | 1 d | P | Sí (ola 1) |
| T56 | CI: construcción del `.deb` e instalación en `debian:trixie` | `.github/workflows/ci.yml` | T55, T41, T42 | 0,5 d | — | Sí (ola 3) |
| T57 | Prueba manual del `.deb` en Debian 13 limpio (Hyper-V) | checklist en este documento | T56, T51 | 0,5 d | K + R | No (ola 9) |
| T59 | Cierre: README, versión 0.2.0 y checklist de navegador | `README.md`, `Cargo.toml`, `docs/fase2-plan.md` | todas | 1 d | — | No (ola 9) |

Total orientativo: unos 32 días de trabajo, dentro de las 8 semanas (40 días) que da la hoja de ruta.

### Estado (2026-12-17)

Hechas y verificadas: T20–T38, T40–T51, T55, T56, T57 y T59 (los commits `a8d9352`, `68d8c21`, `36be250` y el de cierre 0.2.0). El checklist de navegador de T59 se pasó con Chromium headless contra el servidor real (login, asistente cloud, consola serie y VNC con una VM real, sin violaciones de CSP); la parte de subida, descarga y cancelación, CD y guardar como imagen está cubierta por los e2e de la API y por tests de las funciones puras, no por el navegador. Firefox no se probó.

**Resultado de T57** (Debian 13 real, QEMU 10.0.13, paquete 0.1.0): instalación, migración con copia de seguridad, VM cloud con SSH e Internet, VNC (`RFB 003.008`), reinicio del servicio sin tocar QEMU y arranque tras `reboot`: todo correcto. Dos fallos, corregidos en 0.2.0:
1. **Permisos del data dir.** Con `StateDirectoryMode=0700` la CLI sin root no podía leer `tls/ca.pem`; y la base, sus `-wal`/`-shm` y los backups se creaban 0644 (hashes de contraseñas y tokens legibles si el directorio se abría). Ahora el servidor los deja en 0600 (también en instalaciones previas), `backups/` en 0700 y la unidad usa `StateDirectoryMode=0711`.
2. **`NIDAL_TLS_SAN` ignorado** si ya había certificado. Ahora se guarda `tls/ca-key.pem` (0600); un SAN nuevo re-emite solo la hoja con la misma CA, y sin `ca-key.pem` (instalaciones previas) se regenera todo y se avisa en el log. Al generar se añaden las IPv4 globales del host.

### Olas de ejecución (orden por dependencias)

```
Ola 0: T20
Ola 1: T21  T22  T23  T24  T25  T40  T55                  (todas en paralelo)
Ola 2: T26 (T21,T22)  T27 (T22)  T28 (T22)  T29 (T22)  T30 (T22,T23)  T41 (T40)  T42 (T40)
Ola 3: T31 (T26,T27,T28)  T32 (T21,T22,T23,T27)  T33 (T29)  T34 (T24,T30)  T35 (T26)  T36 (T29)  T56 (T55,T41,T42)
Ola 4: T37 -> T38
Ola 5: T43
Ola 6: T44  T45  T46  T47  T48                               (en paralelo)
Ola 7: T49
Ola 8: T50  T51                                              (en paralelo)
Ola 9: T57  T59
```

**Ajuste respecto al orden propuesto.** Se mantiene la preferencia de hacer primero el backend con la API probada y después la interfaz. Hay tres excepciones baratas que se adelantan a la ola 1–2, porque no dependen del backend y quitan riesgo pronto:
- **T40, T41 y T42 (esqueleto web, embebido y CSP):** validan pronto lo nuevo y lo frágil, que es SvelteKit 3 (la configuración pasa a `vite.config`), `rust-embed` con `allow_missing` y los hashes de CSP. Así T38 puede comprobar ya las cabeceras de la UI servida.
- **T55 (.deb):** es independiente y va "en paralelo desde la Fase 2", como pide el roadmap.
- **T24 (Origin):** va antes que cualquier WebSocket, igual que en la Fase 1 la autenticación fue antes que la API de VMs.

---

## 0. Decisiones de diseño que fija este plan

Están ya decididas para que el programador no tenga que elegir. Las que tienen alternativas razonables están en la sección 7, con su recomendación.

1. **El agente sigue sin estado (D1 de la Fase 1).** Todo lo que toca el host (ficheros de ISO, descargas, contadores, sockets de consola, `qemu-img convert`) son métodos nuevos de `NodeApi`. El control guarda el buffer de métricas, la cola de tareas y la DB. Así la frontera sigue lista para gRPC en la Fase 4.
2. **Las ISOs viven en la tabla `images` (`format = 'iso'`) y en `data_dir/images/`**, con un nombre que conserva la extensión `.iso` (p. ej. `alpine-virt-3.25.1-x86_64.iso`). Las qcow2 siguen sin extensión. Esto evita choques con `UNIQUE(project_id, name)`.
3. **Una VM instalada desde ISO reutiliza `instances.image_id`**, que apunta a la ISO de arranque. Así no hay que reconstruir la tabla para hacer `image_id` nullable: en SQLite eso exige el procedimiento de 12 pasos con `foreign_keys=OFF`, y un `DROP TABLE` con las FK activas dispararía los `ON DELETE CASCADE` de `volumes` y `nics`. Las dos ranuras de CD se añaden con `ALTER TABLE ... ADD COLUMN` (`cdrom0_image_id`, `cdrom1_image_id`, con `ON DELETE SET NULL`).
4. **Toda VM tiene dos unidades de CD (`cdrom0` y `cdrom1`), vacías o con medio.** Se pueden cambiar en caliente por QMP (`blockdev-change-medium` y `eject`). El orden de arranque es: disco con `bootindex=1` y `cdrom0` con `bootindex=2`. Un disco en blanco no arranca, así que el firmware pasa al CD. Tras instalar, arranca el disco sin tener que expulsar nada.
5. **VNC solo en `run_dir/<id>/vnc.sock`** (`-vnc unix:<ruta>`), sin contraseña VNC. La documentación de QEMU recomienda justo esto para el modo sin autenticación. La autenticación la hace el proxy de axum. Hacen falta `-device VGA` (con `-nodefaults` no hay tarjeta gráfica) y `-device qemu-xhci -device usb-tablet` (puntero absoluto para noVNC).
6. **Las tareas asíncronas usan la tabla `tasks` existente**, con tres columnas nuevas (`progress`, `log`, `started_at`). Una tarea cancelada termina en `failed` con `error = 'cancelada'`, así no hay que cambiar el `CHECK`. Las operaciones de VM siguen siendo síncronas (D10 de la Fase 1). Solo son tareas la descarga de ISO y el clonado de disco.
7. **Métricas:** el control muestrea cada 5 s y guarda 720 puntos (1 h) por VM y para el host en memoria. El streaming va por **SSE** (`/api/metrics/stream`), con un único evento por tick que lleva todas las series. El progreso de las tareas va por *polling* (1 s), no por SSE.
8. **Fuentes de cada métrica:**
   - CPU y RAM: cgroup v2 de la unidad `nidal-vm-<id>.service` (`cpu.stat` → `usage_usec` y `memory.current`).
   - Disco: QMP `query-blockstats` (entrada con `device == "disk0"`, campos `rd_bytes` y `wr_bytes`).
   - Red: `/sys/class/net/<tap>/statistics/{rx,tx}_bytes`, intercambiados, porque lo que el tap recibe es lo que la VM transmite.
   - Host: `/proc/stat`, `/proc/meminfo`, `/proc/loadavg` y `df` sobre `data_dir`.
9. **La UI es una SPA**: `ssr = false` en el layout raíz y `adapter-static` con `fallback: '200.html'`. `nidal-server` sirve `200.html` para cualquier ruta que no sea un fichero ni empiece por `/api/`.
10. **CSP como cabecera HTTP, generada por el servidor.** Al arrancar, el servidor calcula los `sha256` de los `<script>` inline del HTML embebido. No se usa la opción `csp` de SvelteKit: el `<meta>` se combinaría con la cabecera y la política resultante sería la intersección de las dos.
11. **Origin:** si una petición trae `Origin`, debe coincidir con `https://<Host>`. Se aplica siempre en los WebSockets, y en las peticiones mutantes (no GET/HEAD) autenticadas por cookie. Sin `Origin` (CLI, curl) se permite.
12. **Docker:** si `iptables` existe y la política de `FORWARD` es `DROP`, el agente inserta de forma idempotente las dos reglas que hoy documenta el README. Como `ensure_network` corre en cada reconciliación (30 s), las reglas se reponen si Docker las quita.
13. **Node.js 24 LTS solo en compilación.** El `.deb` y las compilaciones de release incluyen siempre la UI. `cargo build` sin UI compilada sigue funcionando (`allow_missing`) y sirve una página que explica cómo compilarla. Así el job `check` de Rust no necesita Node.

## 1. Versiones verificadas (documentación oficial y registros, 2026-12-16)

### Rust

| Crate | Versión | Uso / notas |
|---|---|---|
| `axum` | **0.8** (0.8.9) | Añadir la feature **`ws`**. `WebSocketUpgrade` con `.protocols([...])`, `.max_message_size()` y `.on_upgrade(cb)`. `Message::{Text(Utf8Bytes), Binary(Bytes), Ping(Bytes), Pong(Bytes), Close(Option<CloseFrame>)}`. Registrar la ruta con `any(...)` (HTTP/1.1 usa `GET`; versiones posteriores, `CONNECT`). SSE: `axum::response::sse::{Sse, Event, KeepAlive}`, con un stream de `Result<Event, Infallible>` y `.keep_alive(KeepAlive::default())`. `DefaultBodyLimit` limita a 2 MB los extractores `Bytes`/`Json`; leer `Body` directamente no está limitado, así que el límite lo pone el código. |
| `rust-embed` | **8** (8.14.0) | `#[derive(Embed)]`, `#[folder = ...]` y **`#[allow_missing = true]`**. En debug lee del disco y en release embebe. Feature `mime-guess` para el tipo MIME. |
| `reqwest` | **0.13** (0.13.5) | En `nidal-agent`. Features `stream` (para `bytes_stream`). `ClientBuilder::dns_resolver(impl IntoResolve)`, `.no_proxy()`, `.redirect(Policy::custom(..))`, `.connect_timeout()`, `.read_timeout()`. Feature por defecto `default-tls` (el backend concreto no está documentado en la página; ver riesgos). |
| `tokio-tungstenite` | **0.30** | **Solo dev-dependency** de `nidal-control`, para hacer de cliente WebSocket en los tests del proxy. |
| `tokio-util` | 0.7 | Feature `io` (`StreamReader` para convertir el `Body` en `AsyncRead`). Versión no verificada en esta sesión. |
| `url` | 2 | En `nidal-common`, para validar las URLs de descarga. Ya está en el árbol vía reqwest. |
| `base64` | 0.22 | Para los hashes de la CSP. Versión no verificada en esta sesión. |
| `cargo-deb` (herramienta) | **3.8** (3.8.0, 2026-09) | `[package.metadata.deb]` con `depends = "$auto, ..."`, `assets = [[src, dst, mode]]`, `conf-files`, `systemd-units` y `-p <crate>`. |

Se mantienen las versiones de la Fase 1 (sqlx 0.9, utoipa 6, axum-server 0.9, etc.).

### Frontend (registro npm, 2026-12-16)

| Paquete | Versión | Notas |
|---|---|---|
| Node.js | **24 LTS "Krypton"** | Mantenimiento hasta el 2028-04-30. La 26 "Lithium" es Active LTS desde 2026-10-28 (ver D21). SvelteKit exige `node >= 22.17`. Vite 8 exige `^20.19 \|\| >=22.12`. |
| nvm | 0.42.0 | Instalación sin sudo en WSL. |
| `@sveltejs/kit` | **3.5.3** | **La configuración vive en `vite.config.ts`**, pasada al plugin `sveltekit({...})`. `svelte.config.js` ya no está soportado. Peers: `vite ^8.0.12`, `svelte ^5.57.1`, `typescript ^6 \|\| ^7.1`, `@sveltejs/vite-plugin-svelte ^7`. |
| `svelte` | **5.61.1** | Runes: `$state`, `$derived`, `$effect`, `$props`. |
| `@sveltejs/adapter-static` | **4.0.1** | `adapter({ pages: 'build', assets: 'build', fallback: '200.html', precompress: false, strict: true })`. La doc desaconseja `index.html` como fallback. |
| `vite` | **8.4.4** | |
| `tailwindcss` + `@tailwindcss/vite` | **4.3.5** | Plugin `tailwindcss()` antes de `sveltekit()`. `src/app.css` con `@import "tailwindcss";`, importado en `+layout.svelte`. |
| `@xterm/xterm` | **6.0.0** | Más `@xterm/addon-fit` **0.11.0**. |
| `@novnc/novnc` | **1.7.0** | ESM (`"type": "module"`, `exports: "./core/rfb.js"`). `new RFB(target, urlOrChannel, {shared, credentials, wsProtocols})`. `wsProtocols` vale `[]` por defecto. Propiedades `scaleViewport`, `resizeSession`, `viewOnly`; método `sendCtrlAltDel()`; eventos `connect`, `disconnect` y `credentialsrequired`. |
| `vitest` | **5.1.2** | Compatible con Vite 8. |
| `openapi-typescript` | **7.13.0** | Su peer es `typescript ^5`, incompatible con el TS 6 de SvelteKit. Por eso **se ejecuta con `npx`**, sin añadirlo a `package.json` (D20). |
| `actions/setup-node` | **v7** (7.2.0) | Usa `node-version-file`. |

### QEMU (documentación oficial)

- **VNC en socket Unix:** `-vnc unix:<ruta>`. La página `vnc-security` recomienda limitar al socket Unix el VNC sin contraseña.
- **Cambiar el medio del CD:** `blockdev-change-medium {"id": "<qdev id>", "filename": "...", "format": "raw"}`. `read-only-mode` vale `retain` por defecto. Hay `force` desde 7.1.
- **Expulsar:** `eject {"id": "...", "force": true}`. `force` es necesario si el invitado ha bloqueado la bandeja.
- **Estadísticas de bloque:** `query-blockstats` → `[{device, node-name, qdev, stats: {rd_bytes, wr_bytes, rd_operations, wr_operations, ...}}]`.
- **Red:** no hay un comando QMP estable de contadores por NIC. Se usa sysfs del tap.
- **Orden de arranque:** no se mezcla `-boot order` con `bootindex`; aquí solo se usa `bootindex`.

### cgroup v2 (docs.kernel.org)

- `cpu.stat` siempre trae `usage_usec`, `user_usec` y `system_usec`.
- `memory.current` es "la memoria total que usa el cgroup y sus descendientes".

---

## 2. Tareas

### T20. Preparación del entorno

- **Objetivo:** tener Node para compilar la UI y las herramientas nuevas de los tests, sin tocar el flujo de Rust.
- **Archivos:** `scripts/check-env.sh` (añadir comprobaciones de **aviso**, no de fallo: `node >= 22.17`, `npm`, `nc` con soporte de `-U` y `jq`) y `web/.nvmrc` (contenido `24`; lo crea T40 si esta tarea va antes).
- **Pasos en WSL** (documentarlos en el README en T59):
  ```bash
  curl -o- https://raw.githubusercontent.com/nvm-sh/nvm/v0.42.0/install.sh | bash
  source ~/.nvm/nvm.sh && nvm install 24 && nvm alias default 24
  sudo apt install -y netcat-openbsd jq
  ```
- **Reglas:**
  - `npm` se ejecuta **siempre desde WSL**, nunca desde PowerShell sobre la misma carpeta: Vite 8 (rolldown) y Tailwind 4 (oxide) instalan binarios nativos de Linux.
  - El repositorio sigue en `/mnt/c`. `npm ci` será lento en drvfs; es un coste único que se acepta (ver riesgos).
- **Aceptación:** `node -v` empieza por `v24.`; `sudo bash scripts/check-env.sh /var/lib/nidal-dev` sigue terminando con 0 y muestra las líneas nuevas.
- **Dependencias:** ninguna. **Entorno:** N.

### T21. Migración 0002 y copia de seguridad de la DB

- **Objetivo:** el esquema de la Fase 2 sin reconstruir tablas, y una copia de la DB antes de cada migración pendiente (riesgo 7 del roadmap, aplazado en la Fase 1 hasta "cuando exista la 0002").
- **Archivos:** `migrations/0002_fase2.sql`, `crates/nidal-control/src/db.rs` y `.sqlx/`.
- **Contenido:**
  ```sql
  -- Fase 2: CD-ROM por instancia y progreso/log de tareas. Solo ADD COLUMN: sin reconstruir tablas.
  ALTER TABLE instances ADD COLUMN cdrom0_image_id TEXT REFERENCES images (id) ON DELETE SET NULL;
  ALTER TABLE instances ADD COLUMN cdrom1_image_id TEXT REFERENCES images (id) ON DELETE SET NULL;
  ALTER TABLE tasks ADD COLUMN progress   INTEGER;              -- 0..100; NULL si se desconoce
  ALTER TABLE tasks ADD COLUMN log        TEXT NOT NULL DEFAULT '';
  ALTER TABLE tasks ADD COLUMN started_at INTEGER;
  CREATE INDEX tasks_by_created ON tasks (project_id, created_at);
  ```
- **Copia de seguridad:** `db::connect` abre el pool y, **si el fichero ya existía y hay migraciones pendientes**, ejecuta `VACUUM INTO '<data_dir>/backups/nidal-<unix>-pre-v<N>.db'` antes de `migrate`. Las migraciones pendientes se calculan comparando `sqlx::migrate!().iter()` con `SELECT version FROM _sqlx_migrations`; si la tabla no existe, la DB es nueva y no hay copia. La lógica va en una función `backup_if_pending(pool, dir)`.
- **Aceptación:** `cargo test -p nidal-control db::`:
  - (a) los tests de la Fase 1 siguen en verde, incluido `resource_tables_have_project_id`;
  - (b) un test aplica todas las migraciones, borra la fila de la versión 2 de `_sqlx_migrations` y comprueba que `backup_if_pending` crea el fichero, y que con todo aplicado no lo crea;
  - (c) en una DB nueva no se crea copia;
  - (d) `cargo sqlx prepare --workspace --check -- --all-targets` pasa.
- **Dependencias:** ninguna. **Entorno:** P.

### T22. Tipos comunes y ampliación de `NodeApi`

- **Objetivo:** fijar el vocabulario de la fase y dejar compilando el agente real (con stubs) y el `FakeNode`, para que las olas 2–3 avancen en paralelo.
- **Archivos:** `crates/nidal-common/src/{model.rs, node.rs, validate.rs}`, `crates/nidal-common/Cargo.toml` (añadir `tokio` con `io-util`/`sync` y `url`), `crates/nidal-agent/src/lib.rs` (stubs `bail!("no implementado")`) y `crates/nidal-control/src/testutil.rs` (`FakeNode` programable).
- **Tipos nuevos o ampliados:**
  - `ImageFormat { Qcow2, Iso }` (serde en minúsculas, `ToSchema`).
  - `ImageInfo` gana `format`.
  - `InstanceSpec` gana `image_format: ImageFormat` y `cdroms: [Option<String>; 2]` (nombres de ISO).
  - `CreateInstanceRequest` gana `extra_iso: Option<String>`.
  - `Instance` gana `image_format` y `cdroms: Vec<Option<String>>` (longitud 2).
  - `ConsoleKind { Serial, Vnc }`.
  - `pub trait ConsoleStream: AsyncRead + AsyncWrite + Send + Unpin {}`, con implementación genérica.
  - `VmCounters { cpu_usec, mem_bytes, disk_rd_bytes, disk_wr_bytes, net_rx_bytes, net_tx_bytes }` (todos `u64`).
  - `HostCounters { cpu_busy_ticks, cpu_total_ticks, mem_total, mem_available, disk_total, disk_available, load1: f64 }`.
  - `HostInfo { hostname, cpus, kernel, qemu_version, agent_version }`.
  - `DownloadSpec { url, name, sha256: Option<String>, max_bytes, allow_private }`.
  - `Progress { Percent(u8), Bytes(u64), Log(String) }`.
- **Métodos nuevos del trait:**
  ```rust
  async fn host_info(&self) -> anyhow::Result<HostInfo>;
  async fn host_sample(&self) -> anyhow::Result<HostCounters>;
  async fn sample(&self, id: Uuid) -> anyhow::Result<VmCounters>;
  async fn open_console(&self, id: Uuid, kind: ConsoleKind) -> anyhow::Result<Box<dyn ConsoleStream>>;
  /// Si la VM no está viva, no hace nada (se aplica en el próximo start).
  async fn change_cdrom(&self, id: Uuid, slot: u8, iso: Option<&str>) -> anyhow::Result<()>;
  async fn store_iso(&self, name: &str, data: Box<dyn AsyncRead + Send + Unpin>, max_bytes: u64) -> anyhow::Result<u64>;
  async fn download_iso(&self, spec: &DownloadSpec, progress: mpsc::Sender<Progress>) -> anyhow::Result<u64>;
  async fn delete_image(&self, name: &str) -> anyhow::Result<()>;
  async fn clone_disk(&self, id: Uuid, image: &str, progress: mpsc::Sender<Progress>) -> anyhow::Result<()>;
  ```
- **Validación (pura, en `validate.rs`):**
  - `is_iso_name`: `is_image_name` + termina en `.iso` + como mucho 64 caracteres.
  - `validate_download_url(&str) -> Result<Url, FieldError>`: esquema `http`/`https`, con host y sin `user:pass@`. Si el host es una IP literal, debe ser pública (la función `is_public_ip` vive aquí para que la usen el control y el agente).
  - `validate()` **deja de exigir claves SSH**: la regla pasa al control, que sabe si la imagen es cloud o ISO (T32).
- **`FakeNode`:**
  - `open_console` devuelve un extremo de `tokio::io::duplex` que hace eco.
  - `sample` devuelve contadores que crecen en cada llamada.
  - `download_iso`/`clone_disk` emiten `Percent(50)` y `Percent(100)` y añaden la imagen a `images`.
  - `store_iso` lee hasta `max_bytes + 1` y falla si se pasa.
  - Flags `fail_download` y `slow_download` (`Notify`) para probar cancelaciones.
- **Aceptación:** `cargo test --workspace` en verde (tests de la Fase 1 ajustados a `validate` sin claves) y tests nuevos de `is_iso_name`, `validate_download_url` y `is_public_ip`. Casos que deben fallar: `file:///etc/passwd`, `ftp://x`, `http://u:p@h/x.iso`, `http://127.0.0.1/`, `http://[::1]/`, `http://169.254.169.254/` y `http://[::ffff:10.0.0.1]/`. Casos válidos: `https://dl-cdn.alpinelinux.org/...iso` y `http://1.1.1.1/`.
- **Dependencias:** ninguna. **Entorno:** P.

### T23. Generador QEMU: VNC, VGA, tablet, CD-ROM y seed opcional

- **Objetivo:** ampliar el conjunto cerrado de dispositivos solo con lo que exige la fase.
- **Archivos:** `crates/nidal-agent/src/qemu.rs` y `crates/nidal-agent/src/snapshots/*.snap`.
- **Cambios en `QemuConfig`:** `seed: Option<PathBuf>`, `cdroms: [Option<PathBuf>; 2]` y `vnc_sock: PathBuf`. Todas las rutas pasan por `path()`: absolutas, sin `,` y sin caracteres de control.
- **Salida añadida** (orden fijo, tras `-display none -S`):
  ```
  -vnc unix:<vnc_sock>
  -device VGA
  -device qemu-xhci -device usb-tablet
  -drive if=none,id=cd0,media=cdrom,readonly=on[,file=<iso>,format=raw] -device ide-cd,drive=cd0,id=cdrom0,bus=ide.0,bootindex=2
  -drive if=none,id=cd1,media=cdrom,readonly=on[,file=<iso>,format=raw] -device ide-cd,drive=cd1,id=cdrom1,bus=ide.1
  ```
  El seed solo se emite si es `Some`. `format=raw` va explícito para que QEMU no adivine el formato de un fichero subido por un usuario. Los buses `ide.N` son los del AHCI integrado de q35.
- **Aceptación:**
  - P: `cargo test -p nidal-agent qemu` con snapshots `bios`, `uefi` e `iso` (sin seed, con `cd0`), más casos de rechazo (`vnc_sock` relativa, ISO con `,`).
  - H, manual, **en QEMU 8.2 (WSL) y 10.0 (Debian 13)**: ejecutar los argumentos de `iso` con `accel=tcg` en segundo plano, y `nc -U <vnc_sock> | head -c 12` debe imprimir `RFB 003.008`. Si QEMU rechaza combinar `-display none` con `-vnc`, se quita `-display none` (`-vnc` ya implica que no hay ventana) y se anota en el PR.
  - Regresión: `tests/e2e-fase1.sh` sigue dentro de `MAX_SECS=15` en WSL. La VGA no debe romper el entregable de la Fase 1.
- **Dependencias:** ninguna (usa `PathBuf`, no los tipos de T22). **Entorno:** P (+H manual).

### T24. Comprobación de `Origin`

- **Objetivo:** cerrar CSRF y *cross-site WebSocket hijacking* antes de que existan WebSockets y una UI con cookie.
- **Archivos:** `crates/nidal-control/src/auth.rs` y `crates/nidal-control/src/error.rs` (variante `ApiError::Forbidden(String)` → 403).
- **Contenido:**
  - `pub fn same_origin(headers: &HeaderMap) -> bool`: sin `Origin` → `true`. Con `Origin` → `scheme == "https"` y `host[:port]` igual (sin distinguir mayúsculas) a la cabecera `Host`. `Origin: null` → `false`.
  - En `AuthUser::from_request_parts`: si la credencial es la **cookie** y el método no es `GET`/`HEAD`/`OPTIONS`, `!same_origin` → 403. Con Bearer no se aplica, porque el navegador no lo envía solo.
  - `AuthUser` gana `expires_at: Option<i64>` (la caducidad de la sesión; `None` con Bearer). Lo usa T34.
- **Aceptación:** `cargo test -p nidal-control auth`:
  - (a) `POST /api/instances/x/start` con cookie y `Origin: https://evil.example` → 403;
  - (b) con `Origin` igual al `Host` → no da 403;
  - (c) con Bearer y `Origin` ajeno → no da 403;
  - (d) sin `Origin` → no da 403;
  - (e) `Origin: null` con cookie → 403.
- **Dependencias:** ninguna. **Entorno:** P.

### T25. `FORWARD DROP` de Docker en el agente

- **Objetivo:** que las VMs tengan salida a Internet en hosts con Docker (o ufw) sin pasos manuales. Es parte de "sin configurar nada a mano".
- **Archivos:** `crates/nidal-agent/src/net.rs`, `.github/workflows/ci.yml` (quitar el paso "Permitir el reenvío de nidalbr0") y `README.md` (quitar las instrucciones manuales).
- **Contenido:** `ensure_forward_accept(bridge)`, llamada al final de `ensure_bridge`:
  1. si `iptables` no existe → `Ok`;
  2. si `iptables -S FORWARD` no contiene `-P FORWARD DROP` → `Ok`;
  3. para cada regla, `["-i", br, "-j", "ACCEPT"]` y `["-o", br, "-m", "conntrack", "--ctstate", "RELATED,ESTABLISHED", "-j", "ACCEPT"]`: si `iptables -C FORWARD <regla>` falla, `iptables -I FORWARD <regla>` y un `info!`.

  Argumentos por separado, sin shell. `bridge` ya pasa `valid_ifname`.
- **Aceptación:**
  - P: test de la función que construye los argumentos.
  - R (`#[ignore]`): con la política en DROP, dos llamadas seguidas dejan cada regla **una sola vez** en `iptables -S FORWARD`.
  - CI: el job `e2e` pasa **sin** el paso manual de iptables (el paso 6 del e2e de la Fase 1 comprueba la salida a Internet).
- **Dependencias:** ninguna. **Entorno:** R.

### T26. Tareas asíncronas

- **Objetivo:** historial persistente con progreso y log, y cancelación.
- **Archivos:** `crates/nidal-control/src/tasks.rs`, `crates/nidal-control/src/api/tasks.rs`, `lib.rs` (`AppState.tasks: Arc<TaskRegistry>`) y `reconcile.rs`.
- **Contenido:**
  - `tasks::spawn(s, user_id, kind, target_id, job)`, donde `job: FnOnce(mpsc::Sender<Progress>) -> BoxFuture<'static, anyhow::Result<()>>`:
    1. inserta la fila con `status='running'` y `started_at`;
    2. lanza `tokio::spawn`, guarda el `AbortHandle` en el registro y devuelve el id;
    3. un bucle lee el `mpsc` y escribe en la DB con límite de frecuencia: progreso como mucho una vez por segundo o cuando cambia en 5 puntos;
    4. el log se añade con tope de **64 KiB**, recortando por el principio;
    5. al terminar: `succeeded` con `progress=100`, o `failed` con `error`, más `finished_at`.
  - `kind` ∈ `iso_download`, `disk_clone`.
  - API (todo con `AuthUser` y `#[utoipa::path]`):
    - `GET /api/tasks?limit=50` (las más recientes primero, sin el log);
    - `GET /api/tasks/{id}` (con el log);
    - `POST /api/tasks/{id}/cancel`: aborta y marca `failed`, `error='cancelada'`; 409 si ya terminó.
  - Al arrancar (`reconcile(boot=true)`): `UPDATE tasks SET status='failed', error='interrumpida por reinicio del servidor', finished_at=now WHERE status IN ('queued','running')`.
- **Aceptación:** `cargo test -p nidal-control tasks`:
  - (a) un trabajo correcto acaba en `succeeded` con 100;
  - (b) uno que falla acaba en `failed` con el mensaje;
  - (c) cancelar uno bloqueado → `failed`/`cancelada`, y una segunda cancelación → 409;
  - (d) el log no pasa de 64 KiB;
  - (e) el arranque marca como interrumpidas las que estaban en curso;
  - (f) el test de la Fase 1 que exige 401 sin credenciales en todo `openapi.json` sigue pasando con las rutas nuevas.
- **Dependencias:** T21, T22. **Entorno:** P.

### T27. Almacén de ISOs en el agente

- **Objetivo:** recibir ISOs de forma segura: nombre validado, tamaño limitado, contenido comprobado y escritura atómica.
- **Archivos:** `crates/nidal-agent/src/storage.rs` y `lib.rs` (implementa `store_iso` y `delete_image`, y añade el método propio `Agent::cleanup_partials()`).
- **Contenido:**
  - `list_images`:
    - incluye `*.iso` (nombre = nombre del fichero; tamaño = tamaño del fichero; `format = Iso`);
    - ignora los ficheros que empiezan por `.` (los parciales);
    - ignora las qcow2 cuyo nombre acabe en `.iso`.
  - `store_iso(data_dir, name, reader, max)`:
    1. vuelve a validar `is_iso_name`, porque el agente corre como root;
    2. si ya existe `images/<name>` → error `AlreadyExists`;
    3. escribe en `images/.<name>.part-<uuid>` con `create_new(true)`, copiando con `reader.take(max + 1)`; si se pasa de `max` → `TooLarge`;
    4. comprueba la firma en el desplazamiento `0x8001`: `CD001` (ISO 9660) o `BEA01`/`NSR02`/`NSR03` (UDF, típico de Windows); si no está → `NotAnIso`;
    5. `sync_all` y `rename`.

    Un guard borra el parcial si hay cualquier error o si se cancela (*drop*).
  - `delete_image(name)`: solo nombres que pasan `is_image_name`. Borra `images/<name>` (las ISO) o `images/<name>.qcow2`. Si no existe, no es un error.
  - `cleanup_partials()` borra `images/.*.part-*`. Lo llama `nidal-server` al arrancar, antes de `reconcile`: un reinicio corta todas las descargas.
- **Aceptación:** `cargo test -p nidal-agent storage` (P, sin `xorriso`; la ISO sintética es un fichero de 40 KiB con `CD001` en `0x8001`):
  - (a) se guarda y aparece en `list_images` con `format = iso`;
  - (b) `TooLarge` no deja ficheros;
  - (c) un fichero sin firma → `NotAnIso` y no deja ficheros;
  - (d) los nombres `../x.iso`, `.x.iso` y `x.qcow2` se rechazan;
  - (e) un duplicado → `AlreadyExists`;
  - (f) `cleanup_partials` borra los parciales y nada más.
- **Dependencias:** T22. **Entorno:** P.

### T28. Descarga por URL sin SSRF

- **Objetivo:** que una URL no pueda hacer que el nodo (root) consulte redes internas, metadatos de la nube ni el propio host.
- **Archivos:** `crates/nidal-agent/src/download.rs` y `crates/nidal-agent/Cargo.toml` (`reqwest` con `stream`, `sha2`).
- **Contenido:**
  - **Clasificación de IPs** (`is_public_ip` de T22). Se rechazan:
    - IPv4: `0/8`, `10/8`, `100.64/10`, `127/8`, `169.254/16`, `172.16/12`, `192.0.0/24`, `192.0.2/24`, `192.168/16`, `198.18/15`, `198.51.100/24`, `203.0.113/24`, `224/4`, `240/4` y `255.255.255.255`;
    - IPv6: `::`, `::1`, `fc00::/7`, `fe80::/10`, `ff00::/8` y `2001:db8::/32`;
    - las IPv4 embebidas en `::ffff:0:0/96`, `64:ff9b::/96` y `2002::/16` se clasifican como IPv4.
  - **Cliente:**
    - `no_proxy()`, para que un proxy del entorno no salte la comprobación;
    - `connect_timeout(10 s)` y `read_timeout(60 s)`;
    - `dns_resolver(PublicOnly)`: resuelve con `tokio::net::lookup_host` y **falla si alguna** dirección no es pública. Con eso cubre el *DNS rebinding*, porque se conecta a lo que se ha comprobado;
    - `redirect(Policy::custom)`: como mucho 5 saltos; esquema `http`/`https`; si el destino es una IP literal (reqwest no pasa por el resolver con IPs), debe ser pública;
    - User-Agent `nidal/<versión>`.
  - **Flujo:**
    1. validar la URL;
    2. si `Content-Length` supera `max_bytes`, se rechaza antes de descargar;
    3. `bytes_stream()` hacia `images/.<name>.part-<uuid>`, contando bytes (si se pasa de `max` → error);
    4. `sha256` incremental;
    5. progreso `Percent` si hay longitud y `Bytes` si no, como mucho una vez por segundo;
    6. al final: comprobar `sha256` si se dio, comprobar la firma ISO (reutiliza T27) y `rename`.

    Si `allow_private == true`, se omite la clasificación (opción del servidor, D16).
- **Aceptación:** `cargo test -p nidal-agent download` (P):
  - (a) tabla de `is_public_ip`;
  - (b) `http://127.0.0.1:1/x.iso` y `http://localhost:1/x.iso` se rechazan **sin conectar**;
  - (c) un servidor axum local en `127.0.0.1:0` que sirve una ISO sintética: con `allow_private=true` descarga, y el `sha256` correcto pasa;
  - (d) un `sha256` incorrecto → error y ningún fichero;
  - (e) más de `max` → error y ningún fichero;
  - (f) la política de redirecciones rechaza `http://169.254.169.254/` y `file:///etc/passwd` (test de la función pura);
  - (g) cancelar (*drop* del futuro) a mitad borra el parcial.
- **Dependencias:** T22. **Entorno:** P.

### T29. Contadores de métricas en el agente

- **Objetivo:** contadores acumulados baratos de leer. Las tasas las calcula el control.
- **Archivos:** `crates/nidal-agent/src/metrics.rs` y `lib.rs` (implementa `sample`, `host_sample` y `host_info`).
- **Contenido:**
  - **Cgroup de la VM:** `/sys/fs/cgroup/system.slice/nidal-vm-<id>.service/`, que es donde `systemd-run` pone las unidades sin `--slice`. Si no existe, se usa `systemctl show -p ControlGroup --value`. Se leen `cpu.stat` (`usage_usec`) y `memory.current`.
  - **Disco:** QMP `query-blockstats` con un timeout de **1 s**, sumando `rd_bytes`/`wr_bytes` de la entrada con `device == "disk0"`.
  - **Red:** `/sys/class/net/<tap_name(id)>/statistics/{tx_bytes → net_rx_bytes, rx_bytes → net_tx_bytes}`.
  - **Host:**
    - `/proc/stat`, primera línea: `busy = total - idle - iowait`;
    - `/proc/meminfo` (`MemTotal`, `MemAvailable`);
    - `/proc/loadavg`;
    - `df -B1 --output=size,avail <data_dir>`.
  - **`host_info`:** hostname (`/proc/sys/kernel/hostname`), `available_parallelism`, `/proc/sys/kernel/osrelease` y la primera línea de `qemu-system-x86_64 --version` (guardada en un `OnceLock`).
  - Los parsers son funciones puras.
- **Aceptación:**
  - P: `cargo test -p nidal-agent metrics` con fixtures de `cpu.stat`, `/proc/stat`, `/proc/meminfo`, `df` y la respuesta de `query-blockstats`.
  - K+R: el test `lifecycle` existente gana un paso: dos `sample` separados 2 s dan `cpu_usec` creciente y `mem_bytes > 0`.
- **Dependencias:** T22. **Entorno:** P (+K).

### T30. `open_console` en el agente

- **Objetivo:** dar al control un flujo bidireccional hacia el socket serie o el VNC.
- **Archivos:** `crates/nidal-agent/src/lib.rs`.
- **Contenido:** `UnixStream::connect(run_dir/<id>/{serial.sock|vnc.sock})`, con un timeout de 2 s. Si el socket no existe → error "la VM no está en ejecución". `do_start` pasa `vnc_sock` al generador (T23).
- **Aceptación:** K+R (`#[ignore]`, dentro del test de T32): `open_console(id, Vnc)` y leer 12 bytes da `RFB 003.008\n`.
- **Dependencias:** T22, T23. **Entorno:** P (+K).

### T31. API de ISOs

- **Objetivo:** subir, descargar y borrar ISOs por API.
- **Archivos:** `crates/nidal-control/src/api/images.rs`, `lib.rs` (`AppState.limits: Limits { max_iso_bytes, allow_private_downloads }`), `crates/nidal-server/src/main.rs` (opciones `--max-iso-gb`, por defecto 16, y `--allow-private-downloads`, desactivada por defecto) y `reconcile.rs` (`sync_images` usa `ImageInfo.format` en vez de `'qcow2'` fijo; se hace `pub(crate)` para reutilizarlo).
- **Endpoints:**
  - `GET /api/images`: añade `format` e `in_use: bool` (referenciada por `image_id` o por alguna ranura de CD).
  - `PUT /api/isos/{name}`, cuerpo `application/octet-stream`:
    - `DefaultBodyLimit::disable()` **solo en esta ruta**;
    - `Body::into_data_stream()` → `StreamReader` → `node.store_iso(name, reader, max)`;
    - si `Content-Length > max`, 413 sin leer el cuerpo;
    - respuestas: 201 con `ImageView`; 400 si el nombre o el contenido no son válidos; 409 si ya existe; 413 si es demasiado grande.
  - `POST /api/isos/download {url, name?, sha256?}`:
    - valida con `validate_download_url`;
    - si no hay `name`, toma el último segmento de la ruta de la URL y debe pasar `is_iso_name`;
    - `sha256`, si viene, son 64 caracteres hexadecimales;
    - 409 si ya existe;
    - lanza la tarea `iso_download` y responde 202 `{task_id}`. Al terminar bien, hace upsert de la fila.
  - `DELETE /api/images/{name}`: 409 si `in_use`; si no, `node.delete_image` y borra la fila. Sirve también para las qcow2.
- **Aceptación:** `cargo test -p nidal-control api::images` con `FakeNode`:
  - (a) subir → 201 y aparece con `format = iso`;
  - (b) nombre `../a.iso` → 400;
  - (c) duplicado → 409;
  - (d) con `max_iso_bytes` pequeño → 413;
  - (e) descargar → 202 y `GET /api/tasks/{id}` llega a `succeeded`;
  - (f) URLs `ftp://`, `file://`, `http://u:p@h/` y `http://10.0.0.1/` → 400;
  - (g) borrar una imagen en uso → 409.
- **Dependencias:** T26, T27, T28. **Entorno:** P.

### T32. VMs desde ISO y CD-ROM en caliente

- **Objetivo:** instalar SO sin imagen cloud, incluido Windows con virtio-win como segundo CD.
- **Archivos:** `crates/nidal-control/src/api/instances.rs`, `crates/nidal-agent/src/{lib.rs, storage.rs}` y `crates/nidal-cli/src/main.rs`.
- **Control:**
  - `create_instance` busca `(id, format)` de la imagen:
    - **qcow2**: `ssh_keys` no puede estar vacío (400 en `ssh_keys`);
    - **iso**: `disk_gb` vale 20 por defecto; `user` y `ssh_keys` se ignoran (se guardan vacíos); `cdrom0_image_id = image_id`.
  - `extra_iso`: debe existir y ser ISO (si no, 400 o 404) y va a `cdrom1_image_id`.
  - `load_spec` y `fetch_instances` hacen `LEFT JOIN` con las dos ranuras y devuelven `image_format` y `cdroms`.
  - `PUT /api/instances/{id}/cdroms/{slot}` (`slot` ∈ 0, 1) con `{iso: string | null}`: valida que la ISO existe y es ISO, y actualiza la columna. Con el candado de la instancia, si está `running` o `paused`, llama a `node.change_cdrom`. Responde 200 con `Instance`.
- **Agente:**
  - `create_instance` con ISO: `storage::create_blank_disk(dst, size_gb)` (`qemu-img create -f qcow2 <dst> <N>G`), sin seed ni comprobación de la base.
  - `do_start`: seed solo si es qcow2; `cdroms` → `images/<name>`.
  - `change_cdrom`: si la unidad está inactiva → `Ok`. Si no, con `Some` → `blockdev-change-medium {"id":"cdrom<slot>","filename":<ruta>,"format":"raw"}`; con `None` → `eject {"id":"cdrom<slot>","force":true}`.
- **CLI:** `--extra-iso <nombre>`. Si no hay clave SSH por defecto, ya no falla: envía la lista vacía y el servidor decide (qcow2 → 400 con mensaje claro).
- **Aceptación:**
  - P (`FakeNode`):
    - (a) crear desde ISO sin claves → 201, `cdroms[0]` con la ISO e IP asignada;
    - (b) imagen qcow2 sin claves → 400;
    - (c) `extra_iso` que apunta a una qcow2 → 400;
    - (d) cambiar el CD con la VM parada actualiza la DB **sin** llamar a `change_cdrom`; con la VM en marcha sí la llama;
    - (e) borrar una ISO montada en un CD → 409 (T31).
  - K+R (`#[ignore]`, en el agente): VM con una ISO mínima creada con `xorriso` (no hace falta que arranque nada):
    - `start` → `Running`;
    - `query-block` muestra `cdrom0` con `inserted.file` igual a la ruta;
    - `change_cdrom(0, None)` → `query-block` sin `inserted`;
    - `open_console(Vnc)` → `RFB 003.008`.
- **Dependencias:** T21, T22, T23, T27. **Entorno:** P (+K).

### T33. Colector de métricas y SSE

- **Objetivo:** gráficas en vivo con 1 h de historial, sin base de series temporales.
- **Archivos:** `crates/nidal-control/src/metrics.rs`, `crates/nidal-control/src/api/metrics.rs`, `lib.rs` (`AppState.metrics: Arc<Metrics>`) y `nidal-server/src/main.rs` (`metrics::spawn_collector`).
- **Contenido:**
  - `Metrics { state: Mutex<..>, tx: broadcast::Sender<Arc<Snapshot>> }`, con `VecDeque<Point>` de capacidad **720** por VM y para el host.
  - Cada 5 s (`interval` con `MissedTickBehavior::Skip`):
    - pide `node.list_live()` y luego `sample` de cada VM y `host_sample`, cada uno con un timeout de 2 s; un error se salta;
    - **no** toma el candado de la instancia (no debe esperar 30 s detrás de un `stop`);
    - calcula las tasas con la muestra anterior:
      - `cpu_pct = Δusage_usec / (Δt_µs · vcpus) · 100`, normalizada a los vCPU asignados; `vcpus` sale de la DB;
      - B/s de disco y red;
      - `mem_bytes` tal cual;
      - si un contador baja (la VM se reinició), se reinicia la serie sin emitir el punto;
    - emite un `Snapshot { ts, host, vms: {id: Point} }` por `broadcast`;
    - descarta las series de VMs que ya no están en la DB.
  - **API:**
    - `GET /api/node/metrics` (historial del host);
    - `GET /api/instances/{id}/metrics` (historial de la VM);
    - `GET /api/metrics/stream`: SSE con `event: metrics` y el `Snapshot` en JSON, y `KeepAlive::default()`. El stream se construye con `futures_util::stream::unfold` sobre el `broadcast::Receiver`, sin añadir `tokio-stream`. `Lagged` se ignora y se sigue.
- **Aceptación:** `cargo test -p nidal-control metrics`:
  - (a) funciones puras de tasas, incluidos el reinicio del contador y `Δt = 0`;
  - (b) el anillo no pasa de 720;
  - (c) `collect_once()` con `FakeNode` y luego el historial tiene 1 punto;
  - (d) SSE: petición `oneshot`, `collect_once()` y la primera trama del cuerpo, con timeout de 2 s, contiene `event: metrics` y el id de la VM;
  - (e) sin credenciales → 401 (cubierto por el test de OpenAPI).
- **Dependencias:** T29 (y T22 para el fake). **Entorno:** P.

### T34. Proxy WebSocket de consolas

- **Objetivo:** consola serie y VNC desde el navegador, autenticadas, sin exponer nada en la red.
- **Archivos:** `crates/nidal-control/src/api/console.rs`, `lib.rs` (`AppState.serial_in_use: Mutex<HashSet<Uuid>>`), `crates/nidal-control/Cargo.toml` (`axum` con `ws`; dev-dep `tokio-tungstenite` 0.30) y `Cargo.toml` raíz.
- **Endpoint:** `GET /api/instances/{id}/console/{kind}` (`kind` ∈ `serial`, `vnc`), registrado con `any(...)` y documentado con utoipa (101 / 401 / 403 / 404 / 409). **Orden de los extractores: `State`, `AuthUser`, `Path`, `HeaderMap` y, el último, `WebSocketUpgrade`**, para que sin credenciales responda 401 y no 400.
- **Flujo:**
  1. `same_origin(headers)`; si falla → 403, se autentique como se autentique;
  2. resolver la VM; si no está `running`/`paused` → 409;
  3. para `serial`, si ya hay otro cliente → 409 "consola serie en uso"; el guard se libera al cerrar;
  4. `node.open_console` **antes** de la actualización, para que los errores salgan como códigos HTTP;
  5. `ws.protocols(["binary"]).max_message_size(1 << 20).on_upgrade(...)`;
  6. bucle con `tokio::select!`: un mensaje `Binary`/`Text` del navegador → `write_all` al socket; leer hasta 16 KiB del socket → `Message::Binary`; EOF o `Close` en cualquiera de los dos lados → cerrar ambos;
  7. todo el bucle va dentro de `timeout_at(expires_at)` si la sesión es por cookie, de modo que la consola se corta al caducar la sesión.
- **Aceptación:** `cargo test -p nidal-control console`, con el router servido por `axum::serve` en `127.0.0.1:0` (HTTP plano en el test) y `tokio-tungstenite` como cliente:
  - (a) sin credenciales → la actualización falla con 401;
  - (b) cookie válida y `Origin: https://evil.example` → 403;
  - (c) Bearer sin `Origin` → se envían bytes binarios y vuelven por el eco del `FakeNode`;
  - (d) una segunda conexión serie a la misma VM → 409 mientras la primera siga abierta, y 101 cuando se cierra;
  - (e) VM parada → 409.
- **Dependencias:** T24, T30 (T22 para el fake). **Entorno:** P.

### T35. Clonado de disco a imagen

- **Objetivo:** el "clonado de discos" del roadmap: guardar el disco de una VM parada como imagen qcow2 plana, reutilizable para crear VMs. Por ejemplo, una VM instalada desde ISO se convierte en plantilla.
- **Archivos:** `crates/nidal-agent/src/storage.rs` (`clone_disk`) y `crates/nidal-control/src/api/instances.rs`.
- **Agente:**
  - la unidad debe estar inactiva; si no, error;
  - `name` pasa `is_image_name`, no acaba en `.iso` y `images/<name>.qcow2` no existe;
  - `qemu-img convert -p -O qcow2 <disk0> images/.<name>.qcow2.part-<uuid>`, leyendo stdout separado por `\r` y extrayendo `(xx.xx/100%)` → `Percent`;
  - `rename`; el guard borra el parcial si algo falla.
- **Control:** `POST /api/instances/{id}/save-image {name}` → 409 si la VM no está `stopped`; si no, tarea `disk_clone` y 202 `{task_id}`. Al terminar bien, upsert de la imagen.
- **Aceptación:**
  - P: parser del progreso (`"    (45.00/100%)\r"` → 45).
  - H: convertir un overlay de 64 MiB da una qcow2 **sin** `backing-filename` en `qemu-img info --output=json`.
  - P (`FakeNode`): VM en marcha → 409; VM parada → 202 y la tarea llega a `succeeded`.
- **Dependencias:** T26 (T22). **Entorno:** H.

### T36. APIs de solo lectura: nodo, redes y volúmenes

- **Objetivo:** los datos del dashboard y de las páginas de discos y redes.
- **Archivos:** `crates/nidal-control/src/api/node.rs` y `api/mod.rs`.
- **Endpoints:**
  - `GET /api/node`: `HostInfo` + `HostCounters` actuales + número de VMs por estado.
  - `GET /api/networks`: nombre, bridge, cidr, gateway, IPs usadas y libres, y lista `{ip, instance}`.
  - `GET /api/volumes`: id, instancia, ruta relativa, `size_bytes` e imagen base.
- **Aceptación:** `cargo test -p nidal-control api::node`: 200 con los datos del `FakeNode` y de la DB, y 401 sin credenciales (test de OpenAPI).
- **Dependencias:** T29 (T22). **Entorno:** P.

### T37. Exportación de OpenAPI y comprobación de deriva

- **Objetivo:** que los tipos TypeScript salgan de la API real y que el CI detecte si se desincronizan.
- **Archivos:**
  - `crates/nidal-control/src/lib.rs`: `pub fn openapi() -> utoipa::openapi::OpenApi`, que construye el `OpenApiRouter::<AppState>` sin estado y devuelve `split_for_parts().1`; `router()` la reutiliza;
  - `crates/nidal-server/src/main.rs`: opción `--print-openapi`, que imprime el JSON con formato y sale **antes** de tocar la DB o exigir root;
  - `web/src/lib/api/openapi.json` (versionado).
- **Aceptación:** un test de `nidal-control` compara `serde_json::to_string_pretty(&openapi())` con el fichero versionado y, si difieren, falla con el comando para regenerarlo: `cargo run -q -p nidal-server -- --print-openapi > web/src/lib/api/openapi.json`.
- **Dependencias:** T31–T36. **Entorno:** P.

### T38. E2E del backend de la Fase 2

- **Objetivo:** demostrar con KVM real el backend completo y la UI servida, como hizo T17 en la Fase 1.
- **Archivos:**
  - `tests/lib.sh`: se extraen de `e2e-fase1.sh` `start_server`, `cleanup`, `log` y `fail`. `e2e-fase1.sh` hace `source` de este fichero y su comportamiento no cambia.
  - `tests/e2e-fase2.sh`.
- **Pasos** (con el token Bearer que la CLI guarda en `NIDAL_CONFIG`, leído con `jq`):
  1. servidor y login (como en la Fase 1);
  2. **UI:**
     - `curl -sI /` → 200 y `content-security-policy` contiene `script-src 'self' 'sha256-`;
     - `/vms/x` → 200 `text/html`;
     - `/api/nope` → 404 JSON.

     Si la UI no está compilada, el paso se marca como omitido. En CI siempre está;
  3. **SSRF:**
     - `POST /api/isos/download {"url":"http://127.0.0.1:18443/x.iso"}` → 400;
     - `{"url":"http://localhost:18443/x.iso","name":"x.iso"}` → la tarea acaba en `failed` con un error que menciona la dirección bloqueada;
  4. **Descarga real:** leer `https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64/latest-releases.yaml`, tomar `iso` y `sha256` del sabor `alpine-virt` y lanzar `POST /api/isos/download` con el `sha256`. Hacer *polling* de la tarea (máximo 300 s) hasta `succeeded` y comprobar que el log no está vacío. La URL se puede sustituir con `E2E_ISO_URL`;
  5. **Subida:**
     - ISO mínima con `xorriso`, subida con `curl -T` y `PUT` → 201;
     - un fichero de texto como `.iso` → 400;
     - `DELETE` → 204;
  6. **VM desde ISO:** `POST /api/instances {"image":"<alpine>.iso","vcpus":1,"memory_mb":512,"disk_gb":2,"name":"e2e-iso"}` → 201 y `nc -U $RUN_DIR/<id>/vnc.sock | head -c 12` = `RFB 003.008`;
  7. **Métricas:**
     - `curl -N --max-time 12 -H "Authorization: Bearer ..." /api/metrics/stream` contiene `event: metrics` y el id;
     - `GET /api/instances/<id>/metrics` tiene al menos un punto;
  8. **CD:** `PUT .../cdroms/0 {"iso":null}` → 200 con `cdroms[0] == null`;
  9. **Clonado:** `stop --force`, luego `POST .../save-image {"name":"e2e-tpl"}` → la tarea llega a `succeeded` y `GET /api/images` contiene `e2e-tpl`;
  10. **Limpieza:** borrar la VM y las ISOs; no deben quedar unidades activas.
- **CI:**
  - el job `e2e` instala además `netcat-openbsd` y `jq`;
  - ejecuta `e2e-fase1.sh` (umbral de 60 s) y después `e2e-fase2.sh`;
  - ejecuta también los tests `#[ignore]` del agente: `sudo -E NIDAL_TEST_IMAGE=... cargo test -p nidal-agent -- --ignored`;
  - sin el paso manual de iptables (T25).
- **Aceptación:** `sudo -E bash tests/e2e-fase2.sh` termina con 0 en la WSL de desarrollo y en CI, y `e2e-fase1.sh` sigue verde (en WSL, por debajo de 15 s).
- **Dependencias:** T25, T31–T37 y T41 (para el paso 2). **Entorno:** K + R.

### T40. Esqueleto de `web/`

- **Objetivo:** el proyecto SvelteKit 3 mínimo que compila a estáticos.
- **Archivos:** `web/` (package.json, package-lock.json, `vite.config.ts`, `tsconfig.json`, `src/app.html`, `src/app.css`, `src/routes/+layout.ts`, `src/routes/+layout.svelte`, `src/routes/+page.svelte`, `.nvmrc`) y `.gitignore` (`web/node_modules`, `web/build`, `web/.svelte-kit`).
- **Contenido:**
  - Crear con el CLI oficial: `npx sv@latest create web` con la plantilla mínima y TypeScript, y añadir `tailwindcss` y `vitest` con `npx sv add`. Si el asistente pregunta, sin *prettier/eslint* para mantenerlo pequeño.
  - Cambiar al adaptador estático: `npm i -D @sveltejs/adapter-static@^4`.
  - `vite.config.ts`: `plugins: [tailwindcss(), sveltekit({ adapter: adapter({ pages: 'build', assets: 'build', fallback: '200.html', precompress: false, strict: true }) })]`. Comprobar que **no** existe `svelte.config.js`.
  - `src/routes/+layout.ts`: `export const ssr = false; export const prerender = false;`.
  - `package.json`: `engines.node ">=22.17"` y los scripts `dev`, `build`, `check` (`svelte-check`), `test` (`vitest run`) y `gen:api` (ver T43).
  - Proxy de desarrollo en `server.proxy['/api']`: `target: 'https://localhost:8443'`, `secure: false`, `ws: true`, `changeOrigin: true`, y en `configure` reescribir la cabecera `origin` a `https://localhost:8443` en `proxyReq` y `proxyReqWs`, para que pase T24. Si la API de `configure` difiere en Vite 8, alternativa: `headers: { origin: ... }`.
  - Si los cambios en drvfs no se detectan en desarrollo: `server.watch.usePolling` cuando `VITE_POLL=1`.
- **Aceptación:** en WSL, `cd web && npm ci && npm run check && npm test && npm run build` termina con 0 y genera `web/build/200.html` y `web/build/_app/immutable/`.
- **Dependencias:** T20. **Entorno:** N.

### T41. UI embebida, fallback SPA y CSP

- **Objetivo:** que `nidal-server` sirva la UI con cabeceras de seguridad, compile o no la UI.
- **Archivos:** `crates/nidal-server/src/web.rs`, `main.rs` (`nidal_control::router(state).fallback(web::serve)`) y `Cargo.toml` (`rust-embed` 8 con `mime-guess`, `sha2`, `base64`).
- **Contenido:**
  - `#[derive(Embed)] #[folder = "../../web/build"] #[allow_missing = true] struct Assets;`
  - `resolve(path) -> Target` (función pura):
    - `/api/...` → 404 JSON;
    - `/` → `200.html`;
    - fichero existente → ese fichero;
    - ruta sin extensión → `200.html`;
    - cualquier otra → 404.

    Se rechazan los segmentos `..`. Si no hay `200.html` (UI sin compilar), se sirve una página HTML fija: "La Web UI no está incluida: `cd web && npm ci && npm run build`".
  - `Cache-Control`: `_app/immutable/*` → `public, max-age=31536000, immutable`; el resto → `no-cache`. `ETag` a partir de `metadata.sha256_hash()`, y `If-None-Match` → 304.
  - Cabeceras en todas las respuestas de la UI:
    - `Content-Security-Policy` (abajo);
    - `X-Content-Type-Options: nosniff`;
    - `Referrer-Policy: no-referrer`;
    - `X-Frame-Options: DENY`;
    - `Cross-Origin-Opener-Policy: same-origin`.
  - CSP, calculada una vez en un `OnceLock`:
    ```
    default-src 'self'; script-src 'self' <'sha256-…' de cada <script> inline de 200.html>;
    style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:;
    connect-src 'self'; worker-src 'self' blob:; object-src 'none'; base-uri 'self';
    form-action 'self'; frame-ancestors 'none'
    ```
    `inline_script_hashes(html)` recorre las etiquetas `<script ...>` que no tienen `src=` y aplica `base64(sha256(contenido exacto))`.
- **Aceptación:** `cargo test -p nidal-server web`:
  - (a) tabla de `resolve`, incluidas `/../etc/passwd` y `/api/x`;
  - (b) `inline_script_hashes` sobre un fixture con un script inline y otro con `src`: sale un solo hash, igual al calculado en el test;
  - (c) sin la UI compilada, `cargo build` funciona y `/` devuelve la página de aviso.

  Manual (con la UI compilada): abrir `https://localhost:8443/` en Chrome y comprobar que la consola de DevTools no muestra violaciones de CSP.
- **Dependencias:** T40. **Entorno:** P.

### T42. CI: job `web` y e2e con la UI embebida

- **Objetivo:** que la UI se compile, se pruebe y se embeba en cada push.
- **Archivos:** `.github/workflows/ci.yml`.
- **Jobs:**
  - **`web`** (`ubuntu-24.04`):
    - `actions/setup-node@v7` con `node-version-file: web/.nvmrc` y caché de npm;
    - en `web/`: `npm ci`, `npm run check`, `npm test` y `npm run build`;
    - `npm run gen:api` + `git diff --exit-code web/src/lib/api/` (la deriva de tipos, a partir de T43);
    - sube `web/build` como artefacto.
  - **`e2e`**: `needs: [check, web]` y descarga el artefacto en `web/build` antes de `cargo build`.
  - **`check`** sigue sin Node (`allow_missing`).
- **Aceptación:** el workflow pasa en verde en un PR. En el log de `e2e`, el paso 2 de T38 no aparece como omitido.
- **Dependencias:** T40. **Entorno:** —.

### T43. Cliente de API, login y layout

- **Objetivo:** el armazón de la UI y la autenticación con la cookie existente.
- **Archivos:**
  - `web/src/lib/api/{schema.d.ts (generado), client.ts, ws.ts}`;
  - `web/src/routes/+layout.svelte` y `web/src/routes/login/+page.svelte`;
  - `web/src/lib/components/{Nav.svelte, ErrorBanner.svelte}`.
- **Contenido:**
  - `gen:api` = `npx --yes openapi-typescript@7.13.0 src/lib/api/openapi.json -o src/lib/api/schema.d.ts` (D20).
  - `client.ts`: `api<T>(method, path, body?)` con `credentials: 'same-origin'` y JSON. Si la respuesta no es OK, lanza `ApiError {status, message, fields}`; con 401 → `goto('/login')`.
  - `ws.ts`: `wsUrl(path)` → `wss://${location.host}${path}`.
  - Login: `POST /api/auth/login` y luego `goto('/')`. Layout: `GET /api/auth/me` al cargar; navegación (Panel, VMs, Imágenes, Discos, Redes, Tareas), usuario y "Salir" (`/api/auth/logout`).
  - Interfaz en español, accesible: etiquetas en los formularios y foco visible.
- **Aceptación:**
  - `npm test`: `client.ts` con `fetch` simulado (un 400 con `fields` se convierte en `ApiError` con los campos; un 401 provoca la redirección) y `wsUrl`.
  - Manual: con `npm run dev` y el servidor en marcha, login correcto, mensaje con contraseña incorrecta y "Salir" que vuelve al login. Lo mismo servido por `nidal-server`.
- **Dependencias:** T37, T41. **Entorno:** N.

### T44. Dashboard, listado de VMs y gráficas

- **Archivos:**
  - `web/src/lib/stores/metrics.svelte.ts`: un único `EventSource('/api/metrics/stream')` compartido. Al cargar rellena con los historiales y mantiene 720 puntos por serie;
  - `web/src/lib/components/Chart.svelte`: `polyline` en SVG con `viewBox`, eje del máximo, unidad y `aria-label` con el último valor;
  - `web/src/lib/format.ts` (bytes, B/s y %);
  - `web/src/routes/+page.svelte`;
  - `web/src/routes/vms/+page.svelte`.
- **Contenido:**
  - **Dashboard:** hostname, kernel, versión de QEMU, CPU, RAM, disco de `data_dir`, carga y VMs por estado (`GET /api/node`), más gráficas de CPU y RAM del host.
  - **Listado de VMs:** nombre, estado, IP, vCPU, RAM, imagen y minigráfica de CPU. Acciones:
    - arrancar;
    - apagar: si da 409 ofrece "Forzar";
    - pausar/reanudar;
    - borrar, con confirmación que exige escribir el nombre.

    *Polling* de `/api/instances` cada 5 s.
- **Aceptación:**
  - `npm test`: `format.ts` y la función pura que genera los puntos del `polyline`.
  - Manual: con una VM Debian en marcha, la gráfica de CPU se mueve al ejecutar `stress`/`yes > /dev/null` dentro de la VM.
- **Dependencias:** T43, T33, T36. **Entorno:** N.

### T45. Asistente de creación

- **Archivos:** `web/src/routes/vms/new/+page.svelte` y `web/src/lib/create.ts`.
- **Contenido:**
  1. **Origen:** imagen cloud o ISO (listas de `GET /api/images` por `format`);
  2. **Recursos:** vCPU (1..CPUs del host), RAM, disco (20 GiB por defecto si es ISO) y firmware;
  3. **Acceso:** con cloud, claves SSH (textarea, una por línea); con ISO, un segundo CD opcional (se sugiere el primer `virtio-win*.iso` si existe) y un aviso con los datos de red para el instalador (D13);
  4. **Revisión** → `POST /api/instances`.

  Los errores 400 se pintan junto a su campo.
- **Aceptación:**
  - `npm test`: `create.ts` construye la petición a partir del estado del formulario (con ISO no envía claves; con cloud las recorta y quita las vacías).
  - Manual: crear una VM cloud y otra desde ISO.
- **Dependencias:** T43, T32. **Entorno:** N.

### T46. Imágenes e ISOs

- **Archivos:** `web/src/routes/images/+page.svelte` y `web/src/lib/upload.ts`.
- **Contenido:**
  - Tabla (nombre, formato, tamaño, en uso).
  - **Subir ISO:** `XMLHttpRequest` `PUT /api/isos/{name}` con barra de progreso (`upload.onprogress`). `fetch` no da progreso de subida.
  - **Descargar por URL:** el nombre se deriva de la URL y es editable, con `sha256` opcional. Redirige a la tarea creada.
  - **Borrar:** el 409 se explica ("en uso por ...").
- **Aceptación:**
  - `npm test`: derivación del nombre desde la URL (`.../alpine-virt-3.25.1-x86_64.iso?x=1` → `alpine-virt-3.25.1-x86_64.iso`) y validación con la misma regla que `is_iso_name`.
  - Manual: subir una ISO de unos 70 MB desde Windows y ver el progreso.
- **Dependencias:** T43, T31. **Entorno:** N.

### T47. Historial de tareas

- **Archivos:** `web/src/routes/tasks/+page.svelte` y `web/src/routes/tasks/[id]/+page.svelte`.
- **Contenido:**
  - Lista con tipo, objetivo, estado, progreso, fechas y usuario. *Polling* cada 2 s mientras haya alguna en curso.
  - Detalle con barra de progreso, `<pre>` del log, error y botón "Cancelar".
- **Aceptación:** manual: una descarga muestra el progreso y se puede cancelar; tras la cancelación figura como `failed` con "cancelada".
- **Dependencias:** T43, T26. **Entorno:** N.

### T48. Discos y redes

- **Archivos:** `web/src/routes/storage/+page.svelte` y `web/src/routes/network/+page.svelte`.
- **Contenido:** tablas de `GET /api/volumes` y `GET /api/networks`, de solo lectura.
- **Aceptación:** manual: se ven el disco y la IP de cada VM.
- **Dependencias:** T43, T36. **Entorno:** N.

### T49. Detalle de VM

- **Archivos:** `web/src/routes/vms/[id]/+page.svelte`.
- **Contenido:**
  - Datos y acciones (como en T44).
  - Gráficas de CPU, RAM, disco (lectura y escritura) y red (rx y tx), con el historial y el SSE.
  - Ranuras de CD con selector de ISO y "Expulsar" (`PUT .../cdroms/{slot}`).
  - "Guardar como imagen" (solo con la VM parada), que enlaza a la tarea.
  - Panel con los datos de red para VMs instaladas desde ISO (IP/prefijo, gateway, DNS).
  - Pestañas "Consola serie" y "Consola gráfica", que se montan en T50 y T51.
- **Aceptación:** manual: expulsar el CD de una VM ISO en marcha, y `query-block` vía `nc -U qmp.sock` confirma que no hay medio.
- **Dependencias:** T44, T32, T35. **Entorno:** N.

### T50. Consola serie (xterm.js)

- **Archivos:** `web/src/lib/components/SerialConsole.svelte` (`@xterm/xterm` 6.0.0, `@xterm/addon-fit` 0.11.0).
- **Contenido:**
  - `binaryType = 'arraybuffer'`; `term.onData(d => ws.send(new TextEncoder().encode(d)))`; `onmessage` → `term.write(new Uint8Array(e.data))`.
  - `FitAddon` al redimensionar.
  - Botón "Reconectar". Si la conexión falla, el mensaje dice "¿VM parada u otra consola serie abierta?" (el navegador no expone el código HTTP de un *upgrade* fallido).
  - Importación dinámica (`await import('@xterm/xterm')`) para no cargarla en el resto de páginas.
- **Aceptación:** manual: en una VM Debian cloud, Enter muestra `login:`, se puede escribir, y una segunda pestaña recibe el aviso. Sin violaciones de CSP.
- **Dependencias:** T49, T34. **Entorno:** N.

### T51. Consola gráfica (noVNC)

- **Archivos:** `web/src/lib/components/VncConsole.svelte` (`@novnc/novnc` 1.7.0).
- **Contenido:**
  - `const { default: RFB } = await import('@novnc/novnc')`;
  - `new RFB(el, wsUrl(...), { shared: true })`, `scaleViewport = true` y `resizeSession = false`;
  - botones Ctrl+Alt+Supr (`sendCtrlAltDel()`), pantalla completa y reconectar;
  - eventos `connect` y `disconnect` en un indicador de estado.

  Si `vite build` falla por *top-level await* o sintaxis moderna en noVNC, se fija `build.target: 'es2022'` (o `esnext`) en `vite.config.ts`.
- **Aceptación:** manual:
  - una VM desde la ISO de Alpine muestra el menú de arranque y el `login:`, y el teclado funciona;
  - el ratón está alineado (usb-tablet) en una ISO gráfica;
  - una VM Debian cloud muestra la consola de texto VGA;
  - sin violaciones de CSP.
- **Dependencias:** T49, T34. **Entorno:** N.

### T55. Paquete `.deb`

- **Objetivo:** `apt install ./nidal_<v>_amd64.deb` deja el servicio en marcha.
- **Archivos:** `crates/nidal-server/Cargo.toml` (`[package.metadata.deb]`), `packaging/deb/nidal-server.service`, `packaging/deb/nidal.default` y `scripts/build-deb.sh`.
- **Metadatos:**
  - `name = "nidal"`, `section = "admin"`, `priority = "optional"`, `license-file = ["LICENSE", "0"]`;
  - `depends = "$auto, qemu-system-x86, qemu-utils, ovmf, xorriso, nftables, systemd, ca-certificates"`;
  - `assets`:
    - `["target/release/nidal-server", "usr/bin/", "755"]`;
    - `["target/release/nidal", "usr/bin/", "755"]`;
    - `["packaging/deb/nidal.default", "etc/default/nidal", "644"]`;
    - `["README.md", "usr/share/doc/nidal/", "644"]`;
  - `conf-files = ["/etc/default/nidal"]`;
  - `systemd-units = { unit-name = "nidal-server", unit-scripts = "packaging/deb", enable = true, start = true }`. Confirmar los nombres de las claves en `systemd.md` de cargo-deb.
- **Unidad:**
  ```ini
  [Unit]
  Description=Nidal (plano de control y agente)
  After=network-online.target
  Wants=network-online.target

  [Service]
  EnvironmentFile=-/etc/default/nidal
  ExecStart=/usr/bin/nidal-server
  Restart=on-failure
  RestartSec=2
  StateDirectory=nidal
  StateDirectoryMode=0700
  # Sin RuntimeDirectory: systemd borraría /run/nidal al parar el servicio y las VMs
  # (que siguen vivas en sus propias unidades) perderían sus sockets QMP/VNC/serie.

  [Install]
  WantedBy=multi-user.target
  ```
  Con `KillMode` por defecto, parar el servicio no toca las VMs, porque viven en `nidal-vm-*.service` (decisión 3 de la Fase 1).
- **`/etc/default/nidal`:** plantilla comentada con `NIDAL_LISTEN`, `NIDAL_TLS_SAN`, `NIDAL_VM_DNS` y `NIDAL_ADMIN_PASSWORD`, más la nota: "si no se define, la contraseña de admin aparece una vez en `journalctl -u nidal-server`".
- **`scripts/build-deb.sh`:** `(cd web && npm ci && npm run build)`, después `cargo build --release -p nidal-server -p nidal-cli` y `cargo install cargo-deb --locked --version '^3.8'` si falta. Por último, `cargo deb -p nidal-server --no-build`.
- **Aceptación:** `bash scripts/build-deb.sh` genera `target/debian/nidal_*_amd64.deb`, y `dpkg-deb -c` lista los dos binarios, la unidad y `/etc/default/nidal`.
- **Dependencias:** ninguna para empezar; la UI se incluye cuando existe T41. **Entorno:** P (+N).

### T56. CI del `.deb`

- **Archivos:** `.github/workflows/ci.yml` (job `deb`, `needs: web`).
- **Contenido:**
  1. descargar el artefacto de la UI y `cargo build --release`;
  2. `cargo deb -p nidal-server --no-build`;
  3. `docker run --rm -v "$PWD/target/debian:/d" debian:trixie bash -c "apt-get update && apt-get install -y /d/nidal_*.deb && nidal-server --version && nidal --version && dpkg -L nidal | grep -q nidal-server.service"`;
  4. subir el `.deb` como artefacto.

  En el contenedor no hay systemd: esta prueba valida dependencias y contenido, no el arranque. El arranque lo cubre T57.
- **Aceptación:** el job pasa en verde y el artefacto se puede descargar.
- **Dependencias:** T55, T41, T42.

### T57. Prueba manual en Debian 13 limpio

- **Entorno:** la VM Hyper-V con Debian 13 de la Fase 1, sin escritorio, 4 GB de RAM y virtualización anidada activada.
- **Checklist** (anotar el resultado en el PR):
  1. `sudo apt install ./nidal_*.deb` instala sin errores y trae QEMU, OVMF, etc.;
  2. `systemctl is-active nidal-server` → `active`; la contraseña aparece en `journalctl -u nidal-server`;
  3. desde el navegador de Windows: `https://<ip-vm>:8443`. Hay un aviso de certificado: importar `ca.pem` o aceptar la excepción;
  4. login, crear una VM cloud de 512 MB (hace falta `scripts/fetch-image.sh` o un `save-image`) y una VM desde la ISO de Alpine descargada por URL desde la UI;
  5. ver las gráficas moverse y usar las dos consolas;
  6. `sudo systemctl restart nidal-server`: las VMs siguen vivas y las consolas reconectan;
  7. `sudo reboot`: al volver, las VMs con `desired=running` arrancan;
  8. instalar el mismo `.deb` con la versión incrementada (actualización): las VMs no se reinician y la DB tiene su copia en `/var/lib/nidal/backups/` solo si hubo migración nueva;
  9. `sudo apt remove nidal`: el servicio se para y las VMs y `/var/lib/nidal` se conservan.
- **Dependencias:** T56, T51.

### T59. Cierre

- **Archivos:** `README.md`, `Cargo.toml` (versión `0.2.0`) y este documento.
- **README:**
  - estado "Fase 2 completada";
  - capturas opcionales;
  - instalación con `.deb`;
  - Web UI;
  - ISOs y Windows (Load driver → `viostor` del CD de virtio-win; NetKVM tras instalar);
  - Node solo para compilar;
  - preparación de WSL;
  - eliminar la sección manual de Docker.
- **Checklist de navegador** (Chrome y Firefox): login y logout, dashboard en vivo, asistente cloud e ISO, subida, descarga y cancelación, CD, guardar como imagen, consola serie, consola VNC y ausencia de violaciones de CSP en la consola.
- **Dependencias:** todas.

---

## 3. Seguridad (resumen verificable)

| Amenaza | Medida | Dónde se prueba |
|---|---|---|
| Acceso a consolas sin sesión | `AuthUser` antes de `WebSocketUpgrade`; las rutas WS y SSE documentadas en OpenAPI quedan cubiertas por el test de 401 de la Fase 1 | T34 (a), T26 (f) |
| *Cross-site WebSocket hijacking* | `Origin` obligatorio igual a `https://<Host>` si viene (siempre en WS) | T34 (b), T24 |
| CSRF con la cookie | SameSite=Strict (Fase 1) + `Origin` en las peticiones mutantes con cookie | T24 |
| VNC/QMP/serie expuestos | Solo sockets Unix en `run_dir` (root); nunca `-vnc :N` ni websocket de QEMU | Snapshot de T23 |
| Consola abierta tras caducar la sesión | `timeout_at(expires_at)` en el bucle del proxy | T34 (revisión de código) |
| Subida de ISO: tamaño | `--max-iso-gb` (16), comprobado con `Content-Length` y contando bytes | T27 (b), T31 (d) |
| Subida de ISO: nombre | `is_iso_name` en el control **y** en el agente; escritura con `create_new` y `rename` | T27 (d) |
| Fichero que no es ISO | Firma ISO 9660/UDF; QEMU con `format=raw` explícito (sin adivinar el formato) | T27 (c), T23 |
| SSRF en las descargas | Solo http/https y sin credenciales en la URL; resolver que rechaza IPs no públicas; IPs literales y redirecciones comprobadas; `no_proxy`; desactivable solo con `--allow-private-downloads` | T28, T38 paso 3 |
| Agotar el disco | Límite por fichero; los parciales se borran si hay error, al cancelar y al arrancar | T27 (f), T28 (g) |
| XSS en la UI | CSP estricta en `script-src` (`'self'` + hashes), `object-src 'none'`, `frame-ancestors 'none'`, `nosniff`; Svelte escapa por defecto y no se usa `{@html}` | T41 |
| Clickjacking | `frame-ancestors 'none'` + `X-Frame-Options: DENY` | T41, T38 |
| Fuga del Referer | `Referrer-Policy: no-referrer` | T41 |

## 4. Pruebas: qué se prueba y dónde

| Capa | Herramienta | Qué cubre |
|---|---|---|
| Rust P (CI `check`) | `cargo test --workspace` | Validación, migraciones y copia de seguridad, tareas, API de ISOs con `FakeNode`, SSRF (incluida una descarga real contra un servidor local), métricas (parsers y tasas), SSE, proxy WS con un cliente real `tokio-tungstenite`, resolución de rutas y CSP de la UI, deriva de OpenAPI y generador QEMU (snapshots) |
| Rust H | El mismo comando con `qemu-img`/`xorriso` | `clone_disk`, ISO mínima |
| Rust K+R (CI `e2e`) | `cargo test -p nidal-agent -- --ignored` | Ciclo de vida de la Fase 1 + `sample`, VM ISO con cambio y expulsión de CD por QMP, banner VNC, reglas de iptables |
| Frontend (CI `web`) | `svelte-check` + **Vitest** (solo funciones de `src/lib`) | Cliente HTTP y errores, `wsUrl`, formateadores, geometría de las gráficas, constructor de la petición del asistente, nombre de ISO desde URL. **Sin tests de navegador** (D32) |
| E2E (CI `e2e` y WSL) | `tests/e2e-fase1.sh` + `tests/e2e-fase2.sh` | Entregable de la Fase 1 (regresión, incluida la salida a Internet sin el paso manual de iptables) y backend de la Fase 2 con KVM real: descarga real de una ISO pequeña, SSRF, subida, VM ISO, VNC, SSE, CD, clonado y cabeceras de la UI |
| Paquete (CI `deb`) | `debian:trixie` en Docker | Dependencias resolubles, binarios ejecutables y unidad incluida |
| Manual | Checklists de T57 y T59 | systemd real, actualización y reinicio en Debian 13; consolas e interfaz en navegador |

Las VMs de prueba son pequeñas: Alpine con 512 MB y disco de 2 GB. El Debian del e2e de la Fase 1 mantiene sus 2048 MB porque es el comando del entregable. Una VM Windows, si se prueba, con 4 GB y a mano.

## 5. Riesgos

1. **SvelteKit 3 es reciente**: la configuración está en `vite.config` y `svelte.config.js` ya no se admite. Muchos ejemplos de Internet están desfasados. *Mitigación:* seguir solo svelte.dev y validarlo en la ola 1 (T40), antes de escribir páginas.
2. **Empaquetado de noVNC 1.7** (ESM, posible *top-level await*). *Mitigación:* importación dinámica y `build.target: 'es2022'` si falla (T51).
3. **QEMU: `-display none` junto a `-vnc`, y la VGA nueva.** *Mitigación:* comprobación manual en QEMU 8.2 y 10.0 (T23) y `e2e-fase1.sh` con 15 s en WSL como regresión.
4. **QMP solo atiende un cliente a la vez.** El colector (cada 5 s) puede coincidir con una operación. *Mitigación:* el colector usa un timeout de 1 s y se salta la muestra; las operaciones conservan sus 5 s.
5. **WSL y drvfs:** `npm ci` lento en `/mnt/c`, observación de ficheros poco fiable y binarios nativos de Linux (rolldown, oxide). *Mitigación:* npm solo desde WSL y `usePolling` opcional (T20, T40).
6. **SSRF residual:** rangos olvidados o `--allow-private-downloads` activado por error. *Mitigación:* tabla de tests, desactivado por defecto y aviso `warn!` al arrancar si está activo.
7. **Peer dependencies:** `openapi-typescript` 7 pide TS 5 y SvelteKit 3 pide TS 6/7. *Mitigación:* `npx` aislado (D20). Si da problemas, tipos escritos a mano con la comprobación de deriva del JSON de T37.
8. **CSP:** los hashes cambian en cada compilación; por eso se calculan al arrancar. `style-src 'unsafe-inline'` es una concesión (xterm y Svelte insertan estilos). `connect-src 'self'` cubre `wss:` del mismo origen en navegadores actuales.
9. **Windows:** los drivers virtio se cargan a mano en el instalador. Windows 11 exige TPM 2.0 y Secure Boot (fuera, D29). No se prueba en CI.
10. **Sin DHCP:** las VMs instaladas desde ISO necesitan configurar la IP a mano en el instalador (D13). La UI muestra los datos.
11. **Proxies inversos:** si cambian `Host`, la comprobación de `Origin` falla. No se soportan en esta fase.
12. **cargo-deb:** los nombres exactos de las claves `systemd-units` deben confirmarse en su `systemd.md`. Que `RuntimeDirectory` borre `/run/nidal` al parar se evita no usándolo.
13. **TLS de reqwest en el agente:** el backend de `default-tls` no está documentado en la página consultada. *Mitigación:* `ca-certificates` como dependencia del `.deb`. Si hay dos proveedores de rustls, aplicar `CryptoProvider::install_default` (riesgo 6 de la Fase 1).
14. **Red en CI:** el e2e descarga unos 71 MB de Alpine. *Mitigación:* timeout de 300 s y `E2E_ISO_URL` para sustituir la URL.
15. **Que Alpine saque salida por la consola serie no está verificado.** Por eso el e2e comprueba el banner VNC, que no depende del invitado, y deja la consola serie para la comprobación manual.

## 6. Qué se puede probar dónde

| Entorno | Tareas |
|---|---|
| P (cualquier Linux/WSL, CI `check`) | T21, T22, T24, T26, T27, T28, T31, T33, T34, T36, T37, T41 y la parte pura de T23, T25, T29, T32 y T35 |
| H | T23 (manual), T35, ISO mínima de T32 |
| K + R | T25 (iptables), T29, T30, T32 (QMP de CD), T38, T57 |
| N (Node) | T20, T40, T42–T51 y la UI en T55 |

## 7. Decisiones (aceptadas el 2026-12-16 tal como se recomiendan)

Todas son reversibles en una fase posterior sin migraciones destructivas.

- **D11. Dónde viven las ISOs.** Recomendado: en la tabla `images` (`format='iso'`) y en `data_dir/images/` con extensión `.iso` en el nombre. Alternativa: una tabla `isos` aparte (más SQL duplicado).
- **D12. Modelo de VM desde ISO.** Recomendado: `image_id` apunta a la ISO de arranque, con dos ranuras de CD fijas añadidas con `ADD COLUMN`, disco en blanco y sin cloud-init. Así no se reconstruye la tabla `instances`, con el riesgo de cascadas que eso supone.
- **D13. DHCP.** Recomendado: **no** en la Fase 2. Las VMs desde ISO reciben su IP de IPAM y la UI la muestra para configurarla en el instalador. Alternativa para la Fase 3: dnsmasq gestionado por el agente con reservas por MAC.
- **D14. Orden de arranque.** Recomendado: disco con `bootindex=1` y CD con `bootindex=2`. Arranca el instalador mientras el disco está en blanco y el sistema instalado después, sin expulsar.
- **D15. Política de `Origin`.** Recomendado: si viene, debe coincidir con `Host` (WS siempre; peticiones mutantes con cookie). Sin `Origin`, se permite.
- **D16. Descargas a redes privadas.** Recomendado: prohibidas por defecto, con la opción `--allow-private-downloads` para homelabs con un mirror local.
- **D17. Tamaño máximo de ISO.** Recomendado: 16 GiB, configurable con `--max-iso-gb`.
- **D18. Métricas.** Recomendado: muestreo cada 5 s y 720 puntos. CPU normalizada a los vCPU asignados. RAM = `memory.current` del cgroup (memoria que la VM ocupa en el host, incluido QEMU; no la "usada" dentro del invitado). Balloon y agente invitado, fuera.
- **D19. Gráficas.** Recomendado: componente SVG propio (`polyline`), sin librería. Alternativa: uPlot si se necesitan ejes o zoom.
- **D20. Tipos TypeScript.** Recomendado: generados desde `openapi.json` con `npx openapi-typescript@7.13.0` (sin entrar en `package.json` por el conflicto con TypeScript) y comprobación de deriva en CI. Alternativa: tipos a mano.
- **D21. Versión de Node.** Recomendado: **24 LTS** (`.nvmrc`), con mantenimiento hasta abril de 2028 y más rodada. Alternativa: 26 (Active LTS desde 2026-10-28); el cambio es una línea.
- **D22. Docker `FORWARD DROP`.** Recomendado: resolverlo en el agente con reglas iptables idempotentes, solo si la política es DROP. Las políticas DROP de nftables nativo (p. ej. firewalld) quedan documentadas, no resueltas.
- **D23. CSP.** Recomendado: cabecera generada por el servidor con hashes de los scripts inline, y `style-src 'unsafe-inline'` aceptado.
- **D24. Compilar sin UI.** Recomendado: `allow_missing` + página de aviso. El `.deb` y el CI siempre incluyen la UI.
- **D25. ISO instalable y `nidal-installer`.** Recomendado: **fuera de la Fase 2**. Esta fase entrega el `.deb`, que es su requisito previo. La ISO necesita debootstrap/live-build, GRUB BIOS+UEFI y pruebas de instalación desatendida en las dos variantes, y la fase ya va cargada. Pasa a la Fase 3 o a un hito propio.
- **D26. Alcance del "clonado de discos".** Recomendado: "guardar el disco de una VM parada como imagen qcow2 plana" (`qemu-img convert`). La clonación de VMs completas y las snapshots quedan para la Fase 3.
- **D27. Concurrencia de consolas.** Recomendado: un cliente serie por VM (409 al segundo) y VNC compartido (`shared: true`).
- **D28. Paquete.** Recomendado: nombre `nidal`, versión `0.2.0`, servicio `nidal-server` habilitado y arrancado, sin `RuntimeDirectory`, y contraseña aleatoria del admin en el journal (D2 de la Fase 1). Las actualizaciones reinician el servicio, pero no las VMs.
- **D29. Windows 11.** Recomendado: sin swtpm ni Secure Boot en esta fase. Se documenta la instalación de Windows 10 / Server o el *bypass* de requisitos. TPM y Secure Boot, en la Fase 3.
- **D30. Progreso de tareas.** Recomendado: *polling* de 1–2 s. SSE solo para métricas.
- **D31. Cancelación.** Recomendado: `failed` con `error='cancelada'`, sin tocar el `CHECK` de `status`.
- **D32. Tests de navegador.** Recomendado: no en la Fase 2 (Vitest para la lógica + checklist manual). Playwright cuando la UI se estabilice.
- **D33. Descarga de qcow2 por URL.** Recomendado: **no**. Una qcow2 ajena puede declarar un *backing file* que apunte a ficheros del host (`/etc/shadow`, `json:`). Las imágenes cloud siguen con `scripts/fetch-image.sh` o se crean con "guardar como imagen".

## 8. Fuera de alcance a propósito

- ISO instalable, `nidal-installer` y repositorio apt propio. Solo hay un `.deb` como artefacto del CI (D25).
- DHCP (D13), varias redes, VLANs y creación de redes desde la UI. Las páginas de discos y redes son de solo lectura.
- Redimensionar discos, discos o NICs adicionales, snapshots y backups (Fase 3).
- swtpm, Secure Boot y requisitos de Windows 11 (D29). Enlightenments Hyper-V y `-rtc base=localtime` para Windows.
- SPICE, audio, portapapeles VNC y redimensionado automático de la resolución del invitado.
- Consola serie en la CLI (`nidal vm console`): la API WS ya existe y la CLI puede añadirla después.
- Descarga de qcow2 por URL (D33) y reanudación de subidas o descargas.
- Límite de descargas simultáneas y cuotas de disco.
- Persistencia de métricas, exportador Prometheus, balloon y `qemu-ga`.
- Tests de navegador automatizados (D32).
- Proxies inversos (`Host` distinto), HSTS, rate limiting del login, gestión de usuarios y RBAC (Fase 3).
- Internacionalización: la UI solo está en español.
- Cierre de consolas abiertas al hacer logout (solo se cortan al caducar la sesión).

---

URLs consultadas:
- https://docs.rs/axum/latest/axum/extract/ws/index.html
- https://docs.rs/axum/latest/axum/extract/ws/struct.WebSocketUpgrade.html
- https://docs.rs/axum/latest/axum/extract/ws/enum.Message.html
- https://docs.rs/axum/latest/axum/response/sse/index.html
- https://docs.rs/axum/latest/axum/extract/struct.DefaultBodyLimit.html
- https://docs.rs/rust-embed/latest/rust_embed/
- https://docs.rs/rust-embed/latest/rust_embed/derive.RustEmbed.html
- https://docs.rs/crate/rust-embed/latest/features
- https://docs.rs/reqwest/latest/reqwest/
- https://docs.rs/reqwest/latest/reqwest/struct.ClientBuilder.html
- https://docs.rs/tokio-tungstenite/latest/tokio_tungstenite/
- https://docs.rs/sqlx/latest/sqlx/macro.migrate.html
- https://crates.io/api/v1/crates/cargo-deb
- https://github.com/kornelski/cargo-deb/blob/main/README.md
- https://nodejs.org/en/about/previous-releases
- https://github.com/nodejs/release#release-schedule
- https://github.com/nvm-sh/nvm/blob/master/README.md
- https://github.com/actions/setup-node/releases
- https://svelte.dev/docs/kit/adapter-static
- https://svelte.dev/docs/kit/single-page-apps
- https://svelte.dev/docs/kit/configuration
- https://tailwindcss.com/docs/installation/framework-guides/sveltekit
- https://registry.npmjs.org/ (latest de @sveltejs/kit, svelte, @sveltejs/adapter-static, tailwindcss, vite, vitest, @xterm/xterm, @xterm/addon-fit, @novnc/novnc, openapi-typescript)
- https://github.com/novnc/noVNC/blob/master/docs/LIBRARY.md
- https://github.com/novnc/noVNC/blob/master/docs/API.md
- https://www.qemu.org/docs/master/system/invocation.html
- https://www.qemu.org/docs/master/system/vnc-security.html
- https://www.qemu.org/docs/master/interop/qemu-qmp-ref.html
- https://docs.kernel.org/admin-guide/cgroup-v2.html
- https://www.sqlite.org/lang_altertable.html
- https://github.com/virtio-win/virtio-win-pkg-scripts/blob/master/README.md
- https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64/latest-releases.yaml

Lo que no se pudo verificar en la documentación:
- Que QEMU acepte `-display none` junto a `-vnc unix:`: T23 lo comprueba a mano, con la alternativa ya prevista.
- `query-cpus-fast` y `query-stats`: no se usan; la CPU sale del cgroup.
- Los detalles de los atributos de `rust-embed`: solo consta que existe `allow_missing`, no su semántica exacta.
- El backend TLS que usa `default-tls` en reqwest 0.13.
- Las variantes del enum `Connector` y las features de rustls en tokio-tungstenite 0.30.
- Las claves exactas de `systemd-units` en cargo-deb (`unit-scripts`, `enable`, `start`).
- Las versiones de `tokio-util` y `base64`.
- La API `configure` del proxy en Vite 8.
- Si noVNC 1.7 usa *top-level await*.
- Si la ISO alpine-virt saca salida por la consola serie.
- `cache-dependency-path` en setup-node v7.
- La directiva `-- no-transaction` de sqlx: no aparece en la página consultada, y el plan la evita a propósito (solo `ADD COLUMN`).

npm no devolvió la página web de `@sveltejs/kit` (403); su versión se tomó de registry.npmjs.org.

Lo que dejé fuera y un riesgo a vigilar: no leí `config.rs` de la CLI ni `check-env.sh` línea a línea. El riesgo que más importa es el 3: la VGA y los CD-ROM nuevos en todas las VMs podrían empujar el entregable de la Fase 1 por encima de 15 s, y T23 lo vigila con `e2e-fase1.sh`.
