<p align="center">
  <img src="docs/assets/logo.svg" alt="Logo de Nidal: un nido con tres huevos" width="160">
</p>

# Nidal

Plataforma de virtualización ligera escrita en Rust para gestionar máquinas virtuales KVM en servidores Linux, desde un *homelab* de un nodo hasta un clúster pequeño. Un solo binario con interfaz web, API REST y CLI. Sin Node.js, sin servidor de base de datos y sin runtimes extra en el host.

*[Read in English](README.md) · Web: [dms2350.github.io/Nidal/es](https://dms2350.github.io/Nidal/es/)*

> **Estado: experimental (v0.30.0).** Uno o varios nodos, con interfaz web, API y CLI, instalable desde su propia ISO. Todavía no está pensado para producción.

**Pruébalo en unos 10 minutos:** descarga la ISO de la [última versión](https://github.com/dms2350/Nidal/releases/latest), arranca con ella una máquina libre o una VM con virtualización anidada, responde unas pocas preguntas y abre `https://<ip>:8443`. Detalles en [Instalar desde la ISO](#instalar-desde-la-iso).

<p align="center">
  <img src="docs/assets/screenshots/es/dashboard.jpg" alt="Panel de Nidal: barra superior, árbol con nodos, VMs, redes y almacenes, menú del centro de datos, CPU, memoria y disco del nodo y número de VMs con gráficas en vivo, y últimas tareas" width="800">
</p>
<p align="center">
  <img src="docs/assets/screenshots/es/vm-list.jpg" alt="Lista de máquinas virtuales con estado, IP, vCPU, RAM, imagen y uso de CPU" width="395">
  <img src="docs/assets/screenshots/es/vm-detail.jpg" alt="Detalle de una máquina virtual con su red, imagen, recursos y gráficas de CPU y memoria en vivo" width="395">
</p>
<p align="center">
  <img src="docs/assets/screenshots/es/console.jpg" alt="Consola gráfica en el navegador con una VM Debian, el árbol de recursos y las últimas tareas" width="800">
</p>

## Hacia dónde va Nidal

Nidal apunta a ser una plataforma de virtualización completa. Llega paso a paso, sobre una base más ligera y moderna: un solo binario en Rust, pensado desde la API y con un código pequeño que cualquiera puede leer. Cada versión añade una pieza y sale con su propia ISO de instalación, probada de punta a punta.

| | Nidal hoy | Nidal próximamente ([hoja de ruta](#hoja-de-ruta)) |
|---|---|---|
| Máquinas virtuales | KVM con interfaz web, API, CLI, consolas, recursos en caliente, instantáneas de todos los discos, varios discos y tarjetas de red por VM (se añaden, quitan y cambian de red en caliente), IP fija que se puede cambiar, modelo de CPU elegible, TPM virtual y Secure Boot, mover discos entre almacenamientos, plantillas, clones completos (también de una VM encendida) y enlazados, e importación desde VMware (OVA/VMDK) | Migración en vivo de VMs con TPM |
| Almacenamiento | Archivos qcow2, en el disco local o en NFS | LVM-thin y después más tipos |
| Red | Redes internas con NAT y DHCP (aisladas entre sí), puente a la red local, redes VLAN, cortafuegos de entrada y salida por VM y reglas para todo el centro de datos | — |
| Copias de seguridad | Copias en caliente (todos los discos en el mismo instante, con el invitado congelado si tiene Guest Agent, junto con las variables UEFI y el TPM) y programadas con retención, restaurar sobre la VM o como VM nueva, copia a imagen, almacenes NFS fuera del host | Destinos S3, copias incrementales |
| Usuarios | Usuarios y grupos con roles predefinidos o propios y privilegios finos (para todo el nodo o por VM), tokens de API y cuotas del centro de datos | Varios proyectos e inicio de sesión externo (LDAP) |
| Escala | Varios nodos desde un control, migración en frío y en vivo y alta disponibilidad de VMs con discos en NFS | Cerco por watchdog de hardware, más almacenamiento compartido (Ceph, iSCSI) |

**Con qué está hecho:** Rust (`tokio`, `axum`, `sqlx`, `rustls` con intercambio de claves poscuántico), SQLite, QEMU/KVM controlado por QMP como unidades de systemd, bridges de Linux con `nftables` y `dnsmasq`, `cloud-init`, y una interfaz web en SvelteKit + Tailwind (xterm.js, noVNC) dentro del binario.

## Instalar desde la ISO

La ISO instala un Debian 13 mínimo con Nidal listo para usar, sin necesitar red durante la instalación.

- **Requisitos:** x86_64 con VT-x/AMD-V, 2 GiB de RAM para instalar (4 GiB o más para ejecutar VMs), un disco de al menos 16 GiB. UEFI (con o sin Secure Boot) o BIOS.
- **Probada** en QEMU (UEFI con Secure Boot y BIOS) y en Hyper-V Gen2 con Secure Boot. Aún no se ha probado en hardware real ni en VirtualBox. En una VM, activa la virtualización anidada para que Nidal pueda ejecutar VMs dentro.
- **Secure Boot** usa el shim firmado de Debian. Si el firmware solo confía en la clave propia de Microsoft, activa la opción "UEFI CA de terceros" o desactiva Secure Boot.

1. Descarga `nidal-<versión>-amd64.iso` y `SHA256SUMS` de las [releases](https://github.com/dms2350/Nidal/releases) y verifícalos:
   ```bash
   sha256sum -c SHA256SUMS --ignore-missing
   gh attestation verify nidal-*-amd64.iso -R dms2350/Nidal   # opcional: prueba que la construyó el CI de este repo
   ```
2. Grábala en un USB como imagen en bruto: `sudo dd if=nidal-<versión>-amd64.iso of=/dev/sdX bs=4M conv=fsync`, o Rufus en **modo DD**, o balenaEtcher. En una VM, conéctala como CD/DVD.
3. Arranca desde ella. El instalador pide el teclado, el disco de destino, la red (DHCP o estática), el nombre del equipo, la zona horaria y una contraseña (12 caracteres o más) para `root` y para el usuario web `admin`, y una clave SSH opcional.
4. **Se borra el disco de destino entero**: lo confirmas escribiendo su nombre. No se toca nada más.
5. Al terminar, retira el USB o el DVD y reinicia. La consola muestra `https://<ip>:8443`.

El sistema instalado:
- abre solo los puertos 22 (SSH, solo con clave: el acceso con contraseña está desactivado) y 8443 (Nidal). Para abrir otro, añádelo a `tcp dport` en `/etc/nftables.conf` y ejecuta `systemctl reload nftables`;
- instala solas las actualizaciones de seguridad de Debian, pero nunca reinicia por su cuenta: un kernel nuevo necesita `reboot`;
- actualiza Nidal con el `.deb` de una release nueva (`apt install ./nidal_*.deb`); las VMs siguen funcionando.


**Probar en Hyper-V con la red `lan`:** Hyper-V descarta el tráfico con MACs que no son de la VM, así que las VMs en puente no salen hasta que activas la suplantación de MAC en la VM de Nidal (con ella apagada, en PowerShell como administrador): `Set-VMNetworkAdapter -VMName nidal-iso -MacAddressSpoofing On`. En VirtualBox, pon el adaptador en modo puente con *Modo promiscuo: permitir todo*.

**Instalación desatendida:** crea un volumen pequeño (USB o segundo CD) con la etiqueta `NIDAL-AUTO` que contenga `nidal-answers.toml`, y arranca la ISO con él conectado. El instalador cuenta 10 s (Esc cancela) e instala sin preguntas. Si el fichero no es válido, no borra nada y abre el instalador normal mostrando el error.

```toml
disk = "/dev/disk/by-id/nvme-EJEMPLO"   # disco entero que se borra
wipe = true                             # obligatorio
hostname = "nidal1.lan"
timezone = "Europe/Madrid"
keyboard = "es"
password = "al-menos-12-caracteres"
ssh_authorized_keys = ["ssh-ed25519 AAAA... tu@portatil"]
after = "reboot"                        # o "poweroff"

[network]
interface = "auto"
mode = "dhcp"            # o "static" con address = "192.168.1.10/24", gateway y dns = ["192.168.1.1"]
```

## Instalar en un Debian 13 / Ubuntu 24.04 existente

Descarga el último `nidal_*_amd64.deb` de las [releases](https://github.com/dms2350/Nidal/releases) o de los artefactos del CI y:

```bash
sudo apt install ./nidal_0.30.0-1_amd64.deb      # trae QEMU, OVMF, xorriso, nftables...
sudo journalctl -u nidal-server | grep -i contraseña   # contraseña inicial de admin (se muestra una vez)
```

Abre `https://<ip-del-servidor>:8443` y entra como `admin`. El certificado lo firma una CA local, así que el navegador avisa una vez: acepta la excepción o importa `/var/lib/nidal/tls/ca.pem`. El certificado ya cubre el nombre del host y sus IPv4 globales; para más nombres usa `NIDAL_TLS_SAN=` en `/etc/default/nidal` y reinicia el servicio.

CLI, como usuario normal (`ca.pem` es legible por todos; el resto de `/var/lib/nidal` no):

```bash
nidal login --server https://localhost:8443 --ca-cert /var/lib/nidal/tls/ca.pem
nidal vm create --image debian-13 --cpu 2 --ram 2048 --name web
nidal vm list
```

Imágenes cloud: `sudo bash scripts/fetch-image.sh /var/lib/nidal` descarga y verifica Debian 13. También puedes subir una ISO desde la interfaz web e instalar desde ella.

- Configuración: `/etc/default/nidal` (dirección de escucha, DNS de las VMs, nombres TLS, contraseña inicial).
- `apt remove nidal` para el servicio; las VMs y `/var/lib/nidal` se conservan. Actualizar el paquete no reinicia las VMs en marcha, y la base de datos se copia a `/var/lib/nidal/backups/` antes de cualquier migración.

## Qué hace

- Crea, arranca, apaga, pausa y borra VMs con **QEMU/KVM**. Cada VM es una unidad de systemd y **sobrevive a reinicios del servidor de Nidal**.
- **Interfaz web** embebida en el binario: panel con gráficas en vivo (CPU, memoria, disco y red, última hora), lista y detalle de VMs, asistente de creación, imágenes e ISOs, historial de tareas, discos y redes.
- **Consolas en el navegador**: serie (xterm.js) y gráfica (noVNC), por la API autenticada (el puerto VNC nunca se expone).
- **Imágenes cloud** (qcow2 copy-on-write + cloud-init: usuario, claves SSH, hostname, IP fija) o **instalación desde ISO** con disco vacío, CD-ROM cambiables en caliente y un segundo CD opcional.
- **ISOs**: subida desde el navegador con progreso, o descarga por URL como tarea en segundo plano, con SHA-256 opcional y protección SSRF.
- Guardar el disco de una VM parada como imagen reutilizable.
- **Red** con dos modos que puedes mezclar:
  - `default`: red interna 10.77.0.0/24 con NAT. Nidal da a cada VM su IP por DHCP (siempre la misma, reservada por MAC), así que una VM instalada desde ISO no necesita configurar nada; el `FORWARD DROP` de Docker se detecta y se resuelve solo.
  - `lan` (puente): la VM sale a tu red física como un equipo más y toma la IP del router. Aparece sola si el host tiene un bridge `br0` (la ISO lo crea al instalar). En un Debian instalado a mano, crea `br0` con la interfaz física dentro y reinicia `nidal-server`; otro nombre se configura con `NIDAL_LAN_BRIDGE`. Al crear la VM puedes darle una IP fija (`--ip 192.168.1.50/24 --gateway 192.168.1.1`), que luego se cambia o se quita en la pestaña Hardware: las imágenes cloud la reciben por cloud-init y, con una ISO, el panel muestra qué poner en el instalador. Sin ella, el panel muestra la IP que la VM usa en la red (la aprende de su tráfico ARP) y su MAC, para reservarla en el router.
- **Recursos en caliente**: con la VM encendida puedes añadir vCPU, RAM (en bloques de 128 MiB) y tamaño a sus discos, conectar o quitar discos de datos (bus virtio) y tarjetas de red, y pasar una tarjeta a otra red, sin reiniciarla; el sistema invitado activa la CPU y la RAM nuevas (Windows y la mayoría de Linux actuales lo hacen solos). Reducir CPU o RAM con ella encendida queda como cambio pendiente y se aplica en el próximo arranque. Las VMs arrancadas con una versión anterior a la 0.2.5 necesitan un apagado y encendido una vez.
- Página **Acerca de** con la versión instalada; si hay una más nueva en GitHub se marca en rojo y se instala con un botón (el `.deb` se comprueba contra el `SHA256SUMS` de la release; el detalle en `journalctl -u nidal-upgrade`). `NIDAL_UPDATE_CHECK=false` desactiva la consulta.
- **Avisos**: con `NIDAL_NOTIFY_WEBHOOK` definido, cada tarea fallida (descarga, importación, copia de seguridad...) se envía como POST JSON a esa URL; su campo `text` sirve tal cual para webhooks de chat como Slack o Mattermost.
- API REST con OpenAPI (`/api/openapi.json`), solo HTTPS, cookie de sesión o tokens de API revocables; se comprueba `Origin` con la cookie.
- **Usuarios y permisos**: roles con privilegios finos (VM.PowerMgmt, VM.Console, VM.Config…) para todo el nodo o para una VM; cada usuario ve solo lo suyo.
- TLS poscuántico: se prefiere el intercambio de claves híbrido X25519 + ML-KEM-768 (con respaldo clásico para clientes antiguos), lo que protege el tráfico grabado frente a un descifrado cuántico futuro.
- Reconciliación al arrancar y cada 30 s entre la base de datos y lo que corre de verdad en el host.

### Invitados Windows

Crea la VM desde la ISO de Windows y adjunta `virtio-win*.iso` como segundo CD (el asistente la sugiere). En la instalación elige *Load driver* y `viostor` del CD de virtio-win para ver el disco; instala `NetKVM` (red) después. La red se configura sola por DHCP; NetKVM es necesario para que Windows vea la tarjeta.

## Compilar desde el código

```bash
sudo apt install -y qemu-system-x86 qemu-utils ovmf swtpm xorriso nftables build-essential git curl netcat-openbsd jq
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh        # Rust estable (edición 2024)
git clone https://github.com/dms2350/Nidal.git && cd Nidal
bash scripts/build-deb.sh                  # compila la UI y el .deb (target/debian/)
# o, sin empaquetar:
(cd web && npm ci && npm run build) && cargo build --release
sudo NIDAL_ADMIN_PASSWORD='cambia-esto' ./target/release/nidal-server --data-dir /var/lib/nidal
```

**Node.js 24 solo hace falta para compilar la UI** (`web/`); los ficheros estáticos resultantes quedan embebidos en `nidal-server`. `sudo bash scripts/check-env.sh /var/lib/nidal` comprueba el host. Requisitos: Linux x86_64 con KVM y systemd; `nidal-server` corre como root. Probado en Debian 13 y en WSL2 con Ubuntu 24.04.

En WSL deja `target/` y `node_modules` en el sistema de ficheros de Linux (ext4): `npm ci` falla con `EPERM` en `/mnt/c`. Node con nvm: `curl -o- https://raw.githubusercontent.com/nvm-sh/nvm/v0.42.0/install.sh | bash && nvm install 24`.

## Desarrollo

```bash
cargo fmt --all --check
SQLX_OFFLINE=true cargo clippy --workspace --all-targets -- -D warnings
SQLX_OFFLINE=true cargo test --workspace
(cd web && npm run check && npm test && npm run build)
```

- Las consultas SQL se comprueban en compilación con sqlx; si cambias alguna, `cargo sqlx prepare --workspace -- --all-targets` y sube `.sqlx/`.
- Los tipos de la API para la UI se generan de `web/src/lib/api/openapi.json` (`npm run gen:api`); el CI falla si se desincronizan.
- Los tests con root y KVM están marcados `#[ignore]`. Los e2e arrancan un servidor y VMs reales: `sudo -E MAX_SECS=15 bash tests/e2e-fase1.sh` y `sudo -E bash tests/e2e-fase2.sh`.

Arquitectura y hoja de ruta: [docs/nidal_arquitectura_y_roadmap.md](docs/nidal_arquitectura_y_roadmap.md). Planes: [fase 1](docs/fase1-plan.md), [fase 2](docs/fase2-plan.md).

## Hoja de ruta

- **Fase 1**: MVP de un nodo, API y CLI. Hecha.
- **Fase 2**: interfaz web, consolas en el navegador, métricas en vivo, instalación desde ISO y `.deb`. Hecha.
- **ISO instalable** (v0.2.1): instalador sin red, UEFI con Secure Boot y BIOS, modo desatendido. Hecha; plan en [docs/iso-plan.md](docs/iso-plan.md). La ISO se construye con `scripts/build-iso.sh` (Docker) y se prueba de punta a punta con `tests/iso-install.sh`.
- **v0.2.2**: editar vCPU, RAM y disco (solo crece) de una VM parada, progreso de la subida de ISO visible desde cualquier página y memoria de la VM sin la caché de ficheros.
- **v0.2.3**: instalador más claro: cursor visible en el campo activo, el cursor salta al campo con error, ayuda de teclas en dos líneas y DNS relleno con la puerta de enlace si el DHCP no da ninguno.
- **v0.2.4**: la consola del sistema instalado usa el teclado elegido en el instalador (siempre cargaba el US y las contraseñas con símbolos o ñ fallaban en la consola).
- **v0.2.5**: DHCP en la red interna (las VMs de ISO ya no necesitan configurar la red a mano), modo puente con la red `lan` sobre `br0` (el instalador lo crea), vCPU, RAM y disco ampliables con la VM encendida, página Acerca de con aviso de versión nueva, y arreglos: carga del módulo `tun` al arrancar, menú de acciones de la tabla de VMs y tasas en B/s redondeadas.
- **v0.2.6**: la red `lan` muestra la MAC de cada VM y la IP que usa en la red (aprendida de su tráfico ARP), y una VM en `lan` puede recibir una IP fija al crearla (cloud-init en imágenes cloud; con una ISO el panel dice qué poner en el instalador). El README gana capturas.
- **v0.2.7**: actualizar Nidal desde el panel: la página Acerca de tiene un botón *Actualizar* que descarga el `.deb` de la release, lo comprueba contra `SHA256SUMS` y lo instala con apt (las VMs siguen encendidas). Las versiones nuevas se comprueban cada hora en vez de cada 6.
- **v0.2.8**: ficha de la VM más completa y menú lateral (con hamburguesa en móvil): tiempo encendida, IPs que informa el invitado con el QEMU Guest Agent, notas y etiquetas, encendido al arrancar el host con orden de arranque e historial de acciones por VM (quién, cuándo, resultado).
- **v0.3.0**: instantáneas (con la VM encendida o apagada; volver, con ella apagada) e importación desde VMware y otros hipervisores: subes un disco OVA, VMDK, VHDX, VHD, qcow2 o raw y queda como imagen (se rechazan los discos que apuntan a otros ficheros del host). Las VMs pueden usar disco SATA y tarjeta Intel e1000 para sistemas sin drivers virtio, y las imágenes de disco sin claves SSH arrancan sin cloud-init.
- **v0.3.1**: copias de seguridad. Copias completas y comprimidas del disco de cada VM en `/var/lib/nidal/backups`, hechas sin pararla (`blockdev-backup` de QEMU). A mano o con tareas programadas (días de la semana, hora del servidor, todas las VMs o las elegidas, guardando las N últimas). Restaurar sobre la VM (apagada) o convertir una copia en imagen para levantar otra VM, aunque la original se haya borrado. Nueva página Copias y una sección en cada VM.
- **v0.3.2**: cortafuegos de entrada por VM. Reglas en orden (permitir o bloquear; TCP, UDP, ping o todo; puerto o rango; red de origen IPv4) y, si está activo, se descarta lo demás; las respuestas a lo que abre la VM siempre vuelven. Se aplica con nftables en el bridge (tabla `bridge nidal_fw`), así que vale igual en la red NAT y en el puente a la LAN, y está puesto antes de que arranquen las VMs al encender el host.
- **v0.3.3**: varias tarjetas de red y discos por VM. Hasta 7 tarjetas además de la principal, cada una con su red (NAT o LAN) y modelo (virtio o e1000); en la red NAT reciben IP reservada en el DHCP, el cortafuegos las cubre todas y las métricas suman su tráfico. Hasta 3 discos de datos vacíos además del disco del sistema, en el mismo bus (virtio o SATA); son independientes y no entran en instantáneas ni copias. Ambos se añaden y quitan con la VM apagada.
- **v0.3.4**: usuarios y permisos por roles. Privilegios finos (VM.PowerMgmt, VM.Console, VM.Config, VM.Snapshot, VM.Backup, Datastore.Allocate, Sys.Audit y más) agrupados en roles fijos (Administrator, VMAdmin, VMUser, Auditor y DatastoreAdmin), que se asignan para todo el nodo o para una sola VM. Cada usuario solo ve las VMs sobre las que tiene permisos, y el menú y los botones siguen sus privilegios. Nueva página Usuarios (alta, borrar, cambiar contraseña y asignar roles) y Mi cuenta para cambiar la propia contraseña; los usuarios que ya había siguen siendo administradores. También tarjetas de red Intel e1000e y VMware vmxnet3 (el driver que ya traen las VMs importadas de ESXi).
- **v0.3.5**: discos y VMs más seguros. Todos los discos pasan TRIM/discard (lo que libera el invitado vuelve al host) y cada disco virtio tiene su propio hilo de E/S. Una VM puede protegerse contra el borrado (no se puede borrar ni quitarle discos de datos hasta desmarcar la casilla). Reducir CPU o RAM con la VM encendida queda como cambio pendiente y se aplica en el próximo arranque, y la ficha lo muestra. La copia en caliente bloquea la VM para que nada la toque a medias. Las tareas fallidas (descargas, importaciones, copias) pueden avisarse a un webhook con `NIDAL_NOTIFY_WEBHOOK`.
- **v0.4.0**: multinodo. Un control gestiona varios hosts: en cada host extra, `nidal node join` con un token de un solo uso de la página Nodos y luego `nidal-server --agent-only`; el control le habla por HTTPS con certificados mutuos firmados por su propia CA. Al crear una VM se elige el nodo o Nidal escoge el de más memoria libre que tenga la imagen. Las imágenes se pueden copiar a otro nodo, una VM apagada se migra en frío a otro nodo (web, CLI o API), cada nodo lleva su red, DHCP y cortafuegos, y un nodo que se reinicia enciende solo sus VMs con inicio automático. Aún sin almacenamiento compartido ni migración en vivo.
- **v0.4.1**: navegación en árbol en la web. El menú lateral muestra un árbol de recursos (centro de datos, nodos y sus VMs con un punto de estado) y un botón «Crear VM»; cada nodo tiene su página con CPU, memoria, disco, VMs e imágenes; la página de la VM se reparte en pestañas (Resumen, Consola, Hardware, Opciones, Cortafuegos, Instantáneas, Copias, Historial, Migrar) con enlaces que se pueden compartir; un panel inferior muestra las últimas tareas en todas las páginas. Nueva página Buscar (nodos y VMs en una tabla filtrable) y Notas del centro de datos guardadas en el servidor.
- **v0.4.2**: la interfaz web habla inglés y español. Sigue el idioma del navegador (inglés salvo que el navegador esté en español) y un selector en el menú lateral y en la pantalla de entrada lo cambia y recuerda la elección; los números y las fechas también siguen el idioma. Un botón de sol y luna alterna el modo claro y el oscuro en todas las páginas, también en la de entrada; sin elección, sigue al sistema. Los mensajes de error que vienen del servidor siguen en español.
- **v0.5.0**: copias fuera del host. Un recurso NFS se añade como almacén de copias (página Copias o `POST /api/backup-stores`) y cada nodo lo monta solo en `/var/lib/nidal/backup-stores/<nombre>`; las copias a mano y las programadas pueden ir ahí en vez de a la carpeta local del nodo, así sobreviven a la pérdida del host, y una copia en un almacén compartido se convierte en imagen en cualquier nodo para levantar la VM en otro sitio. Nidal nunca escribe en un almacén sin montar, un NAS que no responde no frena lo demás y el paquete pasa a depender de `nfs-common`.
- **v0.5.1**: cada copia recuerda el nodo que la hizo. Borrar una copia del almacén local, convertirla en imagen o restaurarla va ahora a ese nodo, aunque la VM se haya movido después; si se pide otro nodo se rechaza con un mensaje claro en vez de buscar el fichero donde no está.
- **v0.6.0**: cortafuegos del centro de datos. Una página Cortafuegos nueva (o `PUT /api/firewall`) guarda reglas de entrada para todas las VMs a la vez, como «SSH solo desde la red de administración»; van delante de las reglas de cada VM que tiene su cortafuegos activado, así que mandan, y nunca encienden el cortafuegos de una VM que lo tiene apagado. Los cambios se aplican en el acto en todos los nodos. El editor de reglas es el mismo que el de la página de la VM.
- **v0.7.0**: cuotas del centro de datos. Una página Cuotas nueva (o `PUT /api/quota`) pone un tope a las vCPU, la RAM y el disco que se pueden asignar entre todas las VMs, encendidas o no, y muestra lo asignado junto a cada límite. Crear una VM, darle más CPU, RAM o disco o añadirle un disco de datos se rechaza con un mensaje claro si se pasaría; bajar recursos o borrar siempre se puede, aunque se esté por encima.
- **v0.8.0**: discos de VM en almacenamiento compartido y migración en vivo. Al crear una VM se pueden poner sus discos en un almacén NFS (los mismos de las copias) en vez de en la carpeta local del nodo. Esa VM pasa a otro nodo sin copiar sus discos: apagada, con migración en frío; encendida, con migración en vivo desde su pestaña Migrar (o `POST /api/instances/{id}/migrate` con `"online": true`), en la que solo viaja la memoria y el invitado sigue funcionando. La migración en vivo exige el mismo modelo de CPU en ambos nodos, porque las VMs usan la CPU del host. No se puede quitar un almacén que guarde discos de VMs.
- **v0.9.0**: alta disponibilidad básica. Una VM con los discos en un almacén NFS se puede marcar como HA en sus ajustes (con ella apagada). El plano de control llama a cada nodo remoto cada 10 segundos; si uno deja de responder 2 minutos, sus VMs HA que debían estar encendidas se encienden en el nodo en línea con menos VMs, y el historial y la lista de tareas lo cuentan. Para que la misma VM nunca corra dos veces, un nodo que no sabe nada del plano de control durante un minuto apaga él solo sus VMs HA; cuando vuelve, el control le pide que suelte las VMs que ya corren en otro. Las VMs del propio nodo del plano de control no quedan protegidas, porque solo hay un plano de control. La página de Nodos muestra si cada nodo está en línea.
- **v0.10.0**: modelo de CPU por VM. Al crear una VM, o después en sus ajustes con ella apagada, se elige su modelo de CPU: `host` (por defecto) pasa la CPU del nodo tal cual y es lo más rápido; `qemu64`, `Nehalem`, `Haswell-noTSX` o `EPYC` muestran al invitado una CPU genérica, así la VM se puede migrar en vivo entre nodos con CPUs distintas (el nodo debe ser al menos de esa generación). En la API es `cpu`, al crear o en `PATCH /api/instances/{id}`.
- **v0.11.1**: menú nuevo en dos columnas. Una barra superior lleva buscar, «Crear VM», el usuario, el idioma, el modo claro/oscuro y salir. La primera columna es solo el árbol de recursos, a toda la altura: centro de datos, nodos, sus VMs con un punto de estado y las redes y almacenes de cada nodo. La segunda es el menú de lo elegido en el árbol, con iconos: el centro de datos (resumen, VMs, notas, tareas, nodos, permisos, cortafuegos, redes, almacenamiento), un nodo (resumen y sus VMs, imágenes, discos, redes y tareas) o una VM (sus pestañas: resumen, consola, hardware, opciones, cortafuegos, instantáneas, copias, historial, migrar). En el móvil las dos columnas van detrás del botón de menú. Capturas nuevas.
- **v0.12.0**: plantillas y clonado. En la pestaña Opciones de una VM apagada, «Plantilla» la marca como plantilla: pierde el autoarranque y no se puede encender (o `PATCH /api/instances/{id}` con `{"template": true}`; no con HA). «Clonar», en la misma pestaña, crea una copia completa de cualquier VM apagada, plantilla o no, en el mismo nodo y almacén, con un nombre nuevo (o `POST /api/instances/{id}/clone` con `{"name": ...}`): misma CPU, RAM, modelo de CPU, firmware, buses, reglas de cortafuegos, discos copiados y tarjetas de red con MAC nuevas (e IP nueva en la red interna; una tarjeta en puente pide DHCP). Cloud-init recibe un seed nuevo para que el invitado tome otra identidad. Las instantáneas no se copian. Las plantillas llevan su propio icono en el árbol.
- **v0.12.1**: clones más ligeros y con identidad propia. Un clon sigue apoyado en la misma imagen base que su origen en vez de llevar una copia entera de ella, así que ocupa solo lo que escribió la VM origen (unos 26 MB en lugar de 970 MB con un Debian 13 recién creado) y está listo en menos de un segundo en vez de en 12. Corregido: un clon, o una VM creada desde una imagen guardada de otra VM, conservaba el `machine-id` de la original; dos de esas VMs en la red `lan` podían pedir la misma IP por DHCP. Ahora las VMs nuevas con cloud-init lo renuevan en su primer arranque si el disco viene de otra VM, y se identifican ante el DHCP por su MAC. Los clones hechos con la v0.12.0 siguen con el `machine-id` repetido: vuelve a clonarlos, o ejecuta dentro `sudo rm /etc/machine-id && sudo systemd-machine-id-setup` y reinicia.
- **v0.12.2**: clonar en otro nodo. Una VM apagada con los discos en un almacén NFS se puede clonar directamente en otro nodo: «Clonar», en la pestaña Opciones, deja elegir el nodo de destino (o `node` en `POST /api/instances/{id}/clone`). Así, una sola plantilla en el NAS sirve para repartir VMs por todos los nodos sin crearlas primero en el suyo y migrarlas después. El nodo elegido debe tener la imagen base de la VM y sus CD. Con los discos en la carpeta local del nodo, el clon sigue naciendo en el mismo nodo.
- **v0.13.0**: clones enlazados. Al clonar una plantilla, «Clon enlazado» (o `"linked": true` en `POST /api/instances/{id}/clone`) crea la VM nueva casi al instante: sus discos nacen vacíos y leen de los de la plantilla, así que solo ocupa lo que escriba. Funciona en la carpeta local del nodo y en un almacén NFS, donde el clon puede nacer en otro nodo. Mientras tenga clones enlazados, una plantilla no se puede borrar, desmarcar, agrandar ni restaurar, ni mover sus discos. Mover un clon a otro almacén, o migrarlo con discos locales, lo convierte en una VM independiente.
- **v0.14.0**: roles propios. En Usuarios, «Nuevo rol» combina los privilegios que elijas (por ejemplo, solo ver y abrir la consola, o solo instantáneas y copias) y el rol se asigna como los predefinidos, para todo el nodo o para una VM (o `POST /api/roles` con `{"role": ..., "privileges": [...]}`). Al editarlo, el cambio vale enseguida para quien ya lo tenga. Un rol asignado no se puede borrar hasta quitárselo a sus usuarios. Gestionar usuarios (`User.Modify`) sigue siendo exclusivo de Administrator, porque quien puede hacerlo puede darse cualquier rol.
- **v0.15.0**: grupos de usuarios. En Usuarios, «Nuevo grupo» reúne a varias personas y les da los mismos roles de una vez, para todo el nodo o para una VM (o `POST /api/groups`, con `PUT /api/groups/{id}/members/{user}` y `POST /api/groups/{id}/grants`). Cada miembro suma los roles del grupo a los suyos, y los pierde en cuanto sale de él o se borra el grupo. Administrator no se puede dar a un grupo: se asigna a cada persona, para que siempre quede al menos un administrador.
- **v0.16.0**: clonar una VM encendida. «Clonar», en la pestaña Opciones, ya no pide apagar la VM (ni `POST /api/instances/{id}/clone`): sigue en marcha mientras QEMU copia todos sus discos tal como estaban en un mismo instante. La copia ocupa solo lo que la VM escribió sobre su imagen base, nace apagada con MAC nuevas y, con los discos en un almacén NFS, puede ir a otro nodo. Sus discos quedan como tras un corte de luz, igual que las copias en caliente: con una base de datos con mucho uso, para ese servicio mientras se clona o apaga antes la VM. Si la VM se apaga a medias, el clon se descarta y la origen no se toca. Con varios nodos, actualiza también el nodo donde está la VM.
- **v0.17.0**: copias coherentes de VMs encendidas. Si el invitado tiene instalado `qemu-guest-agent`, Nidal congela sus sistemas de ficheros justo mientras fija el instante de una copia de seguridad, una instantánea o un clon, y los descongela enseguida: lo que el sistema tenía pendiente de escribir también queda guardado. No hay nada que activar; sin el agente todo sigue como antes, como tras un corte de luz, y el registro de la tarea de copia o clonado dice cuál de los dos casos fue. Una base de datos puede guardar cosas en su propia memoria: para incluirlas, usa los scripts `fsfreeze-hook` del agente dentro del invitado. Con varios nodos, actualiza también el nodo donde está la VM.
- **v0.18.0**: copias e instantáneas de la VM entera. Hasta ahora solo guardaban el disco del sistema; desde esta versión incluyen también los de datos, todos en el mismo instante si la VM está encendida. No hay nada que activar. Cada disco de la copia es un fichero (`<copia>.qcow2` y `<copia>.diskN.qcow2`). Restaurar devuelve todos los discos que lleva la copia, también uno que se hubiera quitado después, y no toca los que no estén en ella: las copias e instantáneas anteriores siguen valiendo para el disco del sistema y dejan los de datos como están. «A imagen» pregunta qué disco usar (o `"disk": N` en `POST /api/backups/{id}/image`), así que se pueden rescatar los datos de una VM borrada. Una VM con instantáneas ya no deja quitar un disco de datos: hay que borrarlas antes. Las copias ocuparán más en las VMs con discos de datos: revisa el espacio y cuántas guardas. Corregido: copiar una VM con un nombre de más de 35 caracteres fallaba. Con varios nodos, actualízalos todos: uno con una versión anterior rechaza las copias, restauraciones e instantáneas hasta que se actualice.
- **v0.19.0**: agrandar los discos de datos. Hasta ahora solo crecía el disco del sistema; en la pestaña Hardware, cada disco de datos tiene ahora «Agrandar disco» (o `PATCH /api/instances/{id}/disks/{slot}` con `{"size_gb": N}`), con la VM encendida o apagada. Un disco solo puede crecer, y después hay que ampliar la partición desde el sistema invitado. Como con el del sistema, no se puede mientras la VM tenga instantáneas o sea una plantilla con clones enlazados, y lo que crece cuenta para la cuota. Con varios nodos, actualízalos todos: uno con una versión anterior rechaza agrandar los discos de datos.
- **v0.20.0**: añadir y quitar discos de datos con la VM encendida. En la pestaña Hardware (o con `POST` y `DELETE` en `/api/instances/{id}/disks`), un disco nuevo aparece en el sistema invitado sin reiniciar. Para quitar uno, desmóntalo antes en el invitado: Nidal le pide que lo suelte y solo entonces borra el fichero; si no responde en 20 segundos, no se borra nada. Hace falta el bus virtio (con SATA hay que apagar la VM), y una VM que ya estaba encendida al actualizar necesita un apagado y encendido una vez. Los discos añadidos con versiones anteriores siguen donde estaban, para no cambiar los nombres de las tarjetas de red del invitado, y se quitan con la VM apagada. Con varios nodos, actualízalos todos: uno con una versión anterior rechaza los cambios en caliente, y una VM encendida con esta versión no se puede migrar en vivo a él.
- **v0.21.0**: añadir y quitar tarjetas de red con la VM encendida. En la pestaña Hardware (o con `POST` y `DELETE` en `/api/instances/{id}/nics`), una tarjeta nueva de cualquier modelo aparece en el sistema invitado sin reiniciar, con su IP ya reservada en el DHCP si es de la red NAT; si el invitado no la configura solo, actívala allí. Al quitar una, Nidal pide al invitado que la suelte; si no responde en 20 segundos, la tarjeta se queda. Conserva su nombre en el invitado al reiniciar. La tarjeta principal no se quita, y una VM que ya estaba encendida al actualizar necesita un apagado y encendido una vez. Las tarjetas añadidas con versiones anteriores siguen donde estaban, para no cambiarles el nombre, y se quitan con la VM apagada. Con varios nodos, actualízalos todos: uno con una versión anterior rechaza los cambios en caliente, y una VM encendida con esta versión no se puede migrar en vivo a él, ni una encendida con la anterior a uno ya actualizado.
- **v0.22.0**: cambiar la red de una tarjeta, también la principal, con la VM encendida o apagada. En la pestaña Hardware, elige la red en la propia tarjeta (o `PATCH /api/instances/{id}/nics/{slot}` con `{"network": "lan"}`). La tarjeta conserva su MAC y su nombre en el invitado y cambia de IP: en la red NAT Nidal le reserva una nueva y en `lan` la da el router (una IP fija elegida al crear la VM se pierde). El invitado ve el cable desconectado un par de segundos; si usa DHCP, toma la IP nueva solo. Las imágenes cloud llevan la IP de la tarjeta principal en su disco cloud-init, que Nidal actualiza: reinicia la VM para aplicarla (dos veces si se creó con una versión anterior). En los demás casos con IP fija, cámbiala dentro de la VM. En las VMs cloud nuevas, cloud-init vuelve a escribir su configuración de red en cada arranque: si la cambias a mano, usa otro fichero, no `50-cloud-init.yaml`. Con varios nodos, actualízalos todos: uno con una versión anterior rechaza el cambio de red.
- **v0.23.0**: poner, cambiar o quitar la IP fija de una VM en `lan` después de crearla, encendida o apagada. En la pestaña Hardware, escribe la IP y la puerta de enlace, o déjalas vacías para volver a DHCP (o `PATCH /api/instances/{id}/nics/0` con `{"network": "lan", "ip": "192.168.1.50/24", "gateway": "192.168.1.1"}`). Una imagen cloud la aplica al reiniciar la VM (al segundo reinicio si se creó antes de la v0.22). En una VM instalada desde ISO, Nidal solo la apunta: cámbiala también dentro. Un disco importado sin claves SSH no tiene quien la aplique, y se rechaza. Es solo para la tarjeta principal. En la API, repetir `{"network": "lan"}` sin `ip` quita la IP fija; antes no hacía nada.
- **v0.24.0**: TPM 2.0 virtual por VM. Márcalo al crear la VM o, con ella apagada, en la pestaña Opciones (o `"tpm": true` en `POST /api/instances` y `PATCH /api/instances/{id}`). Lo piden sistemas como Windows 11, que además comprueba Secure Boot, que Nidal aún no ofrece; también sirve para cifrar el disco. Las claves viven en la carpeta de la VM: la acompañan al clonarla, al migrarla apagada, al mover sus discos y con la alta disponibilidad. No entran en las instantáneas ni en las copias de seguridad: restaurar una copia en la misma VM conserva sus claves, pero una VM nueva creada desde una copia no las tiene, así que guarda aparte la clave de recuperación del cifrado. Quitar el TPM no borra las claves, salvo que migres la VM con disco local mientras está quitado. Una VM con TPM no se migra en vivo. El paquete depende ahora de `swtpm`. Con varios nodos, actualízalos todos: uno con una versión anterior arranca la VM sin TPM.
- **v0.25.0**: Secure Boot en las VMs. Márcalo al crear una VM con firmware UEFI o, con ella apagada, en la pestaña Opciones (o `"secure_boot": true` en `POST /api/instances`, junto a `"firmware": "uefi"`, y en `PATCH /api/instances/{id}`). La VM solo arranca entonces sistemas firmados con las claves de Microsoft, entre ellos Windows y las distribuciones de Linux más usadas. Con el TPM de la v0.24 cubre los dos requisitos de Windows 11 que faltaban; la instalación de Windows 11 aún no se ha probado. Una VM con BIOS no puede usarlo, y el firmware se sigue eligiendo al crear la VM. Cada modo guarda sus propias variables UEFI, así que ponerlo o quitarlo no pierde nada: acompañan a la VM al clonarla, migrarla o cambiarla de almacén, pero no entran en las instantáneas ni en las copias de seguridad. Con varios nodos, actualízalos todos: uno con una versión anterior arranca la VM sin Secure Boot. La ficha de la VM vuelve a mostrar el firmware, que la v0.24 había quitado por error.
- **v0.26.0**: las copias de seguridad llevan las variables UEFI y el TPM. Hasta ahora solo guardaban los discos: si la VM perdía las claves de su TPM, un disco cifrado con ellas no se podía abrir sin su clave de recuperación. No hay que activar nada: cada copia nueva, a mano o programada, las guarda también junto a sus discos, y restaurarla las devuelve. Las copias anteriores siguen sirviendo: la VM se queda con las variables y el TPM que tenga, y el registro de la tarea lo dice. Restaurar no cambia los ajustes de la VM: si quitaste el TPM o Secure Boot después de la copia, siguen quitados. Las claves del TPM están ahora en el almacén de copias: quien pueda leer esa carpeta o ese recurso NFS puede leerlas. Las instantáneas siguen sin llevarlas y «A imagen» sigue tomando un solo disco, así que una VM nueva creada desde una copia no tiene las claves. Con varios nodos, actualízalos todos: uno con una versión anterior solo guarda y restaura los discos.
- **v0.27.0**: restaurar una copia como VM nueva. En Copias, «Como VM nueva» (o `POST /api/backups/{id}/instance` con `{"name": ...}`) crea en un paso otra VM con todos los discos de la copia, sus variables UEFI, su TPM y la configuración que tenía entonces: CPU, RAM, firmware, tarjetas de red, cortafuegos, notas. Sirve aunque la original se haya borrado, y para probar una copia sin tocarla. La VM nueva nace apagada y con MAC e IP nuevas; en la red `lan` pide su IP por DHCP, así que una IP fija hay que volver a ponerla en Hardware. Una copia en un almacén NFS se puede restaurar en cualquier nodo, y sus discos pueden ir a la carpeta local del nodo o a un almacén. El nodo tiene que tener la imagen de la que salió la VM; si falta, el mensaje dice cuál. Las copias anteriores no guardan la configuración: se usa la de la VM original si sigue existiendo y, si no, queda «A imagen». Con varios nodos, actualízalos todos.
- **v0.28.0**: reglas de salida en el cortafuegos. Cada regla, en una VM o en el centro de datos, tiene ahora un sentido: entrada (como hasta ahora) o salida, con su red de destino (`"direction": "out"` y `"dest"` en la API). Sirve para cerrar un puerto, por ejemplo el correo saliente, o para dejar que una VM hable solo con lo que indiques: permite eso y termina con una regla de salida que bloquee todo. Sin reglas de salida la VM sale a todo, como antes, y las reglas ya guardadas no cambian. Siempre pasan las respuestas a conexiones que entraron, ARP, DHCP y el descubrimiento de vecinos IPv6; el DNS no, así que en una lista cerrada permite también el puerto 53. Las reglas de salida solo actúan con el cortafuegos de la VM activado, y las redes de destino son IPv4. Que una VM pueda salir no abre la entrada de otra: cada una aplica la suya. Con varios nodos, actualízalos todos antes de usarlas: un nodo anterior las rechaza con un error.
- **v0.29.0**: redes VLAN. En la página Redes (o con `POST /api/networks` y `{"name": "dmz", "vlan": 100}`) se crea una red para una VLAN de tu red física, y sus VMs salen a ella con la IP de su router o una fija, como en `lan`. Se elige al crear la VM o al añadir o cambiar una tarjeta, también con la VM encendida, y el cortafuegos funciona igual. Va por el mismo puente que `lan` (`br0`): el puerto del switch de cada nodo tiene que llevar esa VLAN etiquetada. Nidal prepara la VLAN en cada nodo al arrancar en él una VM que la usa, sin tocar `br0`; el host no toma IP en ella, así que el panel no se abre desde ahí. La red `lan` sigue llevando el cable tal cual, también las tramas etiquetadas: para aislar una VM, ponla en una VLAN. Si el host ya usa esa misma VLAN sobre `br0` en otra interfaz, la VM no arranca y el error lo dice. Una red con VMs no se puede borrar; si la borras y luego restauras como VM nueva una copia que la usaba, la VM nace en la red `default`. Con varios nodos, actualízalos todos antes de usarlas: en un nodo anterior la VM no arranca.
- **v0.30.0**: más redes internas. En la página Redes (o con `POST /api/networks` y `{"name": "pruebas", "cidr": "10.78.0.0/24"}`) se crean redes internas además de `default`: Nidal reparte sus IPs, tienen su propio DHCP y sus VMs salen a Internet por el host, pero no ven a las VMs de las demás redes internas. La subred es privada, de /16 a /29, y no puede cruzarse con la de otra red ni con una a la que esté conectado el host; la puerta de enlace es su primera IP. Se eligen donde ya se elegía la red, también con la VM encendida, y se borran cuando no les queda ninguna VM. Cada nodo tiene la suya, como con `default`: dos VMs de la misma red interna en nodos distintos no se ven por ella. Con varios nodos, actualízalos todos antes de usarlas: en un nodo anterior la VM no arranca. Las redes que ya tenías no cambian.
- **v0.11.0**: mover discos entre almacenamientos. En la pestaña Hardware de una VM apagada, «Mover discos» lleva todos sus discos de la carpeta local del nodo a un almacén NFS, de vuelta, o de un almacén a otro (o `POST /api/instances/{id}/move-store` con `{"store": ...}`). Así una VM creada con disco local puede pasar a migrarse en vivo o a tener alta disponibilidad. Los discos se copian primero y el origen solo se borra con la copia completa; una VM con HA no puede volver a la carpeta local.
- **Fase 3**: LVM-thin, varios proyectos.
- **Fase 4**: multinodo (v0.4.0, v0.8.0, v0.9.0, v0.10.0 y v0.11.0).

## Contribuir

Se agradecen los reportes de errores, las pruebas en hardware real, las traducciones y el código, en español o en inglés. Empieza por [CONTRIBUTING.md](CONTRIBUTING.md) (en inglés), las [issues para empezar](https://github.com/dms2350/Nidal/labels/good%20first%20issue) o [Discussions](https://github.com/dms2350/Nidal/discussions).

## Licencia

[GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0). Si ofreces una versión modificada a otros a través de la red, debes publicar su código fuente bajo la misma licencia.
