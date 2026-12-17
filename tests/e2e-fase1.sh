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
SERVER_PID=""
VM_USER=nidal

log() { printf '[e2e] %s\n' "$*"; }
fail() { log "FALLO: $*"; exit 1; }
nidal() { "$CLI_BIN" "$@"; }
now() { date +%s.%N; }

cleanup() {
  code=$?
  [ -n "$SERVER_PID" ] && kill -TERM "$SERVER_PID" 2>/dev/null || true
  for u in $(systemctl list-units --plain --no-legend 'nidal-vm-*' | awk '{print $1}'); do
    systemctl stop "$u" 2>/dev/null || true
  done
  if [ "$code" -ne 0 ] && [ -f "$WORK/server.log" ]; then
    log "--- log del servidor ---"; tail -n 40 "$WORK/server.log"
    mkdir -p "${E2E_LOG_DIR:-/tmp}" && cp "$WORK/server.log" "${E2E_LOG_DIR:-/tmp}/server.log" || true
  fi
  rm -rf "$WORK" "$RUN_DIR"
  exit "$code"
}
trap cleanup EXIT

start_server() {
  "$SERVER_BIN" --data-dir "$WORK" --run-dir "$RUN_DIR" --listen "127.0.0.1:$PORT" >>"$WORK/server.log" 2>&1 &
  SERVER_PID=$!
  for _ in $(seq 100); do
    curl -fs --cacert "$WORK/tls/ca.pem" "$SERVER_URL/api/health" >/dev/null 2>&1 && return 0
    kill -0 "$SERVER_PID" 2>/dev/null || fail "el servidor terminó al arrancar"
    sleep 0.2
  done
  fail "el servidor no responde"
}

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
out="$(nidal vm create --image debian-13 --cpu 2 --ram 2048 --name e2e --ssh-key "$WORK/key.pub")"
echo "$out"
IP="$(echo "$out" | grep -o 'ip=[0-9.]*' | cut -d= -f2)"
[ -n "$IP" ] || fail "no se obtuvo la IP"

log "4. espera de SSH (máx. $MAX_SECS s)"
secs="$(wait_ssh "$t0" "$MAX_SECS")" || fail "SSH no respondió en $MAX_SECS s"
printf '[e2e] 5. SSH listo en %.2f s (límite %s s)\n' "$secs" "$MAX_SECS"

log "6. salida a Internet"
ssh_vm getent hosts deb.debian.org >/dev/null || fail "la VM no resuelve deb.debian.org"

log "7. el servidor cae y la VM sigue"
up1="$(ssh_vm cut -d. -f1 /proc/uptime)"
kill -TERM "$SERVER_PID"; wait "$SERVER_PID" || true; SERVER_PID=""
ssh_vm true || fail "SSH dejó de responder al caer el servidor"
start_server
nidal vm list | tee "$WORK/list.txt"
grep -q 'e2e .*running' "$WORK/list.txt" || fail "la VM no figura como running"
up2="$(ssh_vm cut -d. -f1 /proc/uptime)"
[ "$up2" -ge "$up1" ] || fail "la VM se reinició (uptime $up1 -> $up2)"

log "8. stop y start"
nidal vm stop e2e
ID="$(ls "$WORK/instances")"
[ "$(systemctl is-active "nidal-vm-$ID" || true)" != active ] || fail "la unidad sigue activa tras stop"
nidal vm start e2e
wait_ssh "$(now)" 60 >/dev/null || fail "SSH no volvió tras start"

log "9. delete"
nidal vm delete e2e
[ "$(systemctl is-active "nidal-vm-$ID" || true)" != active ] || fail "la unidad sigue activa tras delete"
[ ! -e "$WORK/instances/$ID" ] || fail "quedó el directorio de la instancia"

log "OK"
