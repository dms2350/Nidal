#!/usr/bin/env bash
# T66: instala con nidal-installer en un disco loop y lo arranca de verdad en QEMU/KVM, con
# OVMF Secure Boot (shim firmado + claves de Microsoft) y con SeaBIOS. No necesita la ISO.
#
#   sudo tests/installer-loop.sh --media <dir con nidal/rootfs.squashfs y nidal/debs> \
#        --installer <nidal-installer> [--only uefi-sb|bios] [--keep]
#
# Requiere root (losetup, mount), /dev/kvm, qemu-system-x86_64, qemu-img, ovmf, curl y ssh.
# El directorio de trabajo va en /var/tmp (ext4), nunca bajo /mnt.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MEDIA="" INSTALLER="" ONLY="" KEEP=0
SSH_PORT="${SSH_PORT:-2222}" HTTPS_PORT="${HTTPS_PORT:-18443}"
OVMF=/usr/share/OVMF
while [ $# -gt 0 ]; do
  case "$1" in
    --media) MEDIA="$2"; shift 2 ;;
    --installer) INSTALLER="$2"; shift 2 ;;
    --only) ONLY="$2"; shift 2 ;;
    --keep) KEEP=1; shift ;;
    *) echo "opción desconocida: $1" >&2; exit 2 ;;
  esac
done
[ "$(id -u)" -eq 0 ] || { echo "ejecutar como root" >&2; exit 2; }
[ -f "$MEDIA/nidal/rootfs.squashfs" ] && [ -x "$INSTALLER" ] || { echo "faltan --media y --installer" >&2; exit 2; }
for t in losetup sfdisk wipefs mkfs.vfat mkfs.ext4 unsquashfs blkid qemu-system-x86_64 qemu-img ssh ssh-keygen curl; do
  command -v "$t" >/dev/null || { echo "falta $t" >&2; exit 2; }
done
for f in "$OVMF/OVMF_CODE_4M.secboot.fd" "$OVMF/OVMF_VARS_4M.ms.fd" /dev/kvm; do
  [ -e "$f" ] || { echo "falta $f" >&2; exit 2; }
done
MEDIA="$(realpath "$MEDIA")" INSTALLER="$(realpath "$INSTALLER")"

log() { printf '[loop] %s\n' "$*"; }
fail() { log "FALLO: $*"; exit 1; }

WORK="$(mktemp -d /var/tmp/nidal-loop.XXXXXX)"
LOOP="" PIDFILE="$WORK/qemu.pid"
stop_vm() {
  [ -f "$PIDFILE" ] || return 0
  local p; p="$(cat "$PIDFILE")"
  kill "$p" 2>/dev/null || true
  for _ in $(seq 50); do kill -0 "$p" 2>/dev/null || break; sleep 0.2; done
  kill -9 "$p" 2>/dev/null || true
  rm -f "$PIDFILE"
}
cleanup() {
  code=$?
  stop_vm
  mountpoint -q "$WORK/mnt" 2>/dev/null && umount "$WORK/mnt" || true
  findmnt -rn -o TARGET | grep -q '^/target' && umount -R /target || true
  [ -z "$LOOP" ] || losetup -d "$LOOP" 2>/dev/null || true
  if [ "$code" -ne 0 ]; then
    log "--- conservado $WORK (logs) ---"
    tail -n 30 "$WORK"/serial-*.log 2>/dev/null || true
  elif [ "$KEEP" -eq 0 ]; then
    rm -rf "$WORK"
  fi
  rmdir /target 2>/dev/null || true
  exit "$code"
}
trap cleanup EXIT

# --- respuestas: la del fixture, con clave SSH efímera y el nombre de interfaz que tendrá QEMU ---
ssh-keygen -q -t ed25519 -N '' -C nidal-loop -f "$WORK/key"
PW="$(sed -n 's/^password = "\(.*\)"/\1/p' "$REPO/tests/fixtures/answers-dhcp.toml")"
{
  sed -e '/^ssh_authorized_keys/d' -e '/^\[network\]/,$d' "$REPO/tests/fixtures/answers-dhcp.toml"
  echo "ssh_authorized_keys = [\"$(cat "$WORK/key.pub")\"]"
  printf '[network]\ninterface = "enp1s0"\nmode = "dhcp"\n'
} >"$WORK/answers.toml"

# --- 1. instalación sobre un disco loop ---
truncate -s 20G "$WORK/disk.img"
LOOP="$(losetup -fP --show "$WORK/disk.img")"
log "instalando en $LOOP"
T0=$(date +%s)
"$INSTALLER" --answers "$WORK/answers.toml" --disk "$LOOP" --media "$MEDIA" | tee "$WORK/install.out" | tail -n 5
grep -q '^NIDAL-INSTALL-OK' "$WORK/install.out" || fail "la instalación no terminó bien (ver /tmp/nidal-installer.log)"
log "instalación: $(($(date +%s) - T0)) s"
! findmnt -rn -o TARGET | grep -q '^/target' || fail "/target sigue montado"

# --- 2. la contraseña no está en el disco instalado ni en el registro ---
mkdir "$WORK/mnt" && mount -o ro "${LOOP}p3" "$WORK/mnt"
if grep -rlF --exclude-dir=proc --exclude-dir=sys -e "$PW" "$WORK/mnt" /tmp/nidal-installer.log 2>/dev/null; then
  fail "la contraseña aparece en claro en el disco o en el registro"
fi
for f in etc/ssh/ssh_host_ed25519_key root/.ssh/authorized_keys etc/fstab etc/systemd/network/10-nidal.network; do
  [ -s "$WORK/mnt/$f" ] || fail "falta $f en el disco instalado"
done
grep -q '^NIDAL_TLS_SAN=nidal-ci.lan' "$WORK/mnt/etc/default/nidal" || fail "falta NIDAL_TLS_SAN"
umount "$WORK/mnt"
losetup -d "$LOOP"; LOOP=""
log "sin la contraseña en el disco: ok"

# --- 3. arranque real del disco ---
SSH=(ssh -p "$SSH_PORT" -i "$WORK/key" -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=3 -o LogLevel=ERROR root@127.0.0.1)
printf '{"username":"admin","password":"%s"}' "$PW" >"$WORK/login.json"; chmod 600 "$WORK/login.json"

boot_and_check() {
  local variant="$1" ovl="$WORK/ovl-$1.qcow2" serial="$WORK/serial-$1.log" fw=()
  qemu-img create -q -f qcow2 -b "$WORK/disk.img" -F raw "$ovl"
  case "$variant" in
    uefi-sb)
      cp "$OVMF/OVMF_VARS_4M.ms.fd" "$WORK/vars-$variant.fd"
      fw=(-machine q35,smm=on,accel=kvm
        -global driver=cfi.pflash01,property=secure,value=on
        -drive "if=pflash,format=raw,unit=0,file=$OVMF/OVMF_CODE_4M.secboot.fd,readonly=on"
        -drive "if=pflash,format=raw,unit=1,file=$WORK/vars-$variant.fd") ;;
    bios) fw=(-machine q35,accel=kvm) ;;
  esac
  log "[$variant] arrancando"
  local t0; t0=$(date +%s)
  qemu-system-x86_64 "${fw[@]}" -cpu host -smp 2 -m 2048 -display none -serial "file:$serial" \
    -drive "file=$ovl,if=none,id=d0,format=qcow2" -device virtio-blk-pci,drive=d0,serial=nidaltest \
    -device pcie-root-port,id=rp1,chassis=1,slot=1 -device virtio-net-pci,netdev=n0,bus=rp1 \
    -netdev "user,id=n0,hostfwd=tcp::$SSH_PORT-:22,hostfwd=tcp::$HTTPS_PORT-:8443" \
    -daemonize -pidfile "$PIDFILE"
  for i in $(seq 120); do
    "${SSH[@]}" true 2>/dev/null && break
    kill -0 "$(cat "$PIDFILE")" 2>/dev/null || fail "[$variant] QEMU terminó"
    [ "$i" -lt 120 ] || fail "[$variant] ssh no responde en 4 min"
    sleep 2
  done
  log "[$variant] ssh en $(($(date +%s) - t0)) s"
  for i in $(seq 90); do
    curl -ks "https://127.0.0.1:$HTTPS_PORT/api/health" -o /dev/null -f && break
    [ "$i" -lt 90 ] || { "${SSH[@]}" 'systemctl status nidal-server --no-pager -l | tail -n 20'; fail "[$variant] https no responde"; }
    sleep 2
  done
  log "[$variant] https en $(($(date +%s) - t0)) s"
  local code
  code="$(curl -ks -o /dev/null -w '%{http_code}' -X POST -H 'content-type: application/json' \
    --data @"$WORK/login.json" "https://127.0.0.1:$HTTPS_PORT/api/auth/login")"
  case "$code" in 200 | 204) ;; *) fail "[$variant] login admin: HTTP $code" ;; esac
  "${SSH[@]}" 'systemctl is-active nidal-server nftables systemd-networkd systemd-resolved' | sort -u | grep -qx active \
    || fail "[$variant] servicios inactivos"
  [ "$("${SSH[@]}" hostname)" = nidal-ci.lan ] || fail "[$variant] hostname"
  [ "$("${SSH[@]}" 'passwd -S root | cut -d" " -f2')" = P ] || fail "[$variant] root sin contraseña"
  "${SSH[@]}" 'nft list table inet nidal_host' | grep -q 'policy drop' || fail "[$variant] cortafuegos"
  "${SSH[@]}" 'test -s /etc/machine-id' || fail "[$variant] machine-id"
  if [ "$variant" = uefi-sb ]; then
    "${SSH[@]}" "dmesg | grep -qi 'secure boot enabled'" || fail "[$variant] Secure Boot no activo en el kernel"
    log "[$variant] kernel: $("${SSH[@]}" "dmesg | grep -i 'secure boot enabled' | head -n1")"
  else
    "${SSH[@]}" '! test -d /sys/firmware/efi' || fail "[$variant] arrancó por UEFI, no por BIOS"
  fi
  if ssh -p "$SSH_PORT" -o PreferredAuthentications=password -o PubkeyAuthentication=no -o BatchMode=yes \
    -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 root@127.0.0.1 true 2>/dev/null; then
    fail "[$variant] ssh con contraseña aceptado"
  fi
  log "[$variant] OK"
  stop_vm
}

for v in uefi-sb bios; do
  [ -z "$ONLY" ] || [ "$ONLY" = "$v" ] || continue
  boot_and_check "$v"
done
log "TODO OK"
