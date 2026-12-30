#!/usr/bin/env bash
# T17: test E2E de la Fase 1 (entregable: `nidal vm create` y SSH en menos de MAX_SECS).
# Requiere root, KVM, systemd y la imagen debian-13 ya descargada (scripts/fetch-image.sh).
# Uso: sudo -E bash tests/e2e-fase1.sh
# Variables: MAX_SECS (15), IMAGES_DIR (/var/lib/nidal-dev/images), NIDAL_SERVER_BIN, NIDAL_BIN.
# El script arranca y reinicia su propio nidal-server sobre un directorio de datos temporal.
set -euo pipefail

MAX_SECS="${MAX_SECS:-15}"
IMAGES_DIR="${IMAGES_DIR:-/var/lib/nidal-dev/images}"
SERVER_BIN="${NIDAL_SERVER_BIN:-target/debug/nidal-server}"
CLI_BIN="${NIDAL_BIN:-target/debug/nidal}"
PORT=18443
SERVER_URL="https://localhost:$PORT"

[ "$(id -u)" -eq 0 ] || { echo "ejecutar como root" >&2; exit 2; }
[ -f "$IMAGES_DIR/debian-13.qcow2" ] || { echo "falta $IMAGES_DIR/debian-13.qcow2 (scripts/fetch-image.sh)" >&2; exit 2; }

WORK="$(mktemp -d /var/lib/nidal-e2e.XXXXXX)"
RUN_DIR="/run/nidal-e2e"
ln -s "$IMAGES_DIR" "$WORK/images"
ssh-keygen -q -t ed25519 -N '' -f "$WORK/key"
export NIDAL_CONFIG="$WORK/cli.json"
export NIDAL_ADMIN_PASSWORD="e2e-$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')"
export NIDAL_PASSWORD="$NIDAL_ADMIN_PASSWORD"
VM_USER=nidal

# shellcheck source=tests/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
SHARE="$(mktemp -d /srv/nidal-e2e.XXXXXX)"
trap 'code=$?; set +e; rm -rf --one-file-system "$SHARE"; (exit "$code"); cleanup' EXIT

ssh_vm() {
  ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
    -o ConnectTimeout=1 -o BatchMode=yes -i "$WORK/key" "$VM_USER@$IP" "$@"
}

wait_ssh() { # wait_ssh <t0> <max>: imprime los segundos hasta que SSH responde
  local t0=$1 max=$2
  while ! ssh_vm true 2>/dev/null; do
    elapsed=$(echo "$(now) - $t0" | bc -l)
    [ "$(echo "$elapsed > $max" | bc -l)" -eq 0 ] || return 1
    sleep 0.2
  done
  echo "$(now) - $t0" | bc -l
}

log "1. servidor"
start_server
log "2. login"
nidal login --server "$SERVER_URL" --ca-cert "$WORK/tls/ca.pem"

log "3. vm create"
t0=$(now)
out="$(nidal vm create --image debian-13 --cpu 2 --ram 2048 --name e2e --ssh-key "$WORK/key.pub" --no-guest-agent)"
echo "$out"
IP="$(echo "$out" | grep -o 'ip=[0-9.]*' | cut -d= -f2)"
[ -n "$IP" ] || fail "no se obtuvo la IP"

log "4. espera de SSH (máx. $MAX_SECS s)"
secs="$(wait_ssh "$t0" "$MAX_SECS")" || fail "SSH no respondió en $MAX_SECS s"
printf '[e2e] 5. SSH listo en %.2f s (límite %s s)\n' "$secs" "$MAX_SECS"

log "6. salida a Internet"
ssh_vm getent hosts deb.debian.org >/dev/null || fail "la VM no resuelve deb.debian.org"

log "6b. cortafuegos de la VM"
TOKEN="$(sed -n 's/.*"token": *"\([^"]*\)".*/\1/p' "$NIDAL_CONFIG")"
fw() {
  curl -fsS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
    -X PUT -d "$1" "$SERVER_URL/api/instances/e2e/firewall" >/dev/null
}
fw '{"enabled": true, "rules": [{"action": "accept", "proto": "icmp"}]}'
! ssh_vm true 2>/dev/null || fail "SSH entra con el cortafuegos sin regla para el 22"
ping -c1 -W2 "$IP" >/dev/null || fail "el ping permitido no pasa"
fw '{"enabled": true, "rules": [{"action": "accept", "proto": "tcp", "port": "22"}]}'
wait_ssh "$(now)" 10 >/dev/null || fail "SSH no entra con el 22 permitido"
ssh_vm getent hosts deb.debian.org >/dev/null || fail "con cortafuegos la VM no sale a Internet"
# Reglas de salida: un puerto bloqueado, y después solo lo permitido (la sesión SSH sigue entrando).
SSH_IN='{"action": "accept", "proto": "tcp", "port": "22"}'
vm_out() { ssh_vm "timeout 5 bash -c '</dev/tcp/deb.debian.org/$1'" 2>/dev/null; }
vm_out 80 && vm_out 443 || fail "la VM no llega a deb.debian.org por el 80 y el 443"
fw "{\"enabled\": true, \"rules\": [$SSH_IN, {\"direction\": \"out\", \"action\": \"drop\", \"proto\": \"tcp\", \"port\": \"80\"}]}"
! vm_out 80 || fail "la VM sale por el 80 bloqueado"
vm_out 443 || fail "bloquear el 80 de salida corta también el 443"
fw "{\"enabled\": true, \"rules\": [$SSH_IN, {\"direction\": \"out\", \"action\": \"accept\", \"proto\": \"udp\", \"port\": \"53\"}, {\"direction\": \"out\", \"action\": \"accept\", \"proto\": \"tcp\", \"port\": \"80\"}, {\"direction\": \"out\", \"action\": \"drop\", \"proto\": \"any\"}]}"
ssh_vm true || fail "SSH no entra con la salida cerrada"
vm_out 80 || fail "la VM no sale por el 80 permitido"
! vm_out 443 || fail "la VM sale por el 443 con la salida cerrada"
fw '{"enabled": false, "rules": []}'

log "7. el servidor cae y la VM sigue"
up1="$(ssh_vm cut -d. -f1 /proc/uptime)"
kill -TERM "$SERVER_PID"; wait "$SERVER_PID" || true; SERVER_PID=""
ssh_vm true || fail "SSH dejó de responder al caer el servidor"
start_server
nidal vm list | tee "$WORK/list.txt"
grep -q 'e2e .*running' "$WORK/list.txt" || fail "la VM no figura como running"
up2="$(ssh_vm cut -d. -f1 /proc/uptime)"
[ "$up2" -ge "$up1" ] || fail "la VM se reinició (uptime $up1 -> $up2)"

log "7b. reset y reboot"
boot_id() { ssh_vm cat /proc/sys/kernel/random/boot_id; }
qemu_pid() { systemctl show -P MainPID "nidal-vm-$(ls "$WORK/instances")"; }
api() {
  curl -fsS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
    -X "$1" "$SERVER_URL/api/instances/e2e$2" "${@:3}" >/dev/null
}
# Espera a que la VM responda con un arranque distinto de $1.
rebooted() {
  for _ in $(seq 30); do
    id="$(boot_id 2>/dev/null || true)"
    [ -n "$id" ] && [ "$id" != "$1" ] && return 0
    sleep 1
  done
  return 1
}
b1="$(boot_id)"; p1="$(qemu_pid)"
api PATCH "" -d '{"vcpus": 1}'
ssh_vm sudo sync # es un corte en seco: lo que no esté en el disco se pierde, también las claves de SSH recién creadas
api POST /reset
rebooted "$b1" || fail "la VM no volvió tras reset"
[ "$(qemu_pid)" = "$p1" ] || fail "reset cambió el proceso de QEMU"
[ "$(ssh_vm nproc)" = 2 ] || fail "reset aplicó un cambio pendiente"
b2="$(boot_id)"
nidal vm reboot e2e
rebooted "$b2" || fail "la VM no volvió tras reboot"
[ "$(qemu_pid)" != "$p1" ] || fail "reboot no encendió la VM de nuevo"
[ "$(ssh_vm nproc)" = 1 ] || fail "reboot no aplicó la vCPU pendiente"

log "7c. hibernar"
b3="$(boot_id)"
ssh_vm 'echo en-memoria > /dev/shm/x'
nidal vm hibernate e2e
for _ in $(seq 60); do
  nidal vm list | grep -q hibernated && break
  sleep 1
done
nidal vm list | grep -q hibernated || fail "la VM no hibernó"
[ -z "$(systemctl list-units --no-legend 'nidal-vm-*')" ] || fail "QEMU sigue en marcha tras hibernar"
nidal vm stop e2e 2>/dev/null && fail "stop sin force descartó la memoria"
nidal vm start e2e
wait_ssh "$(now)" 20 >/dev/null || fail "SSH no volvió tras hibernar"
[ "$(boot_id)" = "$b3" ] || fail "la VM arrancó de cero en vez de seguir"
[ "$(ssh_vm cat /dev/shm/x)" = en-memoria ] || fail "se perdió la memoria"

log "8. stop y start"
nidal vm stop e2e
ID="$(ls "$WORK/instances")"
[ "$(systemctl is-active "nidal-vm-$ID" || true)" != active ] || fail "la unidad sigue activa tras stop"
log "8b. segunda tarjeta de red y disco de datos (con la VM apagada)"
MAC2="$(curl -fsS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -X POST -d '{"network": "default"}' "$SERVER_URL/api/instances/e2e/nics" | sed -n 's/.*"mac": *"\([^"]*\)".*/\1/p')"
[ -n "$MAC2" ] || fail "no se añadió la segunda tarjeta"
curl -fsS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -X POST -d '{"size_gb": 1}' "$SERVER_URL/api/instances/e2e/disks" >/dev/null || fail "no se añadió el disco de datos"
nic() { # nic <JSON sin llaves>: cambia la tarjeta principal
  curl -fsS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
    -X PATCH -d "{\"network\": \"default\", $1}" "$SERVER_URL/api/instances/e2e/nics/0" >/dev/null || fail "no se cambió la tarjeta: $1"
}
MAC1=52:54:00:e2:e2:01
nic "\"mac\": \"$MAC1\", \"rate_mbit\": 40"
nidal vm start e2e
wait_ssh "$(now)" 60 >/dev/null || fail "SSH no volvió tras start"
[ "$(ssh_vm cat /sys/class/net/eth0/address)" = "$MAC1" ] || fail "la tarjeta principal no tiene la MAC nueva"
ssh_vm 'cat /sys/class/net/*/address' | grep -qx "$MAC2" || fail "la VM no ve la segunda tarjeta ($MAC2)"
ssh_vm lsblk -bdno SIZE | grep -qw 1073741824 || fail "la VM no ve el disco de datos de 1 GiB"
ip -o link | grep -q "nv$(echo "$ID" | tr -d - | cut -c1-12)1" || fail "no existe el tap de la segunda tarjeta"

log "8c. límite de velocidad y cable de la tarjeta"
# 20 MB a 40 Mbit/s son 4 s; sin límite, menos de 1.
secs() { local t0; t0=$(now); "$@"; echo "$(now) - $t0" | bc -l; }
from_vm() { ssh_vm head -c 20000000 /dev/zero >/dev/null; }
to_vm() { head -c 20000000 /dev/zero | ssh_vm "cat >/dev/null"; }
for way in from_vm to_vm; do
  s="$(secs $way)"
  echo "$way con 40 Mbit/s: $s s"
  [ "$(echo "$s > 3 && $s < 15" | bc -l)" -eq 1 ] || fail "$way tardó $s s con el límite puesto"
done
nic '"rate_mbit": 0'
for way in from_vm to_vm; do
  s="$(secs $way)"
  echo "$way sin límite: $s s"
  [ "$(echo "$s < 3" | bc -l)" -eq 1 ] || fail "$way tardó $s s sin límite"
done
nic '"link_down": true'
! ssh_vm true 2>/dev/null || fail "SSH entra con el cable desconectado"
nidal vm stop e2e --force
nidal vm start e2e
sleep 15
! ssh_vm true 2>/dev/null || fail "la VM arrancó con el cable puesto"
nic '"link_down": false'
wait_ssh "$(now)" 60 >/dev/null || fail "SSH no volvió al conectar el cable"

log "8d. carpetas compartidas (virtiofs)"
if [ -x /usr/libexec/virtiofsd ]; then
  mkdir "$SHARE/rw" "$SHARE/ro"
  echo del-nodo | tee "$SHARE/rw/a" >"$SHARE/ro/a"
  folder() { # folder <nombre> <ruta>
    curl -fsS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
      -X POST -d "{\"name\": \"$1\", \"path\": \"$2\"}" "$SERVER_URL/api/nodes/local/folders"
  }
  ! folder sistema /etc 2>/dev/null || fail "se puede compartir /etc"
  ! folder datos "$WORK" 2>/dev/null || fail "se puede compartir la carpeta de datos de Nidal"
  folder escribir "$SHARE/rw"
  folder leer "$SHARE/ro"
  nidal vm stop e2e
  api PATCH "" -d '{"folders": [{"name": "escribir"}, {"name": "leer", "read_only": true}]}'
  nidal vm start e2e
  wait_ssh "$(now)" 60 >/dev/null || fail "SSH no volvió con las carpetas"
  mount_both() {
    ssh_vm 'sudo mkdir -p /mnt/rw /mnt/ro && sudo mount -t virtiofs escribir /mnt/rw && sudo mount -t virtiofs leer /mnt/ro'
  }
  mount_both || fail "la VM no monta las carpetas"
  [ "$(ssh_vm cat /mnt/rw/a /mnt/ro/a | sort -u)" = del-nodo ] || fail "la VM no lee lo que hay en el nodo"
  ssh_vm 'echo de-la-vm | sudo tee /mnt/rw/b >/dev/null && sudo sync' || fail "la VM no escribe"
  [ "$(cat "$SHARE/rw/b")" = de-la-vm ] || fail "lo escrito en la VM no llega al nodo"
  ! ssh_vm 'sudo touch /mnt/ro/b' 2>/dev/null || fail "la VM escribe en la de solo lectura"
  # Un enlace a fuera de la carpeta se queda en la VM.
  ln -s "$WORK" "$SHARE/rw/fuera"
  ! ssh_vm "sudo ls /mnt/rw/fuera/" 2>/dev/null || fail "la VM sale de la carpeta por un enlace"
  # QEMU sigue siendo el mismo: las carpetas también.
  b4="$(boot_id)"
  ssh_vm sudo sync
  api POST /reset
  rebooted "$b4" || fail "la VM no volvió tras reset"
  mount_both || fail "la VM no monta las carpetas tras reset"
  [ "$(ssh_vm cat /mnt/rw/b)" = de-la-vm ] || fail "la VM no lee la carpeta tras reset"
  nidal vm stop e2e
  # Si la carpeta ya no está, no se enciende y dice por qué.
  mv "$SHARE/ro" "$SHARE/otra"
  out="$(nidal vm start e2e 2>&1 || true)"
  [[ "$out" == *"$SHARE/ro"* ]] || fail "encender sin la carpeta no dice cuál falta: $out"
  mv "$SHARE/otra" "$SHARE/ro"
  [ -z "$(systemctl list-units --no-legend "nidal-fs-$ID-*")" ] || fail "virtiofsd sigue en marcha con la VM apagada"
else
  log "sin virtiofsd: se omite"
fi

log "9. delete"
nidal vm delete e2e
[ "$(systemctl is-active "nidal-vm-$ID" || true)" != active ] || fail "la unidad sigue activa tras delete"
! ip -o link | grep -q "ni$(echo "$ID" | tr -d - | cut -c1-12)" || fail "quedó la interfaz del límite de velocidad"
[ ! -e "$WORK/instances/$ID" ] || fail "quedó el directorio de la instancia"

log "OK"
