# Nidal: plan de la línea "Empaquetado bare-metal e ISO"

> Fuente de verdad: `docs/nidal_arquitectura_y_roadmap.md` (sección 5, "Empaquetado bare-metal e ISO", y componente 4 `nidal-installer`). Este plan añade lo que falta después del `.deb`, que ya entregó la Fase 2 (T55–T57). Respeta los no-objetivos de la sección 1.2: solo x86_64, sin contenedores, HA, almacenamiento distribuido ni live migration. ZFS queda fuera porque complica la ISO (sección 3).
> Fecha: 2026-12-17. Punto de partida: Fases 1 y 2 cerradas, commit base `2c167f4`, paquete `nidal` 0.2.0 probado en Debian 13 limpio.
> Principio: **la ISO no compila nada ni descarga nada al instalar.** El sistema destino ya va construido dentro de la ISO y el instalador solo lo vuelca al disco y lo configura.

**Entregable:** una ISO `nidal-<versión>-amd64.iso`, instalable desde USB o CD, que arranca con BIOS y con UEFI (también con Secure Boot). Instala Debian 13 con el paquete `nidal` y deja el servidor arrancando desde su disco interno con `https://<ip>:8443` disponible, sin contraseñas por defecto.

## Tabla resumen

Leyenda de entorno:
- **P**: puro. Basta Linux/WSL sin privilegios y corre en el CI estándar.
- **H**: necesita binarios del host (`qemu-img`, `xorriso`, `mksquashfs`).
- **K**: necesita `/dev/kvm`.
- **R**: necesita root.
- **D**: necesita un Debian 13 (trixie), nativo o en `docker run --privileged debian:trixie`, con `live-build` y `mmdebstrap`.

| ID | Tarea | Crate o archivos principales | Depende de | Est. | Entorno | Paralelizable |
|---|---|---|---|---|---|---|
| T60 | Entorno de construcción: esqueleto de `build-iso.sh`, contenedor trixie, `snapshot.env` y `check-env.sh` | `scripts/build-iso.sh`, `iso/snapshot.env`, `scripts/check-env.sh`, `.gitignore` | — | 0,5 d | D | Ola 0 |
| T61 | `nidal-server --init-only`: crea la DB y el admin y sale | `crates/nidal-server/src/main.rs` | — | 0,25 d | P | Ola 0 |
| T63 | Crate `nidal-installer`: fichero de respuestas y validación | `crates/nidal-installer/src/answers.rs`, `Cargo.toml` | — | 1 d | P | Ola 0 |
| T62 | Rootfs destino con mmdebstrap → `rootfs.squashfs` | `iso/rootfs/*`, `scripts/build-iso.sh` | T60, T61 | 1,5 d | D | Ola 1 |
| T64 | Detección de discos e interfaces (lsblk JSON y sysfs) | `crates/nidal-installer/src/sysinfo.rs` | T63 | 0,75 d | P | Ola 1 |
| T65 | Generador del plan de instalación (pasos tipados con snapshots) | `crates/nidal-installer/src/plan.rs` | T63 | 1,5 d | P | Ola 1 |
| T66 | Ejecutor del plan y prueba sobre un disco loop | `crates/nidal-installer/src/exec.rs`, `tests/installer-loop.sh` | T62, T65 | 1,5 d | K + R + H | Ola 2 |
| T67 | TUI con ratatui: pantallas, validación y confirmación de borrado | `crates/nidal-installer/src/tui.rs`, `main.rs` | T64, T65 | 2 d | P (+manual) | Ola 2 |
| T69 | Entorno live con live-build: arranque BIOS/UEFI/SB y autoarranque del instalador | `iso/live/**`, `scripts/build-iso.sh` | T60 | 1,5 d | D (+K) | Ola 2 |
| T68 | Modo desatendido: volumen `NIDAL-AUTO`, cuenta atrás y marcas por serie | `crates/nidal-installer/src/auto.rs` | T66 | 0,75 d | P | Ola 3 |
| T70 | ISO final: nombre, `SHA256SUMS`, límite de tamaño y reproducibilidad | `scripts/build-iso.sh` | T62, T66, T69 | 0,5 d | D | Ola 3 |
| T71 | Test de instalación en QEMU: UEFI+SB por USB y BIOS por CD | `tests/iso-install.sh`, `tests/fixtures/answers-*.toml` | T68, T70 | 1,5 d | K | Ola 4 |
| T72 | CI: workflow `iso.yml` (construir, instalar en las dos variantes y subir el artefacto) | `.github/workflows/iso.yml` | T71 | 1 d | — | Ola 5 |
| T73 | Publicación: release por tag con `SHA256SUMS` y attestation | `.github/workflows/iso.yml` (job `release`) | T72 | 0,5 d | — | Ola 6 |
| T74 | Prueba manual: Hyper-V Gen2 con Secure Boot y USB en hardware real si lo hay | checklist en este documento, `scripts/hyperv-test-vm.ps1` | T70 | 0,5 d | manual | Ola 6 |
| T75 | Cierre: README, versión 0.2.1 y estado | `README.md`, `README.es.md`, `Cargo.toml`, este documento | todas | 0,5 d | — | Ola 7 |

Total orientativo: unos 16 días.

### Estado (2026-12-18)

Todas las tareas hechas; versión 0.2.1. T72 pasó en GitHub a la primera (build 11 min, instalaciones 2 min). T73 se implementó sin el tag de prueba `-rc1`: la release `v0.2.1` es su primera ejecución. T74 en Hyper-V: ver su resultado (quedan los puntos 8 a 11). T75: README con "Instalar desde la ISO". Resultados medidos en WSL (Ubuntu 24.04, KVM, Docker `--privileged` con `debian:trixie-20261123` y snapshot `20261215T000000Z`):

- **T62:** `rootfs.squashfs` = 352 419 840 B (336 MiB). Dos construcciones seguidas dan el mismo `sha256` (`8ea1aba0…4e21`). Construcción: mmdebstrap 75–103 s, mksquashfs 15 s, 2–2,3 min en total con la caché de `.deb`. `getcap -r` no muestra nada, igual que un trixie limpio (ping no usa capacidades); `security.capability` sobrevive a `mksquashfs`/`unsquashfs`.
- **T66:** `tests/installer-loop.sh` pasa con OVMF Secure Boot (`secboot` + `ms`; `secureboot: Secure boot enabled` en el kernel) y con SeaBIOS: instala en 10–14 s, el disco arranca, `nidal-server` y `https://…:8443` responden y el login de `admin` da 204 a los 10–15 s.
- **T69:** ISO de 765 962 240 B (730 MiB; el squashfs del live pesa 324 MB). `tests/live-boot.sh` pasa con BIOS (CD) y UEFI Secure Boot (USB) hasta la TUI y con `ss -lnt` vacío. Construcción del live: 398 s sin caché, 170–210 s con ella.
- **T68, T70, T71, T72 (olas 3 a 5):** `nidal-installer` lee el volumen `NIDAL-AUTO` y cuenta 10 s con Esc; `tests/iso-install.sh` instala desde la ISO real y arranca el disco solo. `uefi-sb + usb + dhcp`: instalación 37 s, https a los 20 s. `bios + cdrom + static`: instalación 33 s, https a los 20 s. ISO final 765 970 432 B (730 MiB) con `SHA256SUMS`. `--check-repro`: `rootfs.squashfs` idéntico en dos directorios; la ISO difiere (solo informativo). Construcción: rootfs 70–75 s, live 168–204 s con caché. El workflow `.github/workflows/iso.yml` solo se validó como YAML (sin actionlint ni ejecución en GitHub).

### Olas de ejecución (orden por dependencias)

```
Ola 0: T60  T61  T63                                   (en paralelo)
Ola 1: T62 (T60,T61)  T64 (T63)  T65 (T63)             (en paralelo)
Ola 2: T66 (T62,T65)  T67 (T64,T65)  T69 (T60)         (en paralelo)
Ola 3: T68 (T66)  T70 (T62,T66,T69)
Ola 4: T71
Ola 5: T72
Ola 6: T73  T74                                        (en paralelo)
Ola 7: T75
```

**Por qué este orden.** Lo arriesgado es el arranque: la cadena shim/GRUB, que GRUB se instale para BIOS y UEFI en el mismo disco y que live-build monte bien la ISO. Por eso T62 y T66 se adelantan: instalan en un disco *loop* en WSL y lo arrancan con OVMF Secure Boot y con SeaBIOS, todo antes de que exista la ISO. Así se valida el sistema instalado sin depender de live-build. T69 valida en paralelo el arranque del medio. La TUI (T67) es lo menos arriesgado y se puede desarrollar con `--dry-run` en una terminal de WSL.

---

## 0. Decisiones de diseño que fija este plan

1. **Dos sistemas dentro de una ISO.** El *entorno live* (live-build) solo sirve para ejecutar el instalador. El *sistema destino* es un `rootfs.squashfs` aparte, construido con `mmdebstrap`, que ya lleva Debian 13, el kernel, el `.deb` de Nidal y todas sus dependencias instaladas. El instalador lo descomprime en el disco con `unsquashfs`. El destino nunca tiene restos del entorno live.
2. **Instalación sin red.** No hay repositorio apt dentro de la ISO. El único `.deb` suelto es `grub-cloud-amd64`, que se instala en el chroot del destino con el disco ya montado (ver 5).
3. **Secure Boot sin firmar nada propio.** Se usan `shim-signed` y `grub-efi-amd64-signed` de Debian (cadena Microsoft UEFI CA → Debian) en la ISO (`lb config --uefi-secure-boot enable`) y en el disco. Nidal no tiene módulos de kernel, así que la cadena es entera de Debian.
4. **Disposición del disco:** GPT con `1` BIOS boot de 1 MiB (tipo `21686148-6449-6E6F-744E-656564454649`), `2` ESP FAT32 de 512 MiB y `3` raíz ext4 con el resto. Sin swap, sin LVM y sin `/boot` aparte. `/var/lib/nidal` (DB, imágenes e instancias) vive en la raíz.
5. **GRUB doble con `grub-cloud-amd64` (trixie, 0.1.1).** Su postinst ejecuta `grub-install --target=i386-pc <disco de /boot>` y `grub-install --target=x86_64-efi --no-nvram --uefi-secure-boot --force-extra-removable`, y repite las dos instalaciones en sus *triggers* cada vez que se actualiza GRUB o shim. El disco arranca en BIOS y en UEFI (con o sin Secure Boot) sin entradas NVRAM: el firmware usa `\EFI\BOOT\BOOTX64.EFI`, que es shim. Sus dependencias (`grub-efi-amd64-bin`, `grub-efi-amd64-signed`, `grub-pc-bin`, `grub2-common`, `shim-signed`) van preinstaladas en el rootfs. El paquete en sí se instala con el disco montado porque su postinst necesita un `/boot` real. El paquete trae un `/etc/default/grub` con `console=tty0 console=ttyS0,115200` y salida `gfxterm serial`. El instalador añade `/etc/default/grub.d/50-nidal.cfg` con `GRUB_CMDLINE_LINUX="console=ttyS0,115200 console=tty0"` (tty0 al final, así la consola principal es la pantalla en hardware real) y `GRUB_TIMEOUT=3`.
6. **Una sola contraseña** para `root` (consola local) y para el usuario `admin` de la web, de al menos 12 caracteres y tecleada dos veces. `root` no entra por SSH con contraseña (`PermitRootLogin prohibit-password`, `PasswordAuthentication no`, `KbdInteractiveAuthentication no`). Si no se da clave SSH, solo se entra por consola, y la TUI lo avisa. Desde la v0.52.3 se puede permitir la contraseña, al instalar (`ssh_password`) o en «Sistema»; de fábrica sigue desactivada.
7. **El admin se crea durante la instalación** con `chroot /target env NIDAL_ADMIN_PASSWORD=… nidal-server --init-only`. La contraseña pasa por el entorno y nunca se escribe en disco. La de root va por la entrada estándar de `chpasswd`. El certificado TLS **no** se genera al instalar: lo genera el primer arranque real, con las IPv4 del host (comportamiento actual).
8. **Red con `systemd-networkd` + `systemd-resolved`.** En trixie, networkd viene dentro de `systemd` y resolved es un paquete aparte. Se configura una interfaz (`[Match] Name=<iface>`), DHCP o IPv4 estática. Las interfaces sin `.network` (`nidalbr0`, los taps) quedan sin gestionar y siguen siendo del agente.
9. **El instalador es un generador de pasos tipado**, igual que el generador de QEMU de la Fase 1. `plan.rs` convierte `Answers` + disco en `Vec<Step>` (comando con argumentos sin shell, fichero que escribir o comando en chroot con stdin opcional) y se prueba con snapshots `insta`. `exec.rs` solo ejecuta y registra. `--dry-run` imprime el plan.
10. **La configuración estática va en el rootfs; la que depende del usuario, en el instalador.** Cortafuegos, sshd, unattended-upgrades y fuentes apt están en `iso/rootfs/overlay/` y se pueden inspeccionar en el squashfs. Hostname, red, zona horaria, teclado, contraseñas, claves, fstab y SAN los escribe el instalador.
11. **El entorno live no expone nada por red.** No lleva `openssh-server` ni ningún servicio que escuche. El DHCP del live solo sirve para mostrar en la TUI qué IP obtiene cada interfaz.
12. **Construcción siempre en Debian 13 (trixie).** `build-iso.sh` se ejecuta tal cual si `/etc/os-release` es trixie. Si no (WSL Ubuntu 24.04 o runner de GitHub), se relanza dentro de `docker run --privileged` con una imagen `debian:trixie-<fecha>` fijada. El directorio de trabajo nunca está en `/mnt/c`: por defecto es `$HOME/nidal-iso-build` o `NIDAL_ISO_WORK`, porque drvfs no admite nodos de dispositivo ni permisos de chroot.

## 1. Versiones y APIs verificadas (documentación oficial, 2026-12-17)

| Componente | Versión | Notas verificadas |
|---|---|---|
| `live-build` (trixie) | **1:20250505+deb13u1** | `--uefi-secure-boot auto\|enable\|disable` (con `enable` instala shim y grub-efi firmados). `--bootloaders` acepta `grub-pc`, `grub-efi` y `syslinux` (uno de cada tipo). `--binary-image iso-hybrid`. `--debian-installer none`. `--firmware-chroot/--firmware-binary` (true por defecto, se ponen a `false` y el firmware se lista a mano). `--chroot-squashfs-compression-type` (xz por defecto). `--apt-recommends`, `--iso-volume`, `--bootappend-live`, `--mirror-bootstrap/--mirror-binary`. Con `SOURCE_DATE_EPOCH`, `--utc-time` pasa a `true`. Directorios: `config/includes.chroot/`, `config/includes.binary/` (raíz del medio), hooks `config/hooks/live/*.hook.chroot` y `*.hook.binary`. **Sin verificar:** personalizar el menú en `config/bootloaders/`; la frase "ISO images always use syslinux/isolinux" del manpage (ver riesgo 1); los nombres `--mirror-*-security`. |
| `mmdebstrap` (trixie) | **1.5.7-1+deb13u1** | `--include` acepta rutas a `.deb` locales. `--variant=minbase`. `--customize-hook` (`$1` = raíz del chroot) y los hooks especiales `sync-in`, `copy-in` y `copy-out`. `--mode=root`. `--aptopt` (el manual cita `Check-Valid-Until` para snapshot). Con `SOURCE_DATE_EPOCH` la salida es reproducible, pero copia `/etc/resolv.conf` y `/etc/hostname` del host (hay que vaciarlos en un hook) y vacía `/etc/machine-id`. **La salida `squashfs` de mmdebstrap usa `tar2sqfs` y desactiva los xattrs (se pierden las *file capabilities*)**, así que se genera un directorio y se comprime con `mksquashfs` (D43). |
| `grub-cloud-amd64` (trixie) | **0.1.1** | Depende de `grub-efi-amd64-bin`, `grub-efi-amd64-signed`, `grub-pc-bin`, `grub2-common (>= 2.02+dfsg1-7)` y `shim-signed`. El postinst se salta todo si no existe `/etc/grub.d/enable_cloud`, deduce el disco BIOS con `grub-probe -t device /boot/` (quita el número de partición, y la `p` en nvme), y en los *triggers* repite las dos instalaciones. Debian avisa de que es "para imágenes cloud" (riesgo 3). |
| `firmware-misc-nonfree` (trixie) | 20250410-2 | 13 MB instalado. Recomienda `firmware-intel-graphics`, `-intel-misc`, `-mediatek` y `-nvidia-graphics`, que no se instalan (`--no-install-recommends`). |
| `ratatui` | **0.30.2** | Backend crossterm por defecto (feature `crossterm`, crossterm 0.29), reexportado como `ratatui::crossterm`. `ratatui::init()`, `ratatui::restore()` y `ratatui::run(|terminal| …)`. Para tests de pantallas, `TestBackend`. No se añade `crossterm` como dependencia directa: se usa el reexport. |
| OVMF en Ubuntu 24.04 (CI y WSL) | paquete `ovmf` | `/usr/share/OVMF/OVMF_CODE_4M.secboot.fd` + `OVMF_VARS_4M.ms.fd` (claves de Microsoft inscritas: prueba Secure Boot real) y `OVMF_CODE_4M.fd` + `OVMF_VARS_4M.fd`. |
| snapshot.debian.org | — | `https://snapshot.debian.org/archive/debian/<YYYYMMDDTHHMMSSZ>/` y, aparte, `…/archive/debian-security/<ts>/` (sus importaciones van a otro ritmo). `[check-valid-until=no]`. El servicio pide no saturarlo: hay que usar la caché de live-build y no lanzar construcciones en paralelo sin proxy. |
| `actions/attest` | **v4** | Permisos `id-token: write`, `attestations: write`, `artifact-metadata: write`. Entrada `subject-path`. Se verifica con `gh attestation verify`. **Solo repositorios públicos** en los planes Free/Pro/Team. |

## 2. Tareas

### T60. Entorno de construcción

- **Objetivo:** un comando que en WSL y en CI construye en un trixie reproducible.
- **Archivos:** `scripts/build-iso.sh` (esqueleto), `iso/snapshot.env`, `scripts/check-env.sh`, `.gitignore`.
- **Contenido:**
  - `iso/snapshot.env`: `SNAPSHOT_DEBIAN=…Z`, `SNAPSHOT_SECURITY=…Z` y `BUILD_IMAGE=debian:trixie-<fecha>`. Se suben a mano, en commits propios.
  - `build-iso.sh --deb <ruta> --installer <ruta> [--out <dir>]`:
    - si no es trixie, `exec docker run --rm --privileged -v "$REPO:/src:ro" -v "$WORK:/work" -v "$OUT:/out" "$BUILD_IMAGE" /src/scripts/build-iso.sh …`;
    - dentro instala `live-build mmdebstrap squashfs-tools xorriso`;
    - `SOURCE_DATE_EPOCH` sale por defecto de `git log -1 --format=%ct` (calculado fuera del contenedor y pasado con `-e`);
    - `NIDAL_MIRROR` permite sustituir snapshot por `deb.debian.org` en compilaciones de desarrollo rápidas.
  - `check-env.sh` comprueba además `docker`, `qemu-system-x86_64`, los ficheros OVMF de la tabla y `/dev/kvm`.
- **Aceptación:** `bash scripts/build-iso.sh --help` funciona en WSL y `check-env.sh` informa de lo que falta. Con Docker instalado en WSL (`apt install docker.io`), el script entra en el contenedor y `lb --version` imprime la versión de trixie.
- **Dependencias:** ninguna. **Entorno:** D.

### T61. `nidal-server --init-only`

- **Objetivo:** crear la base de datos y el admin sin red, sin TLS y sin tocar `run_dir`.
- **Archivos:** `crates/nidal-server/src/main.rs`.
- **Contenido:** flag `#[arg(long)] init_only: bool`. Tras `auth::bootstrap_admin` (línea 72 actual), si está activo, deja `data_dir` en `0711` (lo mismo que `StateDirectoryMode`) y sale con `Ok(())`. No genera certificado ni crea el bridge.
- **Aceptación:**
  - un test, o un e2e corto en `tests/lib.sh`: `NIDAL_DATA_DIR=$tmp NIDAL_ADMIN_PASSWORD=x… nidal-server --init-only` crea `nidal.db` en `0600` y no crea `tls/`. Un arranque normal posterior acepta login con esa contraseña;
  - una segunda ejecución de `--init-only` no cambia la contraseña (ya hay usuarios).
- **Dependencias:** ninguna. **Entorno:** P.

### T62. Rootfs destino

- **Objetivo:** `rootfs.squashfs` con el sistema instalado completo y limpio de identidad.
- **Archivos:**
  - `iso/rootfs/packages.list`;
  - `iso/rootfs/customize.sh`;
  - `iso/rootfs/overlay/etc/nftables.conf`;
  - `iso/rootfs/overlay/etc/ssh/sshd_config.d/10-nidal.conf`;
  - `iso/rootfs/overlay/etc/apt/apt.conf.d/20auto-upgrades`;
  - `iso/rootfs/overlay/etc/apt/sources.list.d/debian.sources`;
  - `scripts/build-iso.sh` (etapa `rootfs`).
- **Paquetes:**
  - base: `linux-image-amd64`, `systemd-sysv`, `systemd-resolved`, `systemd-timesyncd`, `initramfs-tools`, `openssh-server`, `nftables`, `unattended-upgrades`, `ca-certificates`, `tzdata`, `console-setup`, `keyboard-configuration`, `iproute2`, `iputils-ping`, `curl`, `less`, `nano`, `e2fsprogs`, `dosfstools`;
  - GRUB: `grub-efi-amd64-bin`, `grub-efi-amd64-signed`, `grub-pc-bin`, `grub2-common`, `shim-signed`;
  - firmware: `firmware-misc-nonfree`, `firmware-realtek`, `firmware-bnx2`, `firmware-bnx2x`, `intel-microcode`, `amd64-microcode`;
  - Nidal: la ruta del `.deb`, que arrastra QEMU, OVMF, xorriso, etc.
- **Orden:**
  ```
  mmdebstrap --mode=root --variant=minbase --components="main non-free-firmware" \
    --aptopt='APT::Install-Recommends "false"' --include="<lista>" \
    --customize-hook='copy-in <ruta .deb> /tmp' --customize-hook='sync-in iso/rootfs/overlay /' \
    --customize-hook='bash iso/rootfs/customize.sh "$1"' \
    trixie "$WORK/rootfs" "deb [check-valid-until=no] <snapshot debian> trixie trixie-updates main non-free-firmware" \
    "deb [check-valid-until=no] <snapshot security> trixie-security main non-free-firmware"
  mksquashfs "$WORK/rootfs" "$WORK/binary/nidal/rootfs.squashfs" -comp xz -noappend
  ```
  Verificado al implementarlo (2026-12-17):
  - `--include=<ruta .deb>` **falla** con mmdebstrap 1.5.7 (`dpkg: cannot stat '/tmp/apt-dpkg-install-…/nidal.deb'`, el fichero desaparece de `/tmp` a mitad de la instalación). El `.deb` se copia con `copy-in` y `customize.sh` lo instala con `apt-get install /tmp/<deb>` (resuelve sus dependencias con las mismas fuentes).
  - `mksquashfs` 4.6.1 lee `SOURCE_DATE_EPOCH` del entorno y **rechaza** que además se le pasen `-mkfs-time`/`-all-time`: basta con exportarla.
  - Se añaden `udev`, `dbus`, `libpam-systemd` y `procps` a la lista base (sin ellos no hay `logind` ni `ps`).
- **`customize.sh`:**
  - instala el `.deb` de Nidal (ver arriba) y aparta `debian.sources` del overlay mientras dura la construcción (apt falla con dos fuentes iguales y `check-valid-until` distinto);
  - borra `/etc/ssh/ssh_host_*`;
  - vacía `/etc/hostname`;
  - deja `/etc/resolv.conf` como lo ponga `systemd-resolved`;
  - activa `nftables`, `systemd-networkd`, `systemd-resolved` y `systemd-timesyncd`;
  - `apt-get download grub-cloud-amd64` → `$WORK/binary/nidal/debs/`;
  - `apt-get clean` y borra `/var/lib/apt/lists/*`.
- **`nftables.conf`** (sin `flush ruleset`, para no borrar la tabla `ip nidal` del agente):
  ```
  table inet nidal_host {}
  delete table inet nidal_host
  table inet nidal_host {
    chain input {
      type filter hook input priority filter; policy drop;
      iif lo accept
      ct state established,related accept
      ct state invalid drop
      meta l4proto { icmp, ipv6-icmp } accept
      ip6 saddr fe80::/10 udp dport 546 accept
      tcp dport { 22, 8443 } accept
    }
  }
  ```
- **`20auto-upgrades`:** `APT::Periodic::Update-Package-Lists "1"; APT::Periodic::Unattended-Upgrade "1";`. Se usan los orígenes por defecto de `50unattended-upgrades` de Debian, sin reinicio automático.
- **Aceptación:**
  1. `unsquashfs -l` incluye `/usr/bin/nidal-server`, `/boot/vmlinuz-*`, `/boot/initrd.img-*` y `/etc/systemd/system/multi-user.target.wants/nidal-server.service`, y **no** incluye `etc/ssh/ssh_host_*`;
  2. `/etc/machine-id` está vacío;
  3. `getcap` en el árbol muestra las mismas capacidades que un trixie instalado (por ejemplo, la de `ping` si existe);
  4. dos construcciones seguidas con el mismo `SNAPSHOT_*` y `SOURCE_DATE_EPOCH` dan el mismo `sha256` de `rootfs.squashfs`;
  5. se anota el tamaño.

  Si el postinst de `shim-signed` o de `grub-efi-amd64-signed` falla en el chroot, se documenta y se aplaza ese paquete al chroot del instalador, como `grub-cloud-amd64`.
- **Dependencias:** T60 y T61 (el `.deb` debe llevar `--init-only`). **Entorno:** D.

### T63. Respuestas y validación

- **Objetivo:** un único modelo `Answers` para la TUI y el modo desatendido, validado con funciones puras.
- **Archivos:** `crates/nidal-installer/Cargo.toml` (deps: `ratatui 0.30`, `serde`, `serde_json`, `toml` nuevo en el workspace, `anyhow`, `thiserror`) y `src/answers.rs`.
- **Formato** (`nidal-answers.toml`):
  ```toml
  disk = "/dev/disk/by-id/virtio-nidaltest"   # ruta de disco completo; se canonicaliza
  wipe = true                                 # obligatorio en desatendido
  hostname = "nidal-ci.lan"
  timezone = "Europe/Madrid"
  keyboard = "es"
  password = "…"                              # root (consola) + admin web, >= 12
  ssh_authorized_keys = ["ssh-ed25519 AAAA… ci"]
  ssh_password = false      # opcional; desde la v0.52.3
  after = "poweroff"                          # o "reboot"
  [network]
  interface = "auto"                          # o un nombre: enp1s0
  mode = "dhcp"                               # o "static"
  # address = "10.0.2.15/24"
  # gateway = "10.0.2.2"
  # dns = ["10.0.2.3"]
  ```
- **Validación:**
  - hostname según RFC 1123 (etiquetas de 1 a 63 caracteres y total ≤ 253; el primer componente es el nombre corto);
  - CIDR IPv4 con prefijo entre 1 y 32, sin dirección de red ni de broadcast;
  - gateway dentro de la subred;
  - DNS: IPs válidas, de 1 a 3;
  - zona horaria dentro de la lista de `zone1970.tab` + `UTC`;
  - teclado dentro de la lista cerrada `us es latam gb de fr it pt br`;
  - contraseña de 12 a 128 caracteres, sin saltos de línea y sin `:`, porque va a `chpasswd`;
  - claves SSH con prefijo `ssh-ed25519`, `ssh-rsa`, `ecdsa-sha2-nistp*` o `sk-*` y una sola línea;
  - campos desconocidos rechazados (`deny_unknown_fields`).
- **Aceptación:** `cargo test -p nidal-installer` con casos válidos e inválidos de cada campo y los dos ficheros de `tests/fixtures/answers-*.toml` (DHCP y estática).
- **Dependencias:** ninguna. **Entorno:** P.

### T64. Detección de discos e interfaces

- **Archivos:** `crates/nidal-installer/src/sysinfo.rs` y fixtures JSON.
- **Discos:**
  - `lsblk -J -b -o NAME,PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,RM,RO,PKNAME,FSTYPE,LABEL,MOUNTPOINTS` y el parser puro;
  - candidatos: `TYPE=disk`, `RO=0`, al menos 16 GiB;
  - se excluye el disco que contiene `/run/live/medium` (vía `findmnt -no SOURCE` → `PKNAME`) y cualquier disco con particiones montadas;
  - por cada disco se muestran las particiones con `FSTYPE` y `LABEL`.
- **Interfaces:** `/sys/class/net/*` con `device/` (físicas), `address`, `carrier` y `operstate`, más la IPv4 actual (`ip -j addr`). `auto` elige la primera con `carrier=1` por orden de nombre.
- **Aceptación:** tests con fixtures de lsblk (sata, nvme, virtio, USB extraíble y el medio live) y un árbol sysfs falso en `tempfile`.
- **Dependencias:** T63. **Entorno:** P.

### T65. Generador del plan

- **Archivos:** `crates/nidal-installer/src/plan.rs`.
- **Función:** `plan(answers: &Answers, disk: &Path, iface: &str, media: &Path) -> Vec<Step>`. Además, `part_path(disk, n)`, que añade una `p` si el nombre termina en dígito (nvme, mmcblk, loop).
- **Pasos:**
  1. `wipefs -a <disk>`;
  2. `sfdisk --wipe always --wipe-partitions always <disk>` con un guion generado (`label: gpt` y las tres particiones del punto 4 de la sección 0);
  3. `udevadm settle`;
  4. `mkfs.vfat -F32 -n EFI p2` y `mkfs.ext4 -F -L nidal-root p3`;
  5. montar `p3` en `/target`;
  6. `unsquashfs -f -no-progress -d /target <media>/nidal/rootfs.squashfs`, y después `mkdir -p /target/boot/efi` y montar `p2` ahí (así `unsquashfs` no intenta cambiar propietario y permisos sobre la raíz de un FAT);
  7. escribir `fstab` (con `UUID=`, leído con `blkid` en tiempo de ejecución), `hostname`, `hosts` (`127.0.1.1` con DHCP o la IP estática), `/etc/systemd/network/10-nidal.network`, `/etc/default/keyboard`, `/etc/localtime` + `/etc/timezone`, `/etc/default/grub.d/50-nidal.cfg`, `/etc/issue.d/nidal.issue` (`Nidal: https://\4{<iface>}:8443/`), `/root/.ssh/authorized_keys` (0600) y una línea `NIDAL_TLS_SAN=<fqdn>` añadida a `/etc/default/nidal`;
  8. montar `/dev`, `/proc`, `/sys` y `/run` (bind);
  9. en el chroot:
     - `chpasswd` con `root:<pw>` por stdin;
     - `ssh-keygen -A`;
     - `touch /etc/grub.d/enable_cloud` y `dpkg -i /tmp/grub-cloud-amd64_*.deb`;
     - `update-grub`;
     - `env NIDAL_ADMIN_PASSWORD=<pw> nidal-server --init-only`;
  10. `umount -R /target` y `sync`.
- **Los secretos nunca van en argumentos:** van por stdin o por el entorno de un paso. En vez de un campo `secret` en `Step`, esos valores son del tipo `Sensitive`, cuyo `Debug`/`Display` imprime `***`; el ejecutor además enmascara en el log cualquier aparición del valor.
- El montaje de `/dev` y `/sys` va con `--rbind` + `--make-rslave` (sin `make-rslave`, `umount -R /target` se propaga al `/dev` del host).
- **Aceptación:** snapshots `insta` para DHCP en `/dev/vda`, estática en `/dev/nvme0n1` y sin claves SSH. Un test comprueba que ninguna representación `Debug`/`Display` de un plan contiene la contraseña.
- **Dependencias:** T63. **Entorno:** P.

### T66. Ejecutor y prueba en disco loop

- **Archivos:** `crates/nidal-installer/src/exec.rs` y `tests/installer-loop.sh`.
- **Ejecutor:**
  - ejecuta los pasos en orden con `std::process::Command` (sin shell) y un callback de progreso `(n, total, descripción)`;
  - guarda el log en `/tmp/nidal-installer.log` con los secretos enmascarados;
  - si un paso falla, intenta `umount -R /target` y devuelve el error con las últimas 20 líneas de salida.
- **Prueba (K+R+H, WSL como root):**
  1. `truncate -s 20G disk.img` y `losetup -fP`;
  2. `nidal-installer --answers tests/fixtures/answers-dhcp.toml --disk /dev/loopN --media <dir con nidal/rootfs.squashfs y nidal/debs>`;
  3. `losetup -d` y se arranca `disk.img` en QEMU dos veces: OVMF `secboot` + `ms` vars (con `-machine q35,smm=on` y `-global driver=cfi.pflash01,property=secure,value=on`) y SeaBIOS;
  4. en las dos, `ssh` (hostfwd) responde y `dmesg | grep -i 'secure boot enabled'` aparece en la variante UEFI.
- **Aceptación:** `tests/installer-loop.sh` pasa en WSL. Es la primera validación de `grub-cloud-amd64`, shim y el arranque dual.
- **Dependencias:** T62 y T65. **Entorno:** K + R + H.

### T67. TUI

- **Archivos:** `crates/nidal-installer/src/tui.rs` y `main.rs`.
- **Pantallas** (Tab/Shift-Tab, Enter y Esc para volver):
  1. teclado (se aplica al momento en el live con `/etc/default/keyboard` + `setupcon -k --force`, para que la contraseña se teclee con la distribución correcta);
  2. disco: tabla con modelo, tamaño, serie, transporte y particiones existentes;
  3. red: interfaces con MAC, enlace y la IP que dio el DHCP del live; DHCP o estática, con los campos rellenados a partir del DHCP;
  4. hostname (FQDN) y zona horaria (lista con filtro escribiendo);
  5. contraseña ×2 y clave SSH opcional (pegada en una línea), con aviso si falta;
  6. resumen;
  7. **confirmación de borrado**: en rojo, "Se borrará TODO el contenido de /dev/sda (Samsung SSD 870, 500 GB, serie S6…)" y las particiones que hay; hay que escribir el nombre exacto del disco (`sda`), sin más atajos;
  8. progreso (barra y paso actual);
  9. fin: "Retira el USB y pulsa Enter para reiniciar", con la URL `https://<ip>:8443` y el usuario `admin`.

  Cada campo se valida con las funciones de T63 y el error se muestra debajo del campo.
- **Ayudas de desarrollo:**
  - `--dry-run`: TUI completa sobre los discos reales, imprime el plan y no ejecuta nada (se usa en la terminal de WSL);
  - `--answers`: modo desatendido;
  - `--media`: ruta del medio.
- **Aceptación:**
  - tests de la máquina de estados: no se avanza con un campo inválido y la confirmación exige el nombre exacto;
  - un test con `TestBackend` de la pantalla de confirmación (contiene el modelo y el tamaño);
  - prueba manual de `--dry-run` en WSL.
- **Dependencias:** T64 y T65. **Entorno:** P (+ manual).

### T68. Modo desatendido

- **Archivos:** `crates/nidal-installer/src/auto.rs` y `main.rs`.
- **Contenido:**
  - al arrancar, tras `udevadm settle`, se busca `blkid -t LABEL=NIDAL-AUTO -o device`;
  - si existe, se monta en solo lectura, se lee `nidal-answers.toml` y se valida;
  - se exige `wipe = true` y que `disk` resuelva a un candidato de T64;
  - cuenta atrás de 10 s en tty1 y en `/dev/ttyS0`: "Instalación desatendida en /dev/vda (20 GiB) en 10 s; pulsa Esc para cancelar". Al cancelar se pasa a la TUI;
  - el progreso se escribe también en `/dev/ttyS0` si existe;
  - marcas finales `NIDAL-INSTALL-OK` o `NIDAL-INSTALL-FAIL: <error>`, y después `after` (`poweroff` por defecto; también tras un fallo, para que el CI no espere al timeout).
- **Aceptación:**
  - tests de la búsqueda y la validación con fixtures;
  - un fichero con `wipe = false` o con un disco inexistente no instala nada y muestra la TUI con el error;
  - `installer-loop.sh` (T66) reutiliza la lógica de respuestas.
- **Dependencias:** T66. **Entorno:** P.

### T69. Entorno live con live-build

- **Archivos:**
  - `iso/live/auto/config`;
  - `iso/live/config/package-lists/installer.list.chroot`;
  - `iso/live/config/includes.chroot/etc/systemd/system/nidal-installer.service`;
  - `iso/live/config/includes.chroot/etc/systemd/network/80-dhcp.network`;
  - `iso/live/config/hooks/live/*.hook.chroot`;
  - la personalización del menú de GRUB (ruta a confirmar, ver riesgo 1);
  - `scripts/build-iso.sh` (etapa `live`, que copia la configuración a `$WORK/live`, mete el binario del instalador en `includes.chroot/usr/local/bin/` y `rootfs.squashfs` + `debs/` en `includes.binary/nidal/`).
- **`lb config`:**
  ```
  --distribution trixie --archive-areas "main non-free-firmware"
  --mirror-bootstrap <snapshot> --mirror-chroot <snapshot> --mirror-binary http://deb.debian.org/debian/
  --binary-image iso-hybrid --bootloaders "grub-pc grub-efi" --uefi-secure-boot enable
  --debian-installer none --apt-recommends false --firmware-chroot false --firmware-binary false
  --iso-volume "NIDAL <versión>"
  --bootappend-live "boot=live components console=ttyS0,115200 console=tty0"
  ```
  Verificado al implementarlo (2026-12-17):
  - `grub-pc` **sí** sirve para BIOS en la ISO (hay `/boot/grub/grub_eltorito`; no hay `isolinux`): el riesgo 1 no se materializa y no hace falta syslinux.
  - El menú es `config/includes.binary/boot/grub/grub.cfg` (se copia después de las plantillas de live-build y lo usan BIOS y UEFI). live-build deja el kernel y el initrd con la versión (`/live/vmlinuz-<v>`), así que un hook `0020-grub-cfg.hook.binary` sustituye los nombres en la plantilla.
  - Los parámetros reales son `boot=live components noautologin quiet loglevel=3 systemd.show_status=0 console=ttyS0,115200 console=tty0`: sin `quiet`/`show_status` los mensajes de arranque se mezclan con la TUI en tty1, y sin `noautologin` el generador de `live-config-systemd` pone autologin del usuario `user` en las tty (D52).
  - Se añade `--debootstrap-options "--variant=minbase"` (sin él entran `cron`, `ifupdown`, `vim-tiny`…) y `--mirror-chroot-security`/`--mirror-binary-security`, que **existen**. `--apt-options "--yes -o Acquire::Check-Valid-Until=false"` hace falta con snapshot.
  - La TUI borra la pantalla al empezar (una consola Linux no tiene pantalla alternativa).
- **Paquetes del live:**
  - `live-boot`, `live-config`, `live-config-systemd`, `linux-image-amd64`;
  - herramientas: `util-linux`, `fdisk` (si `sfdisk` no va en `util-linux`, confirmar), `dosfstools`, `e2fsprogs`, `squashfs-tools`, `console-setup`, `keyboard-configuration`, `tzdata`, `iproute2`;
  - el mismo firmware que T62.
  - **No** se incluyen `lvm2` ni `mdadm`, para que no se autoactiven volúmenes del disco destino y no se bloquee el borrado.
- **Unidad:** `nidal-installer.service` con `Type=idle`, `Conflicts=getty@tty1.service`, `StandardInput=tty`, `TTYPath=/dev/tty1`, `TTYReset=yes`, `Restart=on-failure` y `WantedBy=multi-user.target`. En tty2 hay autologin de root para depurar.
- **Hook:** bloquea las contraseñas de todas las cuentas (`passwd -l`), así que no hay credenciales por defecto (ver D52).
- **Menú:** "Instalar Nidal" por defecto (timeout de 5 s) e "Instalar Nidal (gráficos básicos, nomodeset)". Se quitan las entradas live estándar.
- **Aceptación:**
  - la ISO arranca en QEMU con SeaBIOS (como CD) y con OVMF `secboot`+`ms` (como `usb-storage`) hasta la TUI;
  - se comprueba por VNC desde Windows a `localhost:5901`, o con `-display curses` + `nomodeset` en BIOS;
  - por la serie aparece la línea del instalador;
  - `dmesg` del live muestra Secure Boot activo en la variante UEFI.
- **Dependencias:** T60. **Entorno:** D (+K para probar).

### T70. ISO final

- **Archivos:** `scripts/build-iso.sh`.
- **Contenido:**
  - copia `live-image-amd64.hybrid.iso` a `$OUT/nidal-<versión>-amd64.iso` (la versión sale de `Cargo.toml` del workspace);
  - `SHA256SUMS` con la ISO y `rootfs.squashfs`;
  - falla si la ISO pasa de 1,5 GiB y avisa si pasa de 1 GiB;
  - la opción `--check-repro` construye dos veces en directorios de trabajo distintos y compara los `sha256` de `rootfs.squashfs` (debe coincidir) y de la ISO (solo se informa).
- **Aceptación:** `bash scripts/build-iso.sh --deb … --installer …` en WSL genera la ISO y `SHA256SUMS`, y `sha256sum -c` pasa. Se anotan el tamaño y el resultado de `--check-repro` en este documento.
- **Dependencias:** T62, T66 (binario del instalador) y T69. **Entorno:** D.

### T71. Test de instalación en QEMU

- **Archivos:** `tests/iso-install.sh`, `tests/fixtures/answers-dhcp.toml`, `tests/fixtures/answers-static.toml` y la clave efímera generada en el test.
- **Parámetros:** `--iso <ruta> --firmware uefi-sb|bios --media usb|cdrom --answers <fichero>`.
- **Pasos:**
  1. `ssh-keygen -t ed25519` efímera, inyectada en una copia del fichero de respuestas;
  2. `xorriso -as mkisofs -V NIDAL-AUTO -o auto.iso <dir>`;
  3. `qemu-img create -f qcow2 disk.qcow2 20G`;
  4. QEMU con KVM, 2 vCPU y 2 GiB:
     - el disco va en `virtio-blk-pci,serial=nidaltest`, con lo que aparece como `/dev/disk/by-id/virtio-nidaltest`;
     - la ISO va como `usb-storage` (con `qemu-xhci`) o como `-cdrom`;
     - `auto.iso` va como segundo CD;
     - `-serial file:install.log -display none -no-reboot`;
     - timeout de 20 min;
  5. se exige `NIDAL-INSTALL-OK` en `install.log` y que QEMU haya terminado;
  6. se arranca **solo el disco** con el mismo firmware y las mismas vars, `-netdev user,hostfwd=tcp::18443-:8443,hostfwd=tcp::2222-:22`, y se espera a `curl -k https://127.0.0.1:18443/api/health` (5 min);
  7. comprobaciones:
     - `POST /api/auth/login` con `admin` y la contraseña da 204 (sin cuerpo; la sesión va en la cookie);
     - por SSH con la clave:
       - `systemctl is-active nidal-server nftables systemd-networkd`;
       - `nidal --version`;
       - `hostname` coincide;
       - `passwd -S root` da `P`;
       - `nft list table inet nidal_host` contiene `policy drop`;
       - `ls /etc/ssh/ssh_host_ed25519_key`;
       - `test -s /etc/machine-id`;
       - `systemctl is-enabled unattended-upgrades.service` o el timer `apt-daily-upgrade.timer`;
       - en UEFI, `dmesg | grep -qi 'secure boot enabled'`;
     - `ssh` con la contraseña correcta falla, y entra solo al activarla en la API;
     - `nc -z 127.0.0.1` con un tercer puerto reenviado a `9999` del invitado no conecta (cortafuegos).
  8. en el caso estático, `ip -4 addr` muestra `10.0.2.15/24` y `resolvectl dns` muestra `10.0.2.3`.
- **Aceptación:** pasa en WSL en las dos combinaciones: `uefi-sb + usb + dhcp` y `bios + cdrom + static`.
- **Dependencias:** T68 y T70. **Entorno:** K (sin root: QEMU con red de usuario).

### T72. CI de la ISO

- **Archivos:** `.github/workflows/iso.yml`. Es un workflow aparte para no alargar el CI de cada push.
- **Disparadores:** `push` a `main` y PR con `paths: [iso/**, crates/nidal-installer/**, crates/nidal-server/**, packaging/**, scripts/build-iso.sh, tests/iso-install.sh, .github/workflows/iso.yml]`, más `workflow_dispatch`, `schedule` semanal y tags `v*`.
- **Jobs:**
  1. `build`: UI (como en el job `web`), `cargo build --release -p nidal-server -p nidal-cli -p nidal-installer`, `cargo deb` y `build-iso.sh` (relanza en Docker `--privileged`). Sube el artefacto `nidal-iso` (ISO + `SHA256SUMS`) con `retention-days: 7`.
  2. `install`: matriz `{uefi-sb, usb, dhcp}` y `{bios, cdrom, static}`, con `needs: build`. Activa KVM con la misma regla udev del job `e2e` e instala `qemu-system-x86 ovmf xorriso`. Lanza `tests/iso-install.sh` y, si falla, sube `install.log` y el log del arranque.
  3. `repro` (solo `schedule`): `build-iso.sh --check-repro`.
- **Aceptación:** el workflow pasa en verde y el artefacto se puede descargar.
- **Dependencias:** T71.

### T73. Publicación

- **Archivos:** `.github/workflows/iso.yml` (job `release`, `if: startsWith(github.ref, 'refs/tags/v')`, `needs: install`).
- **Contenido:**
  - descarga los artefactos de la ISO y del `.deb`;
  - `actions/attest@v4` con `subject-path` sobre la ISO y el `.deb`;
  - `gh release create "$TAG" nidal-*.iso nidal_*.deb SHA256SUMS --notes-file …`.
  - Las notas explican cómo verificar: `sha256sum -c SHA256SUMS` y `gh attestation verify nidal-<v>-amd64.iso -R <owner>/<repo>`.
  - Si el repositorio es privado, se quita el paso de attestation (no está disponible) y queda solo `SHA256SUMS` (D44).
- **Aceptación:** un tag de prueba (`v0.2.1-rc1`, release marcada como *prerelease*) publica los tres ficheros y la verificación funciona.
- **Dependencias:** T72.

### T74. Prueba manual en Hyper-V y hardware

- **Entorno:** `scripts/hyperv-test-vm.ps1 -Iso <ruta>\nidal-<v>-amd64.iso -Name nidal-iso -DiskGB 40` (Gen2, Secure Boot con `MicrosoftUEFICertificateAuthority`, 4 GB estáticos, virtualización anidada).
- **Checklist** (anotar el resultado aquí):
  1. el menú de GRUB del live aparece con Secure Boot activo y arranca solo a los 5 s;
  2. la TUI en el teclado `es`: los caracteres especiales de la contraseña se escriben bien;
  3. el disco listado es el VHDX (SCSI); el DVD no aparece como candidato;
  4. la red del "Default Switch" por DHCP muestra la IP;
  5. la confirmación exige escribir `sda`;
  6. la instalación termina; quitar el DVD (`Set-VMDvdDrive -VMName nidal-iso -Path $null`) y reiniciar;
  7. arranca el disco con Secure Boot; el login de consola muestra `Nidal: https://<ip>:8443/`;
  8. login web como `admin`, crear una VM Alpine desde ISO por URL y abrir la consola VNC (valida la virtualización anidada dentro del sistema instalado);
  9. `ssh root@<ip>` con contraseña se rechaza; con la clave entra;
  10. `nft list ruleset`, `systemctl status unattended-upgrades` y `apt-get update` funcionan con red;
  11. si hay hardware real: `dd if=nidal-….iso of=/dev/sdX bs=4M conv=fsync` (o Rufus en **modo DD**) e instalación en UEFI con Secure Boot.
- **Dependencias:** T70 (mejor con T71 ya en verde).
- **Resultado (2026-12-18, Hyper-V Gen2 con Secure Boot):** instalación completa y login web como `admin` en `https://<ip>:8443`. Salieron tres fallos, corregidos y comprobados con T71:
  - el DNS no se rellenaba desde el DHCP del live (sin resolved): ahora también se lee `/etc/resolv.conf`;
  - `umount -R /target` fallaba porque un getty del live montó `/run/credentials/...` y se propagó a `/target/run`: `/target/run` se hace privado;
  - el reinicio final se colgaba si el DVD ya se había retirado (systemctl lee del squashfs): se reinicia o apaga con `/proc/sysrq-trigger`.
  Pendientes del checklist: 8 (VM anidada), 9, 10 y 11.

### T75. Cierre

- **Archivos:** `README.md`, `README.es.md`, `Cargo.toml` (versión `0.2.1`) y este documento (estado y resultados de T62, T70 y T74).
- **README:**
  - "Instalar desde ISO": requisitos (x86_64, 2 GiB de RAM para instalar, 4 GiB o más para usar, disco de al menos 16 GiB, VT-x/AMD-V);
  - grabar el USB en modo DD;
  - verificar `SHA256SUMS` y la attestation;
  - qué borra;
  - instalación desatendida con un volumen `NIDAL-AUTO`, con el ejemplo de respuestas;
  - puertos abiertos (22 y 8443) y cómo abrir otros (editar `/etc/nftables.conf`, por ejemplo si se cambia `NIDAL_LISTEN`);
  - las actualizaciones automáticas de Debian no reinician (el kernel nuevo requiere `reboot`);
  - Nidal se actualiza con el `.deb` nuevo de la release.
- **Dependencias:** todas.

---

## 3. Seguridad (resumen verificable)

| Amenaza | Medida | Dónde se prueba |
|---|---|---|
| Contraseñas por defecto | No hay ninguna: la de root y la del admin las pone quien instala (≥ 12). En el live, todas las cuentas bloqueadas | T63, T71 (`passwd -S`, login), T69 |
| Contraseña en disco o en `ps` | Por stdin a `chpasswd` y por el entorno a `--init-only`; el log la enmascara; nada en `/etc/default/nidal` | T65 (test de que no aparece), revisión de T66 |
| SSH con contraseña | `PermitRootLogin prohibit-password`, `PasswordAuthentication no`, `KbdInteractiveAuthentication no` (salvo `ssh_password`, desde la v0.52.3) | T71 (entrar con la contraseña correcta falla) |
| Claves de host SSH repetidas entre instalaciones | Se borran al construir y se generan en la instalación (`ssh-keygen -A`) | T62 (`unsquashfs -l`), T71 |
| `machine-id` repetido | Vacío en el rootfs; systemd lo genera en el primer arranque | T62, T71 |
| Puertos expuestos | `inet nidal_host`: input DROP salvo lo, establecidas, ICMP/ICMPv6, DHCPv6 cliente, 22 y 8443; sin tocar forward ni el NAT del agente | T71 (puerto 9999 cerrado) |
| Parches de seguridad | `unattended-upgrades` con orígenes de Debian (incluido `trixie-security`), sin reinicio automático; microcódigo Intel/AMD | T71, T74 |
| Cadena de arranque manipulada | Secure Boot con shim y GRUB firmados de Debian, en la ISO y en el disco; el kernel de Debian activa *lockdown* | T66, T71 (variante `uefi-sb`), T74 |
| Borrar el disco equivocado | Excluye el medio live y los discos montados; muestra modelo, serie y particiones; exige escribir el nombre del disco; en desatendido, `wipe = true` + disco explícito + cuenta atrás de 10 s cancelable | T64, T67, T68 |
| Instalación desatendida accidental | Solo con un volumen etiquetado `NIDAL-AUTO` y un fichero válido; sin parámetro de kernel ni descarga por red | T68 |
| Instalador accesible por red | El live no lleva servicios que escuchen (sin sshd); shell de depuración solo en tty2 físico | T69 (`ss -lnt` vacío en el live) |
| ISO alterada | `SHA256SUMS` + attestation Sigstore (`actions/attest@v4`) en la release | T73 |
| Paquetes alterados al construir | apt verifica las firmas de Debian también contra snapshot.debian.org (con `check-valid-until=no` solo se desactiva la caducidad) | T62 |
| Datos de Nidal legibles | Sin cambios: `0711` en `data_dir` y `0600` en la DB, también con `--init-only` | T61 |

## 4. Pruebas: qué se prueba y dónde

| Capa | Herramienta | Qué cubre |
|---|---|---|
| Rust P (CI `check`) | `cargo test --workspace` | Respuestas y validación, parsers de lsblk/sysfs, snapshots del plan (DHCP, estática, nvme), secretos fuera de los logs, máquina de estados de la TUI y pantalla de confirmación con `TestBackend`, búsqueda de `NIDAL-AUTO`, `--init-only` |
| Loop K+R (WSL) | `tests/installer-loop.sh` | Ejecutor real sobre `/dev/loopN` y arranque del disco en OVMF SB y SeaBIOS, sin ISO |
| ISO K (CI `iso.yml` y WSL) | `tests/iso-install.sh` | Arranque del medio (USB/UEFI-SB y CD/BIOS), instalación desatendida, arranque del disco, HTTPS, login, SSH, cortafuegos, red DHCP y estática |
| Reproducibilidad (CI semanal) | `build-iso.sh --check-repro` | Igualdad bit a bit de `rootfs.squashfs`; diferencia de la ISO informada |
| Manual | Checklist de T74 | TUI real con teclado `es`, Hyper-V Gen2 + Secure Boot, VM anidada desde la web, USB en hardware real |

## 5. Riesgos

1. ~~**Bootloader del medio en live-build.**~~ **Resuelto en T69:** `grub-pc` + `grub-efi` funcionan (ISO híbrida con `grub_eltorito` y `efi.img`) y el menú se personaliza con `includes.binary/boot/grub/grub.cfg` (ver T69).
2. ~~**Postinst de shim/GRUB dentro del chroot de mmdebstrap.**~~ **No se materializó en T62:** `shim-signed` y `grub-efi-amd64-signed` se instalan sin problema en el chroot de mmdebstrap.
3. **`grub-cloud-amd64` es "para imágenes cloud"**. Deduce el disco BIOS con un `sed` (vale para `sda3`, `vda3` y `nvme0n1p3`, pero no para md/LVM, que no se usan). Trae un `/etc/default/grub` con consola serie. *Mitigación:* la disposición fija de D38, el override en `grub.d/50-nidal.cfg` y la comprobación de los dos arranques en T66/T71. Plan B: `grub-efi-amd64` más un `grub-install --target=i386-pc` propio (pierde la reinstalación BIOS automática al actualizar).
4. **Transición de la CA UEFI de Microsoft (2011 → 2023) y revocaciones SBAT.** Un firmware sin la CA 2023 no arrancará shims nuevos firmados solo con ella, y un dbx muy actualizado puede revocar un shim viejo. *Mitigación:* el snapshot va al último *point release* de trixie, hay prueba con OVMF `ms` en CI y en Hyper-V, y el README documenta "desactivar Secure Boot" como salida. No se firma nada propio.
5. **Pérdida de xattrs/capacidades** si se usa la salida squashfs de mmdebstrap. *Mitigación:* directorio + `mksquashfs` (D43). Verificado en T62: `mksquashfs`/`unsquashfs` conservan `security.capability` (comprobado con `setcap`+`getcap`) y respetan `SOURCE_DATE_EPOCH` del entorno (resultado de la reproducibilidad en la sección de estado).
6. **Construir en WSL:** live-build necesita un trixie con privilegios y un directorio de trabajo en ext4. *Mitigación:* Docker `--privileged` y `$HOME/nidal-iso-build` (nunca `/mnt/c`). En CI, el mismo contenedor.
7. **snapshot.debian.org lento o con límites.** *Mitigación:* caché de live-build y de mmdebstrap (`--skip=cleanup/apt/cache` + reutilizar `$WORK/cache`), sin construcciones en paralelo y `NIDAL_MIRROR=deb.debian.org` en desarrollo.
8. **Tiempo y disco en CI:** construir la ISO (estimado en 15–25 min) y dos instalaciones (unos 10 min cada una) en runners con unos 14 GB libres. *Mitigación:* workflow aparte con filtro de rutas y artefactos de 7 días.
9. **Tamaño:** se estiman 700–900 MB (kernel y firmware van dos veces, en el live y en el destino). *Mitigación:* `--apt-recommends false`, lista corta de firmware y xz. Límite duro de 1,5 GiB.
10. **Teclado:** si la contraseña se teclea con una distribución distinta de la que se usará después, el login falla. *Mitigación:* el teclado es la primera pantalla, se aplica al momento en el live y la contraseña se pide dos veces. El README recomienda ASCII.
11. **Hardware variado:** RAID por hardware o fakeRAID, multipath, discos 4Kn y NICs sin firmware libre. *Mitigación:* lista de firmware común. Fuera de alcance: RAID software, multipath e iSCSI.
12. **Sin enlace de red en el arranque:** `systemd-networkd-wait-online` retrasa unos 2 min `nidal-server` (`After=network-online.target`). Se acepta y se documenta.
13. **Hyper-V arranca otra vez el DVD tras instalar** (`FirstBootDevice`). *Mitigación:* la pantalla final y T74 indican quitar el medio.
14. **Grabadores de USB:** Rufus en modo ISO o Ventoy pueden romper el arranque híbrido o Secure Boot. *Mitigación:* el README pide `dd`, Etcher o Rufus en modo DD. Ventoy no se soporta.
15. **`/etc/default/nidal` modificado por el instalador:** es un conffile, así que una actualización del `.deb` que cambie la plantilla preguntará por el fichero. Se acepta porque la plantilla cambia poco. La alternativa es un *drop-in* de systemd.
16. **La attestation exige un repositorio público** (o Enterprise Cloud). *Mitigación:* D44.

## 6. Qué se puede probar dónde

| Entorno | Tareas |
|---|---|
| P (cualquier Linux/WSL, CI `check`) | T61, T63, T64, T65, la lógica de T67 y T68 |
| D (trixie en Docker privilegiado, en WSL o CI) | T60, T62, T69, T70 |
| K + R + H (WSL como root) | T66 (`installer-loop.sh`) |
| K (WSL o CI con KVM) | T69 (arranque del medio), T71, T72 |
| Manual (Hyper-V y hardware) | T67 en la ISO real, T74 |

## 7. Decisiones (aceptadas el 2026-12-17 tal como se recomiendan)

- **D34. Base de la ISO.** Recomendado: **live-build para el entorno del instalador + rootfs propio (mmdebstrap → squashfs) que se vuelca al disco**. live-build resuelve lo difícil: ISO híbrida BIOS/UEFI con shim y GRUB firmados. El rootfs aparte deja el destino limpio (sin `live-boot`, sin el instalador y con el kernel dentro). Descartados:
  - **debian-installer con preseed:** su interfaz newt choca con la TUI ratatui que fija el roadmap, y el preseed es frágil;
  - **solo live-build copiando el propio sistema live** (estilo Calamares): hay que purgar los paquetes live, recuperar el kernel desde el medio y limpiar la identidad, y el live arrancaría `nidal-server`;
  - **debootstrap + ISO a mano con xorriso:** obliga a montar a mano la imagen EFI con shim y el GRUB de CD.
- **D35. Paquetes offline o red.** Recomendado: **sistema destino preinstalado en el squashfs, sin repositorio local y sin red**. Solo `grub-cloud-amd64` va como `.deb` suelto. Alternativa: un repositorio apt en la ISO con debootstrap en la instalación (más lento, más piezas y el mismo resultado).
- **D36. Secure Boot.** Recomendado: shim y GRUB firmados de Debian en el medio y en el disco, sin claves propias ni MOK. Funciona con la plantilla `MicrosoftUEFICertificateAuthority` de Hyper-V y con firmwares que confían en la CA UEFI de terceros de Microsoft.
- **D37. GRUB en el disco.** Recomendado: **`grub-cloud-amd64`**: BIOS y UEFI a la vez, ruta extraíble sin NVRAM y reinstalación automática en cada actualización. Alternativa: `grub-pc` o `grub-efi-amd64` según el modo en que arrancó el instalador (el disco solo arranca en ese modo y hay que llevar los dos juegos de paquetes).
- **D38. Particionado.** Recomendado: GPT con BIOS boot de 1 MiB, ESP de 512 MiB y ext4 en todo lo demás. Sin swap y sin LVM; `/var/lib/nidal` en la raíz. LVM-thin (Fase 3) irá sobre discos adicionales, y en la Fase 3 se valorará una opción del instalador para reservar espacio. Alternativa: raíz en LVM con espacio libre para el *thin pool* (resta sitio hoy al pool de directorio, que es el único que existe, y añade `lvm2` al arranque).
- **D39. Credenciales.** Recomendado: una contraseña para root y admin (≥ 12), SSH solo con clave y admin creado con `--init-only`. Alternativa: dos contraseñas distintas (más pantallas y más que recordar, con poca ganancia porque la consola requiere acceso físico). Otra alternativa: un usuario Unix con sudo (más superficie y más decisiones).
- **D40. Red.** Recomendado: networkd + resolved, una interfaz, DHCP (IPv4 e IPv6) o IPv4 estática con IPv6 por RA. Sin bonds, VLANs ni bridges del host.
- **D41. Modo desatendido.** Recomendado: TOML en un volumen etiquetado `NIDAL-AUTO`, con `wipe = true` y disco explícitos y cuenta atrás cancelable. Sin parámetro de kernel ni respuestas por HTTP (se pueden añadir después).
- **D42. Verificación en CI.** Recomendado: matriz `uefi-sb + usb + dhcp` y `bios + cdrom + static`. Arranque del disco solo y comprobaciones por HTTPS (health y login) y por SSH. Las cuatro combinaciones completas no aportan apenas más y duplican el tiempo.
- **D43. Reproducibilidad.** Recomendado:
  - snapshot.debian.org fijado en `iso/snapshot.env`, `SOURCE_DATE_EPOCH` del commit e imagen `debian:trixie-<fecha>`;
  - rootfs como directorio + `mksquashfs` (conserva xattrs);
  - igualdad bit a bit **obligatoria para `rootfs.squashfs`** e informativa para la ISO completa (live-build es reproducible en la práctica, pero no se garantiza por versión).
- **D44. Integridad y publicación.** Recomendado: release de GitHub por tag con ISO, `.deb` y `SHA256SUMS` + attestation Sigstore (`actions/attest@v4`). Si el repo es privado, solo `SHA256SUMS`. Firma GPG con clave propia, fuera (gestión de claves).
- **D45. Tamaño.** Recomendado: objetivo ≤ 1 GiB y límite duro de 1,5 GiB en CI.
- **D46. Firmware.** Recomendado: `non-free-firmware` con una lista corta (`firmware-misc-nonfree`, `-realtek`, `-bnx2`, `-bnx2x` y microcódigo Intel/AMD) en el live y en el destino. Alternativa: `--firmware-chroot true` (todo el firmware, varios cientos de MB).
- **D47. Actualizaciones automáticas.** Recomendado: `unattended-upgrades` con los orígenes por defecto de Debian y sin reinicio automático. Nidal no se actualiza solo: no hay repositorio apt propio.
- **D48. Cortafuegos.** Recomendado: tabla propia `inet nidal_host` con input DROP salvo 22 y 8443 (más lo, establecidas, ICMP y DHCPv6), sin `flush ruleset` y sin tocar forward ni la tabla `ip nidal` del agente. Las VMs no llegan a los puertos del host.
- **D49. Entorno de construcción.** Recomendado: siempre trixie; en WSL y CI, Docker `--privileged` con la imagen fechada. Alternativa: live-build de Ubuntu (es otro fork, descartado).
- **D50. Versión.** Recomendado: **0.2.1**. Esta línea es empaquetado y solo añade `--init-only` al servidor, y los minors siguen asociados a las fases. Alternativa: 0.3.0 si se prefiere semver estricto por la funcionalidad nueva.
- **D51. Teclado, zona y locale.** Recomendado: lista cerrada de distribuciones de teclado, zonas de `zone1970.tab` + UTC y locale `C.UTF-8`, sin paquete `locales`.
- **D52. Acceso al entorno live.** Recomendado: sin servicios de red, cuentas bloqueadas y shell de root con autologin solo en tty2 para depurar. Quien tiene el teclado físico puede borrar el disco de todos modos.

## 8. Fuera de alcance a propósito

- ZFS, RAID software (mdadm), cifrado de disco (LUKS), LVM y LVM-thin en el instalador (D38), y particionado manual o elegir varios discos.
- Instalación por red (PXE/iPXE), respuestas por HTTP o en el parámetro de kernel (D41), e imagen "netinst".
- Repositorio apt propio de Nidal y actualizaciones automáticas de Nidal (D47).
- Firma propia de la ISO con GPG, claves MOK y kernel o GRUB propios firmados (D36, D44).
- Bonds, VLANs, bridge del host para VMs en la LAN, wifi e IPv6 estática (D40).
- Usuario Unix no root, varios usuarios de la web y RBAC (Fase 3).
- Proxy apt o mirror local durante la instalación (no hace falta, es offline).
- Internacionalización del instalador: solo español, igual que la UI.
- Instalación sobre un Debian existente desde la ISO: para eso está el `.deb`.
- Arquitecturas distintas de x86_64 (no-objetivo 1.2).
- Superponer capas squashfs para no duplicar el kernel y el firmware del live y del destino. Ahorraría unos 300 MB, pero obliga a salir de live-build. Se puede valorar si D45 se incumple.
- Tests automáticos de la TUI interactiva en la ISO (se cubre la lógica con tests y el resto con el checklist de T74).

---

URLs consultadas:
- https://manpages.debian.org/trixie/live-build/lb_config.1.en.html
- https://live-team.pages.debian.net/live-manual/html/live-manual/customizing-contents.en.html
- https://manpages.debian.org/trixie/mmdebstrap/mmdebstrap.1.en.html
- https://packages.debian.org/trixie/grub-cloud-amd64
- https://sources.debian.org/src/grub-cloud/trixie/debian/grub-cloud-amd64.postinst/
- https://sources.debian.org/src/grub-cloud/0.1.1/etc-default-amd64/grub/
- https://packages.debian.org/trixie/firmware-misc-nonfree
- https://packages.debian.org/trixie/systemd-networkd (no existe: networkd va dentro de `systemd`)
- https://packages.ubuntu.com/noble/all/ovmf/filelist
- https://snapshot.debian.org/
- https://docs.rs/crate/ratatui/latest y https://docs.rs/ratatui/latest/ratatui/
- https://github.com/actions/attest y https://github.com/actions/attest-build-provenance

