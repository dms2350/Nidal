#!/usr/bin/env bash
# T00: comprueba que el host soporta lo que necesita Nidal (Fase 1).
# Ejecutar como root: sudo bash scripts/check-env.sh [data-dir] [run-dir]
set -u

DATA_DIR="${1:-/var/lib/nidal-dev}"
RUN_DIR="${2:-/run/nidal}"
fail=0

ok() { printf '  [ok]    %s\n' "$1"; }
bad() { printf '  [FALLO] %s\n         -> %s\n' "$1" "$2"; fail=1; }
warn() { printf '  [aviso] %s\n' "$1"; }

[ "$(id -u)" -eq 0 ] || { echo "Ejecutar como root (sudo bash $0)"; exit 2; }

echo "1. systemd"
if [ "$(ps -p 1 -o comm= 2>/dev/null)" = systemd ]; then
  state="$(systemctl is-system-running 2>/dev/null || true)"
  case "$state" in
    running | degraded) ok "systemd es PID 1 (estado: $state)" ;;
    *) bad "systemd es PID 1 pero el estado es '$state'" "esperar al arranque o revisar 'systemctl --failed'" ;;
  esac
else
  bad "PID 1 no es systemd" "en WSL: añadir '[boot]\\nsystemd=true' a /etc/wsl.conf y ejecutar 'wsl --shutdown'; si no es posible, tarea T09b"
fi

echo "2. KVM"
if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then ok "/dev/kvm legible y escribible"; else bad "/dev/kvm no accesible" "activar virtualización anidada o añadir el usuario al grupo kvm"; fi

echo "3. bridge"
if ip link add nidalchk0 type bridge 2>/dev/null; then ip link del nidalchk0; ok "se pueden crear bridges"; else bad "no se puede crear un bridge" "falta el módulo bridge en el kernel o CAP_NET_ADMIN"; fi

echo "4. tun/tap"
if ip tuntap add mode tap nidalchk1 2>/dev/null; then ip link del nidalchk1; ok "se pueden crear taps"; else bad "no se puede crear un tap" "falta el módulo tun (/dev/net/tun)"; fi

echo "5. nftables"
if command -v nft >/dev/null 2>&1 && nft list ruleset >/dev/null 2>&1; then ok "nft instalado y nf_tables disponible"; else bad "nft no funciona" "instalar el paquete nftables y comprobar nf_tables en el kernel"; fi

echo "6. binarios y firmware"
for cmd in qemu-system-x86_64 qemu-img swtpm xorriso; do
  case "$cmd" in xorriso) v="-version" ;; *) v="--version" ;; esac
  if command -v "$cmd" >/dev/null 2>&1; then ok "$cmd: $("$cmd" $v 2>&1 | head -n1)"; else bad "falta $cmd" "apt install qemu-system-x86 qemu-utils swtpm xorriso"; fi
done
if command -v cc >/dev/null 2>&1; then ok "compilador de C: $(cc --version | head -n1)"; else bad "falta un compilador de C (Rust lo usa para enlazar)" "apt install build-essential"; fi
if [ -x /usr/libexec/virtiofsd ]; then ok "virtiofsd"; else bad "falta virtiofsd (carpetas compartidas)" "apt install virtiofsd"; fi
if command -v lxc-start >/dev/null && command -v nbd-client >/dev/null && command -v apparmor_parser >/dev/null; then ok "LXC (contenedores)"; else bad "falta LXC (contenedores)" "apt install lxc lxcfs uidmap apparmor nbd-client"; fi
for f in /usr/share/OVMF/OVMF_{CODE_4M,VARS_4M,CODE_4M.secboot,VARS_4M.ms}.fd; do
  if [ -f "$f" ]; then ok "$f"; else bad "falta $f" "apt install ovmf"; fi
done

echo "7. sistema de archivos de data-dir y run-dir"
for d in "$DATA_DIR" "$RUN_DIR"; do
  p="$d"
  while [ ! -e "$p" ]; do p="$(dirname "$p")"; done
  t="$(stat -f -c %T "$p")"
  case "$t" in
    v9fs | 9p | drvfs | fuseblk) bad "$d está en un sistema de archivos '$t'" "usar ext4 o tmpfs (nada bajo /mnt/c): fallan sockets Unix y SQLite" ;;
    *) ok "$d en '$t'" ;;
  esac
done

echo "8. modo de red de WSL"
if command -v wslinfo >/dev/null 2>&1 && [ "$(wslinfo --networking-mode 2>/dev/null)" = mirrored ]; then
  warn "networking-mode=mirrored: bridge + NAT no está probado"
else
  ok "networking-mode no es mirrored"
fi

echo "9. política FORWARD"
if nft list ruleset 2>/dev/null | grep -Eq 'hook forward.*policy drop'; then
  warn "política FORWARD DROP en nft (típico de Docker): puede cortar la salida de las VMs"
elif command -v iptables >/dev/null 2>&1 && iptables -S FORWARD 2>/dev/null | grep -q '^-P FORWARD DROP'; then
  warn "iptables FORWARD DROP (típico de Docker): Nidal añade las reglas del bridge solo (necesita iptables)"
else
  ok "sin política FORWARD DROP"
fi

echo "10. herramientas de desarrollo (solo avisos)"
# Node solo hace falta para compilar la UI (web/); con nvm no está en el PATH de root.
node_v="$(command -v node >/dev/null 2>&1 && node -v || { [ -n "${SUDO_USER:-}" ] && sudo -u "$SUDO_USER" bash -c '. "$HOME/.nvm/nvm.sh" >/dev/null 2>&1 && node -v' 2>/dev/null; } || true)"
if [ -n "$node_v" ] && [ "$(printf '%s\n' "22.17" "${node_v#v}" | sort -V | head -n1)" = "22.17" ]; then
  ok "node $node_v (>= 22.17)"
else
  warn "node >= 22.17 no encontrado (solo para compilar la UI): nvm install 24"
fi
if command -v npm >/dev/null 2>&1 || { [ -n "${SUDO_USER:-}" ] && sudo -u "$SUDO_USER" bash -c '. "$HOME/.nvm/nvm.sh" >/dev/null 2>&1 && npm -v' >/dev/null 2>&1; }; then ok "npm"; else warn "falta npm (con Node vía nvm)"; fi
if command -v nc >/dev/null 2>&1 && nc -h 2>&1 | grep -Eq -- '-[A-Za-z0-9]*U'; then ok "nc con soporte de sockets Unix (-U)"; else warn "falta nc con -U (apt install netcat-openbsd); lo usan los e2e"; fi
if command -v jq >/dev/null 2>&1; then ok "jq"; else warn "falta jq (apt install jq); lo usan los e2e"; fi
if command -v iptables >/dev/null 2>&1; then ok "iptables"; else warn "falta iptables: sin él Nidal no puede arreglar un FORWARD DROP de Docker"; fi


echo "11. construcción y prueba de la ISO (solo avisos; docs/iso-plan.md)"
if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then ok "docker (el daemon responde)"; else warn "docker no disponible o sin permisos: build-iso.sh lo necesita fuera de un trixie (apt install docker.io)"; fi
for cmd in mksquashfs unsquashfs sfdisk mkfs.vfat qemu-system-x86_64; do
  if command -v "$cmd" >/dev/null 2>&1; then ok "$cmd"; else warn "falta $cmd (squashfs-tools, fdisk, dosfstools, qemu-system-x86)"; fi
done
for f in OVMF_CODE_4M.secboot.fd OVMF_VARS_4M.ms.fd; do
  if [ -f "/usr/share/OVMF/$f" ]; then ok "/usr/share/OVMF/$f"; else warn "falta /usr/share/OVMF/$f (apt install ovmf): sin él no hay pruebas con Secure Boot"; fi
done
echo
if [ "$fail" -eq 0 ]; then echo "Entorno OK"; else echo "Entorno con fallos"; fi
exit "$fail"
