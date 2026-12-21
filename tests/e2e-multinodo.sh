#!/usr/bin/env bash
# M9: test E2E multinodo de la v0.4. Un control y un agente (`--agent-only`) en el mismo host,
# con puertos y directorios distintos: unir el nodo con token, copiar la imagen, crear la VM
# en el nodo remoto y entrar por SSH, y migrarla en frío al control.
# Requiere root, KVM, systemd, jq y la imagen debian-13 (scripts/fetch-image.sh).
# Uso: sudo -E bash tests/e2e-multinodo.sh   (desde la raíz del repositorio)
# Variables: IMAGES_DIR (/var/lib/nidal-dev/images), NIDAL_SERVER_BIN, NIDAL_BIN.
set -euo pipefail

IMAGES_DIR="${IMAGES_DIR:-/var/lib/nidal-dev/images}"
SERVER_BIN="${NIDAL_SERVER_BIN:-target/debug/nidal-server}"
CLI_BIN="${NIDAL_BIN:-target/debug/nidal}"
PORT=18443
AGENT_PORT=18444
SERVER_URL="https://localhost:$PORT"

[ "$(id -u)" -eq 0 ] || { echo "ejecutar como root" >&2; exit 2; }
[ -f "$IMAGES_DIR/debian-13.qcow2" ] || { echo "falta $IMAGES_DIR/debian-13.qcow2 (scripts/fetch-image.sh)" >&2; exit 2; }
for bin in jq curl ssh ssh-keygen; do
  command -v "$bin" >/dev/null || { echo "falta $bin" >&2; exit 2; }
done

WORK="$(mktemp -d /var/lib/nidal-e2e.XXXXXX)"
WORK2="$(mktemp -d /var/lib/nidal-e2e-nodo.XXXXXX)"
RUN_DIR="/run/nidal-e2e"
RUN_DIR2="/run/nidal-e2e-nodo"
mkdir "$WORK/images"
ln -s "$IMAGES_DIR/debian-13.qcow2" "$WORK/images/debian-13.qcow2"
ssh-keygen -q -t ed25519 -N '' -f "$WORK/key"
export NIDAL_CONFIG="$WORK/cli.json"
export NIDAL_ADMIN_PASSWORD="e2e-$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')"
export NIDAL_PASSWORD="$NIDAL_ADMIN_PASSWORD"
AGENT_PID=""

# shellcheck source=tests/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
cleanup_all() {
  code=$?
  [ -n "$AGENT_PID" ] && kill -TERM "$AGENT_PID" 2>/dev/null || true
  if [ "$code" -ne 0 ] && [ -f "$WORK2/agent.log" ]; then
    log "--- log del agente ---"; tail -n 40 "$WORK2/agent.log"
    mkdir -p "${E2E_LOG_DIR:-/tmp}" && cp "$WORK2/agent.log" "${E2E_LOG_DIR:-/tmp}/agent.log" || true
  fi
  rm -rf "$WORK2" "$RUN_DIR2"
  (exit "$code"); cleanup
}
trap cleanup_all EXIT

api() { curl -sS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" "$@"; }
jpost() { api -X POST -H 'Content-Type: application/json' -d "$2" "$SERVER_URL$1"; }
ssh_vm() {
  ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
    -o ConnectTimeout=1 -o BatchMode=yes -i "$WORK/key" "nidal@$IP" "$@"
}
wait_ssh() { # wait_ssh <máx s>
  for _ in $(seq "$1"); do ssh_vm true 2>/dev/null && return 0; sleep 1; done
  return 1
}
# run_task <ruta> <cuerpo> <máx s>: lanza la tarea y falla si no termina bien
run_task() {
  local id t
  id="$(jpost "$1" "$2" | jq -r .task_id)"
  [ "$id" != null ] || fail "$1 no devolvió task_id"
  for _ in $(seq "$3"); do
    t="$(api "$SERVER_URL/api/tasks/$id")"
    case "$(echo "$t" | jq -r .status)" in
      running) sleep 1 ;;
      succeeded) return 0 ;;
      *) fail "la tarea de $1 falló: $t" ;;
    esac
  done
  fail "la tarea de $1 sigue en curso tras $3 s"
}

log "1. control y login"
start_server
nidal login --server "$SERVER_URL" --ca-cert "$WORK/tls/ca.pem"
TOKEN="$(jq -r .token "$NIDAL_CONFIG")"

log "2. unir el nodo con un token de un solo uso"
JOIN="$(jpost /api/nodes/tokens '{}' | jq -r .token)"
[ "$JOIN" != null ] || fail "no se creó el token"
nidal node join "$SERVER_URL" "$JOIN" --name nodo2 --url "https://localhost:$AGENT_PORT" \
  --ca-cert "$WORK/tls/ca.pem" --data-dir "$WORK2"
"$SERVER_BIN" --agent-only --client-ca "$WORK2/tls/control-ca.pem" --data-dir "$WORK2" \
  --run-dir "$RUN_DIR2" --listen "127.0.0.1:$AGENT_PORT" >>"$WORK2/agent.log" 2>&1 &
AGENT_PID=$!
NODE="$(api "$SERVER_URL/api/nodes" | jq -r '.[] | select(.name == "nodo2") | .id')"
[ -n "$NODE" ] || fail "nodo2 no figura en /api/nodes"
# Sin certificado de cliente el agente no responde a nadie.
for _ in $(seq 50); do
  code="$(curl -s -o /dev/null -w '%{http_code}' --cacert "$WORK/tls/ca.pem" "https://localhost:$AGENT_PORT/node/v1/call" || true)"
  [ "$code" = 000 ] && kill -0 "$AGENT_PID" 2>/dev/null && ss -ltn | grep -q ":$AGENT_PORT " && break
  kill -0 "$AGENT_PID" 2>/dev/null || fail "el agente terminó al arrancar"
  sleep 0.2
done
ss -ltn | grep -q ":$AGENT_PORT " || fail "el agente no escucha"
[ "$code" = 000 ] || fail "el agente respondió sin certificado de cliente (HTTP $code)"

log "3. copiar la imagen al nodo"
run_task /api/images/debian-13/copy "$(jq -nc --arg n "$NODE" '{node: $n}')" 300
api "$SERVER_URL/api/images" | jq -e --arg n "$NODE" 'any(.[]; .name == "debian-13" and (.nodes | index($n)))' >/dev/null \
  || fail "debian-13 no figura en $NODE"

log "4. VM en el nodo remoto"
vm="$(jpost /api/instances "$(jq -nc --arg n "$NODE" --arg k "$(cat "$WORK/key.pub")" \
  '{image: "debian-13", vcpus: 1, memory_mb: 1024, name: "e2e-nodo", node: $n, ssh_keys: [$k]}')")"
ID="$(echo "$vm" | jq -r .id)"
[ "$ID" != null ] || fail "no se creó la VM: $vm"
[ "$(echo "$vm" | jq -r .node)" = "$NODE" ] || fail "la VM no está en $NODE: $vm"
[ -d "$WORK2/instances/$ID" ] || fail "el disco no está en el directorio del nodo"
[ ! -e "$WORK/instances/$ID" ] || fail "la VM quedó también en el control"
IP="$(echo "$vm" | jq -r .ip)"
wait_ssh 120 || fail "SSH no respondió en la VM del nodo remoto ($IP)"

log "5. migración en frío al control"
nidal vm stop e2e-nodo
run_task "/api/instances/$ID/migrate" '{"node": "local"}' 300
[ "$(api "$SERVER_URL/api/instances/$ID" | jq -r .node)" = local ] || fail "la VM no pasó a local"
[ -d "$WORK/instances/$ID" ] || fail "los ficheros no llegaron al control"
[ ! -e "$WORK2/instances/$ID" ] || fail "quedaron los ficheros en el nodo de origen"
nidal vm start e2e-nodo
wait_ssh 120 || fail "SSH no volvió tras migrar"

log "6. limpieza"
nidal vm delete e2e-nodo
[ "$(systemctl is-active "nidal-vm-$ID" || true)" != active ] || fail "la unidad sigue activa tras delete"
[ ! -e "$WORK/instances/$ID" ] || fail "quedó el directorio de la instancia"

log "OK"
