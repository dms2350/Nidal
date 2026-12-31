#!/usr/bin/env bash
# M9: test E2E multinodo de la v0.4. Un control y un agente (`--agent-only`) en el mismo host,
# con puertos y directorios distintos: unir el nodo con token, copiar la imagen, crear la VM
# en el nodo remoto y entrar por SSH, y migrarla en frío al control. v0.5: con un servidor NFS
# en el propio host (si hay `exportfs`), copia en caliente a un almacén NFS que montan los dos
# nodos y convertirla en imagen en el otro nodo. v0.8: una VM con discos en ese almacén se migra
# en frío al otro nodo sin copiar sus discos y se clona de vuelta en el primero. La migración en
# vivo no se prueba aquí: la unidad
# systemd (nidal-vm-<id>) y el tap son globales en el host, y origen y destino no pueden tener la
# misma VM a la vez en una sola máquina; necesita dos hosts.
# Requiere root, KVM, systemd, jq y la imagen debian-13 (scripts/fetch-image.sh); para el paso
# NFS, nfs-kernel-server y nfs-common. Con NIDAL_TEST_S3 (dirección de un servidor S3 con el bucket
# `copias` y las claves clave/secreto-de-prueba), prueba también las copias en S3.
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
for bin in jq curl ssh ssh-keygen python3; do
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
HOOK_PID=""
HOOK_PORT=18445
NFS_DIR=""

# shellcheck source=tests/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
cleanup_all() {
  code=$?
  set +e # con errexit, `(exit "$code")` cortaría la limpieza justo cuando algo falló
  [ -n "$AGENT_PID" ] && kill -TERM "$AGENT_PID" 2>/dev/null || true
  [ -n "$HOOK_PID" ] && kill -TERM "$HOOK_PID" 2>/dev/null || true
  if [ "$code" -ne 0 ] && [ -f "$WORK2/agent.log" ]; then
    log "--- log del agente ---"; tail -n 40 "$WORK2/agent.log"
    mkdir -p "${E2E_LOG_DIR:-/tmp}" && cp "$WORK2/agent.log" "${E2E_LOG_DIR:-/tmp}/agent.log" || true
  fi
  # Desmontar antes de borrar: rm -rf no debe entrar en el recurso NFS.
  ip link del nidale2ea 2>/dev/null || true
  ip link del "$NIDAL_LAN_BRIDGE" 2>/dev/null || true
  ip link del nidalv77 2>/dev/null || true
  if [ -n "${BR:-}" ]; then
    systemctl stop "nidal-dhcp-$BR" 2>/dev/null || true
    ip link del "$BR" 2>/dev/null || true
    nft delete table ip "nidal_$BR" 2>/dev/null || true
  fi
  umount -l "$WORK"/backup-stores/* "$WORK2"/backup-stores/* 2>/dev/null || true
  if [ -n "$NFS_DIR" ]; then exportfs -u "127.0.0.1:$NFS_DIR" 2>/dev/null || true; rm -rf "$NFS_DIR"; fi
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
wait_disk() { # wait_disk <bytes>: el invitado ve un disco de ese tamaño
  for _ in $(seq 20); do ssh_vm "lsblk -dnbo SIZE | grep -qw $1" && return 0; sleep 1; done
  return 1
}
nic_name() { # nic_name <mac>: cómo se llama en el invitado la tarjeta con esa MAC (vacío si no está)
  ssh_vm "grep -lix $1 /sys/class/net/*/address" | cut -d/ -f5
}
# Veces que se ha encendido el TPM de la VM (resetCount de TPM2_ReadClock): uno nuevo empieza de cero.
tpm_resets() {
  # La orden, en base64, de una sola escritura: el TPM rechaza una orden partida.
  ssh_vm 'sudo bash -c "exec 3<>/dev/tpm0; echo gAEAAAAKAAABgQ== | base64 -d >&3; dd bs=64 count=1 <&3 2>/dev/null | od -An -tu1 -j29 -N1"' | tr -d " "
}
secure_boot() { # 1 si la VM arrancó con Secure Boot
  ssh_vm 'od -An -tu1 -j4 /sys/firmware/efi/efivars/SecureBoot-*' | tr -d " "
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

# La red `lan` de la prueba: un puente sin DHCP al que solo llega el host.
export NIDAL_LAN_BRIDGE=nidale2e0
ip link add "$NIDAL_LAN_BRIDGE" type bridge
ip addr add 10.99.7.1/24 dev "$NIDAL_LAN_BRIDGE"
ip link set "$NIDAL_LAN_BRIDGE" up
# Al otro extremo del cable, un equipo en la VLAN 77 de esa red.
ip link add nidale2ea type veth peer name nidale2eb
ip link set nidale2ea master "$NIDAL_LAN_BRIDGE" up
ip link set nidale2eb up
ip link add link nidale2eb name nidale2ev type vlan id 77
ip addr add 10.99.8.1/24 dev nidale2ev
ip link set nidale2ev up

log "1. control y login"
# Apunta en hook.log los avisos que manda el control, uno por línea.
python3 -c '
import http.server, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        with open(sys.argv[2], "ab") as f:
            f.write(self.rfile.read(int(self.headers["Content-Length"])) + b"\n")
        self.send_response(204)
        self.end_headers()
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
' "$HOOK_PORT" "$WORK/hook.log" &
HOOK_PID=$!
start_server --notify-webhook "http://127.0.0.1:$HOOK_PORT"
nidal login --server "$SERVER_URL" --ca-cert "$WORK/tls/ca.pem"
TOKEN="$(jq -r .token "$NIDAL_CONFIG")"

log "2. unir el nodo con un token de un solo uso"
JOIN="$(jpost /api/nodes/tokens '{}' | jq -r .token)"
[ "$JOIN" != null ] || fail "no se creó el token"
nidal node join "$SERVER_URL" "$JOIN" --name nodo2 --url "https://localhost:$AGENT_PORT" \
  --ca-cert "$WORK/tls/ca.pem" --data-dir "$WORK2"
start_agent() {
  "$SERVER_BIN" --agent-only --client-ca "$WORK2/tls/control-ca.pem" --data-dir "$WORK2" \
    --run-dir "$RUN_DIR2" --listen "127.0.0.1:$AGENT_PORT" --watchdog "$WORK2/sin-watchdog" \
    >>"$WORK2/agent.log" 2>&1 &
  AGENT_PID=$!
}
start_agent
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
# Un watchdog que no existe se ve en la ficha del nodo; el del control no se cerca.
for _ in $(seq 20); do
  DOG="$(api "$SERVER_URL/api/nodes/$NODE" | jq -r .info.watchdog)"
  [ "$DOG" = failed ] && break
  sleep 0.5
done
[ "$DOG" = failed ] || fail "watchdog de nodo2: $DOG"
# Y llega el aviso con el siguiente latido (cada 10 s).
for _ in $(seq 40); do
  grep -qs '"watchdog_failed"' "$WORK/hook.log" && break
  sleep 0.5
done
grep -s '"watchdog_failed"' "$WORK/hook.log" | jq -e '.node == "nodo2"' >/dev/null || fail "no llegó el aviso del watchdog"
[ "$(api "$SERVER_URL/api/nodes/local" | jq -r .info.watchdog)" = null ] || fail "watchdog en el nodo local"
[ -s "$RUN_DIR2/contact" ] || fail "no se guardó la hora del último contacto"
[ "$code" = 000 ] || fail "el agente respondió sin certificado de cliente (HTTP $code)"

log "3. copiar la imagen al nodo"
run_task /api/images/debian-13/copy "$(jq -nc --arg n "$NODE" '{node: $n}')" 300
api "$SERVER_URL/api/images" | jq -e --arg n "$NODE" 'any(.[]; .name == "debian-13" and (.nodes | index($n)))' >/dev/null \
  || fail "debian-13 no figura en $NODE"

log "3a. v0.60: copiar, restaurar y migrar a la velocidad del límite"
LENTO=32 # MiB/s: sin límite, estas tareas van bastante más deprisa
curl_put() { api -X PUT -H 'Content-Type: application/json' -d "$2" "$SERVER_URL$1"; }
curl_put /api/options "{\"limits\": {\"general\": $LENTO}}" | jq -e ".limits.general == $LENTO" >/dev/null || fail "no se guardó el límite"
vm_lenta() { # vm_lenta <nombre> <encendida>
  jpost /api/instances "$(jq -nc --arg n "$1" --argjson s "$2" --arg k "$(cat "$WORK/key.pub")" \
    '{image: "debian-13", vcpus: 2, memory_mb: 1024, name: $n, node: "local", start: $s, guest_agent: false, ssh_keys: [$k]}')"
}
# Los datos de un disco, contando los de su imagen.
datos() { qemu-img map -U --output=json "$WORK/instances/$1/disk0.qcow2" | jq '[.[] | select(.data) | .length] | add'; }
mide() { # mide <qué> <bytes> <ruta> <cuerpo>: falla si va más deprisa que el límite
  local ini ms min
  ini="$(date +%s%N)"
  run_task "$3" "$4" 300
  ms=$((($(date +%s%N) - ini) / 1000000)) min=$(($2 * 1000 / (LENTO << 20)))
  log "  $1: $(($2 >> 20)) MiB en $ms ms; al límite, $min"
  [ "$ms" -ge $((min * 9 / 10)) ] || fail "$1 no respetó el límite"
}
# Tres VMs a la vez, cada una a su límite.
fria() {
  local id
  id="$(vm_lenta e2e-fria false | jq -r .id)"
  mide "copia apagada" "$(datos "$id")" "/api/instances/$id/backup" '{}'
  mide "restaurar" "$(datos "$id")" "/api/backups/$(api "$SERVER_URL/api/backups" | jq -r --arg i "$id" '[.[] | select(.instance_id == $i)][0].id')/restore" '{}'
}
viaja() {
  local id
  id="$(vm_lenta e2e-viaja false | jq -r .id)"
  mide "migrar" "$(datos "$id")" "/api/instances/$id/migrate" "$(jq -nc --arg n "$NODE" '{node: $n}')"
  [ "$(api "$SERVER_URL/api/instances/$id" | jq -r .node)" = "$NODE" ] || fail "la VM no pasó a $NODE"
}
caliente() {
  local vm id IP suyos
  vm="$(vm_lenta e2e-caliente true)"
  id="$(echo "$vm" | jq -r .id)" IP="$(echo "$vm" | jq -r .ip)"
  wait_ssh 120 || fail "SSH no respondió en la VM de la copia en caliente"
  ssh_vm 'sudo dd if=/dev/urandom of=/var/lleno bs=1M count=256 conv=fsync status=none'
  # Dos pasadas: lo que escribió la VM y, al comprimir, todo.
  mide "copia en caliente" $(($(datos "$id") + (256 << 20))) "/api/instances/$id/backup" '{}'
}
fria & P1=$!
viaja & P2=$!
caliente & P3=$!
MAL=0
for p in $P1 $P2 $P3; do wait "$p" || MAL=1; done
[ "$MAL" = 0 ] || fail "algún límite no se respetó"
curl_put /api/options '{}' >/dev/null
for b in $(api "$SERVER_URL/api/backups" | jq -r '.[].id'); do api -X DELETE "$SERVER_URL/api/backups/$b" >/dev/null; done
jpost /api/instances/e2e-caliente/stop '{"force": true}' >/dev/null
for v in e2e-fria e2e-viaja e2e-caliente; do nidal vm delete "$v"; done
[ -z "${SOLO_LIMITES:-}" ] || { log "OK (solo los límites)"; exit 0; }

log "3b. v0.58: réplica de una VM del nodo en el control, y encenderla cuando el nodo cae"
vm="$(jpost /api/instances "$(jq -nc --arg n "$NODE" --arg k "$(cat "$WORK/key.pub")" \
  '{image: "debian-13", vcpus: 1, memory_mb: 1024, name: "e2e-replica", node: $n, tpm: true, guest_agent: false, ssh_keys: [$k]}')")"
REP="$(echo "$vm" | jq -r .id)"
[ "$REP" != null ] || fail "no se creó la VM: $vm"
IP="$(echo "$vm" | jq -r .ip)"
wait_ssh 120 || fail "SSH no respondió en la VM que se replica"
ssh_vm 'sudo cloud-init status --wait >/dev/null; echo una | sudo tee /var/una >/dev/null; sync' || true
replica() { api "$SERVER_URL/api/replicas" | jq -r ".[0].$1"; }
espera_replica() { # espera_replica <condición de jq> <máx s>
  for _ in $(seq "$2"); do api "$SERVER_URL/api/replicas" | jq -e ".[0] | $1" >/dev/null && return 0; sleep 1; done
  fail "la réplica no llegó a «$1» en $2 s: $(api "$SERVER_URL/api/replicas")"
}
# La primera la lanza el control, entera; la segunda solo lleva lo que cambió.
jpost /api/replicas "$(jq -nc --arg v "$REP" '{instance_id: $v, node_id: "local", every_min: 10080}')" | jq -e .instance_id >/dev/null \
  || fail "no se creó la réplica"
espera_replica .last_ok_at 180
ENTERA="$(replica bytes)"
ssh_vm 'echo dos | sudo tee /var/dos >/dev/null; sync'
run_task "/api/replicas/$REP/run" '{}' 180
CAMBIOS="$(replica bytes)"
[ "$CAMBIOS" -gt 0 ] && [ "$CAMBIOS" -lt $((ENTERA / 3)) ] || fail "la segunda réplica no es solo de cambios: $CAMBIOS de $ENTERA"
[ -f "$WORK/replicas/$REP/disk0.qcow2" ] || fail "el control no tiene la réplica"
# Apagada, QEMU olvida qué cambió: se compara con la del destino y tampoco viaja entera.
nidal vm stop e2e-replica
run_task "/api/replicas/$REP/run" '{}' 180
CAMBIOS="$(replica bytes)"
[ "$CAMBIOS" -gt 0 ] && [ "$CAMBIOS" -lt $((ENTERA / 3)) ] || fail "con la VM apagada viajó casi entera: $CAMBIOS de $ENTERA"
# Migrar al nodo que guarda la réplica, y volver con la que guarda el otro.
for to in local "$NODE"; do
  OTRO="$([ "$to" = local ] && echo "$NODE" || echo local)"
  run_task "/api/instances/$REP/migrate" "$(jq -nc --arg n "$to" '{node: $n}')" 180
  [ "$(api "$SERVER_URL/api/instances/$REP" | jq -r .node)" = "$to" ] || fail "la VM no pasó a $to"
  [ "$(replica node_id)" = "$OTRO" ] || fail "la réplica no quedó al revés: $(replica node_id)"
  nidal vm start e2e-replica
  wait_ssh 120 || fail "SSH no volvió tras migrar con la réplica"
  ssh_vm '[ "$(cat /var/una)" = una ] && [ "$(cat /var/dos)" = dos ]' || fail "faltan datos tras migrar con la réplica"
  espera_replica "(.last_ok_at and (.running | not))" 180
  [ "$to" = "$NODE" ] || nidal vm stop e2e-replica
done
[ ! -e "$WORK/instances/$REP" ] || fail "quedó la VM en el control tras volver a su nodo"
ssh_vm 'echo tres | sudo tee /var/tres >/dev/null; sync'
code="$(api -o /dev/null -w '%{http_code}' -X POST "$SERVER_URL/api/replicas/$REP/start")"
[ "$code" = 409 ] || fail "encender la réplica con el nodo en línea dio HTTP $code"
# Corte de luz en el nodo.
kill -KILL "$AGENT_PID"; wait "$AGENT_PID" 2>/dev/null || true
systemctl kill -s KILL "nidal-vm-$REP" "nidal-tpm-$REP" 2>/dev/null || true
for _ in $(seq 20); do systemctl is-active --quiet "nidal-vm-$REP" "nidal-tpm-$REP" || break; sleep 0.5; done
espera_replica .can_start 100
run_task "/api/replicas/$REP/start" '{}' 60
[ "$(api "$SERVER_URL/api/instances/$REP" | jq -r .node)" = local ] || fail "la VM no pasó al control"
wait_ssh 120 || fail "SSH no respondió en la VM encendida desde su réplica"
ssh_vm '[ "$(cat /var/una)" = una ] && [ "$(cat /var/dos)" = dos ] && [ ! -e /var/tres ]' || fail "los discos no son los de la última réplica"
[ "$(replica node_id)" = "$NODE" ] || fail "la réplica no quedó al revés"
nidal vm delete e2e-replica
# El nodo vuelve: suelta la VM y aparta sus discos. Al final, porque los dos comparten las unidades del host.
start_agent
for _ in $(seq 40); do [ -f "$WORK2/replaced/$REP-1/disk0.qcow2" ] && break; sleep 1; done
[ -f "$WORK2/replaced/$REP-1/disk0.qcow2" ] || fail "el nodo no apartó los discos de la VM"
[ ! -e "$WORK2/instances/$REP" ] || fail "la VM sigue en el nodo que volvió"
[ -z "${SOLO_REPLICA:-}" ] || { log "OK (solo la réplica)"; exit 0; }

log "4. VM en el nodo remoto"
vm="$(jpost /api/instances "$(jq -nc --arg n "$NODE" --arg k "$(cat "$WORK/key.pub")" \
  '{image: "debian-13", vcpus: 1, memory_mb: 1024, name: "e2e-nodo", node: $n, tpm: true, firmware: "uefi", secure_boot: true, ssh_keys: [$k]}')")"
ID="$(echo "$vm" | jq -r .id)"
[ "$ID" != null ] || fail "no se creó la VM: $vm"
[ "$(echo "$vm" | jq -r .node)" = "$NODE" ] || fail "la VM no está en $NODE: $vm"
[ -d "$WORK2/instances/$ID" ] || fail "el disco no está en el directorio del nodo"
[ ! -e "$WORK/instances/$ID" ] || fail "la VM quedó también en el control"
IP="$(echo "$vm" | jq -r .ip)"
wait_ssh 120 || fail "SSH no respondió en la VM del nodo remoto ($IP)"
TPM_RESETS="$(tpm_resets)"
[ "${TPM_RESETS:-0}" -ge 1 ] || fail "la VM no tiene un TPM 2.0 que responda: $TPM_RESETS"

[ "$(secure_boot)" = 1 ] || fail "la VM no arrancó con Secure Boot"
# El Guest Agent se instala solo, si la VM tiene Internet; hasta que acabe no se la apaga ni reinicia.
ssh_vm 'cloud-init status --wait >/dev/null' || true
AGENTE=
if api "$SERVER_URL/api/instances/$ID/runtime" | jq -e .guest_agent >/dev/null; then
  AGENTE=1
elif ssh_vm 'timeout 30 bash -c "</dev/tcp/deb.debian.org/80"' 2>/dev/null; then
  fail "la VM tiene Internet y no instaló qemu-guest-agent"
fi

log "4a. tarjeta de red en caliente en el nodo remoto"
nic="$(jpost "/api/instances/$ID/nics" '{"network": "default"}')"
MAC="$(echo "$nic" | jq -r .mac)"
[ "$MAC" != null ] || fail "no se conectó la tarjeta: $nic"
for _ in $(seq 20); do IF="$(nic_name "$MAC")"; [ -n "$IF" ] && break; sleep 0.5; done
[ -n "$IF" ] || fail "el invitado no vio la tarjeta nueva"
# Con su IP pasa tráfico: el tap está en el bridge.
ssh_vm "sudo ip addr add $(echo "$nic" | jq -r .ip)/32 dev $IF && sudo ip link set $IF up && sudo ip route add 10.77.0.1 dev $IF && for i in 1 2 3 4 5; do ping -c1 -W1 -I $IF 10.77.0.1 >/dev/null && exit 0; done; exit 1" \
  || fail "la tarjeta nueva no llega al bridge"

log "4b. cambiar la IP fija y la red de la tarjeta principal con la VM encendida"
IP_NODO="$IP"; IP=10.99.7.2
vm="$(jpost /api/instances "$(jq -nc --arg k "$(cat "$WORK/key.pub")" \
  '{image: "debian-13", vcpus: 1, memory_mb: 1024, name: "e2e-red", node: "local", guest_agent: false, ssh_keys: [$k],
    network: "lan", ip: "10.99.7.2/24", gateway: "10.99.7.1"}')")"
RED="$(echo "$vm" | jq -r .id)"
[ "$RED" != null ] || fail "no se creó la VM en lan: $vm"
wait_ssh 120 || fail "SSH no respondió en la red lan"
change_nic() { # change_nic <cuerpo>: cambia la tarjeta principal y reinicia desde dentro
  ssh_vm 'sudo cloud-init status --wait >/dev/null; sudo systemd-run --on-active=8 systemctl reboot' >/dev/null 2>&1 || true
  api -X PATCH -H 'Content-Type: application/json' -d "$1" "$SERVER_URL/api/instances/$RED/nics/0"
}
vm="$(change_nic '{"network": "lan", "ip": "10.99.7.3/24", "gateway": "10.99.7.1"}')"
[ "$(echo "$vm" | jq -r .ip)" = 10.99.7.3 ] || fail "la IP fija no cambió: $vm"
IP=10.99.7.3
wait_ssh 120 || fail "SSH no respondió en la IP fija nueva"
ssh_vm '! ip -4 addr show eth0 | grep -F 10.99.7.2/' || fail "la VM conserva la IP fija anterior"
# A otra red interna, con su propio puente y su DHCP.
code="$(api -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' -d '{"name": "pruebas", "cidr": "10.99.9.0/24"}' "$SERVER_URL/api/networks")"
[ "$code" = 201 ] || fail "crear la red interna dio HTTP $code"
BR="$(api "$SERVER_URL/api/networks" | jq -r '.[] | select(.name == "pruebas") | .bridge')"
systemctl is-active --quiet "nidal-dhcp-$BR" || fail "la red interna nueva no tiene DHCP"
vm="$(change_nic '{"network": "pruebas"}')"
[ "$(echo "$vm" | jq -r .ip)" = 10.99.9.2 ] || fail "la tarjeta no pasó a la red interna nueva: $vm"
[ -e "/sys/class/net/$BR/brif/nv$(echo "$RED" | tr -d - | cut -c1-12)" ] || fail "el tap no pasó a $BR"
IP=10.99.9.2
wait_ssh 120 || fail "SSH no respondió en la red interna nueva"
ssh_vm 'sudo cloud-init status --wait >/dev/null; ping -c1 -W2 10.99.9.1 >/dev/null' || fail "la VM no llega a su puerta de enlace"
# A una VLAN del mismo cable: solo llega a ella quien etiqueta sus tramas.
code="$(api -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' -d '{"name": "vlan77", "vlan": 77}' "$SERVER_URL/api/networks")"
[ "$code" = 201 ] || fail "crear la red VLAN dio HTTP $code"
vm="$(change_nic '{"network": "vlan77", "ip": "10.99.8.2/24", "gateway": "10.99.8.1"}')"
[ "$(echo "$vm" | jq -r .network)" = vlan77 ] || fail "la tarjeta no pasó a la VLAN: $vm"
[ -e "/sys/class/net/nidalv77/brif/nv$(echo "$RED" | tr -d - | cut -c1-12)" ] || fail "el tap no pasó a la VLAN"
IP=10.99.8.2
wait_ssh 120 || fail "SSH no respondió en la VLAN"
code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/networks/vlan77")"
[ "$code" = 409 ] || fail "borrar una red con VMs dio HTTP $code"
vm="$(change_nic '{"network": "default"}')"
[ "$(echo "$vm" | jq -r .network)" = default ] || fail "la tarjeta no cambió de red: $vm"
[ -e "/sys/class/net/nidalbr0/brif/nv$(echo "$RED" | tr -d - | cut -c1-12)" ] || fail "el tap no pasó a nidalbr0"
# Al reiniciar desde dentro, cloud-init lee del mismo disco la IP nueva.
IP="$(echo "$vm" | jq -r .ip)"
wait_ssh 120 || fail "SSH no respondió en la red nueva ($IP)"
ssh_vm '! ip -4 addr show eth0 | grep 10.99.' || fail "la VM conserva la IP de la red anterior"
nidal vm delete e2e-red
code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/networks/vlan77")"
[ "$code" = 204 ] || fail "borrar la red VLAN dio HTTP $code"
code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/networks/pruebas")"
[ "$code" = 204 ] || fail "borrar la red interna dio HTTP $code"
[ ! -e "/sys/class/net/$BR" ] || fail "quedó el puente $BR"
! systemctl is-active --quiet "nidal-dhcp-$BR" || fail "quedó el DHCP de la red borrada"
IP="$IP_NODO"

log "5. migración en frío al control"
nidal vm stop e2e-nodo
run_task "/api/instances/$ID/migrate" '{"node": "local"}' 300
[ "$(api "$SERVER_URL/api/instances/$ID" | jq -r .node)" = local ] || fail "la VM no pasó a local"
[ -d "$WORK/instances/$ID" ] || fail "los ficheros no llegaron al control"
[ ! -e "$WORK2/instances/$ID" ] || fail "quedaron los ficheros en el nodo de origen"
nidal vm start e2e-nodo
wait_ssh 120 || fail "SSH no volvió tras migrar"
RESETS="$(tpm_resets)"
[ "${RESETS:-0}" -gt "$TPM_RESETS" ] || fail "el TPM perdió su estado al migrar: $TPM_RESETS -> $RESETS"
[ "$(secure_boot)" = 1 ] || fail "la VM perdió Secure Boot al migrar"
# La tarjeta añadida en caliente conserva su nombre al reiniciar, y se quita con la VM encendida.
[ "$(nic_name "$MAC")" = "$IF" ] || fail "la tarjeta $IF cambió de nombre: $(nic_name "$MAC")"
code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/instances/$ID/nics/1")"
[ "$code" = 204 ] || fail "quitar la tarjeta en caliente dio HTTP $code"
[ -z "$(nic_name "$MAC")" ] || fail "el invitado sigue viendo la tarjeta quitada"
TAP="nv$(echo "$ID" | tr -d - | cut -c1-12)1"
for _ in $(seq 10); do [ -e "/sys/class/net/$TAP" ] || break; sleep 0.2; done
[ ! -e "/sys/class/net/$TAP" ] || fail "quedó el tap de la tarjeta quitada"
# El hueco se vuelve a usar sin reiniciar.
jpost "/api/instances/$ID/nics" '{"network": "default", "model": "vmxnet3"}' | jq -e '.slot == 1' >/dev/null || fail "no se reutilizó el hueco"
code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/instances/$ID/nics/1")"
[ "$code" = 204 ] || fail "quitar la segunda tarjeta en caliente dio HTTP $code"

log "5a. copia de la VM encendida con el invitado congelado (Guest Agent)"
if [ -n "$AGENTE" ]; then
  # Con un disco de datos: la copia lo lleva y restaurar lo devuelve aunque se haya quitado.
  # Se conecta con la VM encendida: el invitado lo ve sin reiniciar.
  jpost "/api/instances/$ID/disks" '{"size_gb": 1}' | jq -e '.slot == 1' >/dev/null || fail "no se conectó el disco de datos"
  wait_disk 1073741824 || fail "el invitado no vio el disco nuevo"
  ssh_vm 'D="$(lsblk -dnbo NAME,SIZE | awk "\$2 == 1073741824 {print \$1}")"; sudo mkfs.ext4 -q -L datos "/dev/$D" && sudo mkdir /datos && sudo mount LABEL=datos /datos' \
    || fail "la VM no montó el disco de datos"
  # Crece con la VM encendida: el invitado ve el tamaño nuevo sin reiniciar.
  api -X PATCH -H 'Content-Type: application/json' -d '{"size_gb": 2}' "$SERVER_URL/api/instances/$ID/disks/1" >/dev/null
  ssh_vm 'D="$(findmnt -no SOURCE /datos)"; [ "$(lsblk -dnbo SIZE "$D")" = 2147483648 ] && sudo resize2fs "$D" >/dev/null 2>&1' \
    || fail "el invitado no vio crecer el disco de datos"
  for _ in $(seq 20); do
    api "$SERVER_URL/api/instances/$ID/runtime" | jq -e .guest_agent >/dev/null && break
    sleep 1
  done
  # Una variable UEFI propia: va en la copia, como el TPM.
  EFIVAR=/sys/firmware/efi/efivars/NidalPrueba-6e696461-6c00-4000-8000-000000000001
  ssh_vm "printf '\\007\\000\\000\\000nidal' | sudo dd of=$EFIVAR bs=64 status=none" || fail "no se escribió la variable UEFI"
  TPM_RESETS="$(tpm_resets)"
  # Una escritura sin sync justo antes: congelar es lo que la lleva al disco.
  ssh_vm 'echo congelada | sudo tee /var/marca-congelada /datos/marca >/dev/null'
  run_task "/api/instances/$ID/backup" '{"store": "local"}' 300
  BID="$(api "$SERVER_URL/api/backups" | jq -r '.[] | select(.store == "local") | .id')"
  TAREA="$(api "$SERVER_URL/api/tasks" | jq -r '[.[] | select(.kind == "backup")][0].id')"
  api "$SERVER_URL/api/tasks/$TAREA" | jq -r .log | grep "invitado congelados" >/dev/null \
    || fail "la copia no congeló el invitado"
  # Descongelada: el invitado vuelve a escribir en su disco.
  timeout 20 ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o BatchMode=yes \
    -i "$WORK/key" "nidal@$IP" 'sudo touch /var/descongelada && sync' || fail "el invitado sigue congelado tras la copia"
  [ ! -e "$RUN_DIR/$ID/frozen" ] || fail "quedó la marca de invitado congelado"
  nidal vm stop e2e-nodo
  api -X DELETE "$SERVER_URL/api/instances/$ID/disks/1" >/dev/null
  # Sin variables ni TPM, la VM arrancaría con unos nuevos: tienen que volver de la copia.
  rm "$WORK/instances/$ID/OVMF_VARS.ms.fd" "$WORK/instances/$ID/tpm.state"
  run_task "/api/backups/$BID/restore" '{}' 300
  api "$SERVER_URL/api/instances/$ID" | jq -e '(.data_disks | map({slot, size_gb})) == [{slot: 1, size_gb: 2}]' >/dev/null \
    || fail "restaurar no devolvió el disco de datos"
  nidal vm start e2e-nodo
  wait_ssh 120 || fail "SSH no volvió tras restaurar la copia"
  [ "$(ssh_vm cat /var/marca-congelada)" = congelada ] || fail "la copia no lleva lo que el invitado tenía sin escribir"
  ssh_vm 'test ! -e /var/descongelada' || fail "no se restauró la copia"
  [ "$(ssh_vm "sudo cat $EFIVAR | tail -c +5")" = nidal ] || fail "la copia no devolvió las variables UEFI"
  RESETS="$(tpm_resets)"
  [ "${RESETS:-0}" -gt "$TPM_RESETS" ] || fail "la copia no devolvió el TPM: $TPM_RESETS -> $RESETS"
  [ "$(ssh_vm 'sudo mount LABEL=datos /datos && cat /datos/marca')" = congelada ] \
    || fail "el disco de datos no volvió como estaba en la copia"
  # Una instantánea en caliente guarda los dos discos en el mismo instante.
  jpost "/api/instances/$ID/snapshots" '{"name": "dos-discos"}' >/dev/null
  ssh_vm 'sudo rm /datos/marca /var/marca-congelada && sync'
  nidal vm stop e2e-nodo
  # Las variables UEFI y el TPM también tienen que volver de la instantánea.
  rm "$WORK/instances/$ID/OVMF_VARS.ms.fd" "$WORK/instances/$ID/tpm.state"
  api -X POST "$SERVER_URL/api/instances/$ID/snapshots/dos-discos/revert" >/dev/null
  nidal vm start e2e-nodo
  wait_ssh 120 || fail "SSH no volvió tras la instantánea"
  [ "$(ssh_vm 'sudo mount LABEL=datos /datos && cat /datos/marca /var/marca-congelada | sort -u')" = congelada ] \
    || fail "la instantánea no guardó los dos discos"
  [ "$(ssh_vm "sudo cat $EFIVAR | tail -c +5")" = nidal ] || fail "la instantánea no devolvió las variables UEFI"
  TPM_RESETS="$RESETS"
  RESETS="$(tpm_resets)"
  [ "${RESETS:-0}" -gt "$TPM_RESETS" ] || fail "la instantánea no devolvió el TPM: $TPM_RESETS -> $RESETS"
  api -X DELETE "$SERVER_URL/api/instances/$ID/snapshots/dos-discos" >/dev/null
  [ ! -e "$WORK/instances/$ID/snapshots/dos-discos" ] || fail "quedó el estado de la instantánea borrada"
  # También se quita con ella encendida: el invitado lo suelta y el fichero se borra.
  ssh_vm sudo umount /datos
  code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/instances/$ID/disks/1")"
  [ "$code" = 204 ] || fail "quitar el disco en caliente dio HTTP $code"
  [ -z "$(ssh_vm 'lsblk -dnbo SIZE | grep -w 2147483648')" ] || fail "el invitado sigue viendo el disco quitado"
  [ ! -e "$WORK/instances/$ID/disk1.qcow2" ] || fail "quedó el fichero del disco quitado"
  # El hueco se vuelve a usar sin reiniciar.
  jpost "/api/instances/$ID/disks" '{"size_gb": 3}' | jq -e '.slot == 1' >/dev/null || fail "no se reutilizó el hueco"
  wait_disk 3221225472 || fail "el invitado no vio el disco del hueco reutilizado"
  code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/instances/$ID/disks/1")"
  [ "$code" = 204 ] || fail "quitar el segundo disco en caliente dio HTTP $code"
  api -X DELETE "$SERVER_URL/api/backups/$BID" >/dev/null
  # Borrada la VM, vuelve como VM nueva desde una copia incremental, con sus discos, sus variables
  # UEFI y su TPM.
  jpost "/api/instances/$ID/disks" '{"size_gb": 1}' | jq -e '.slot == 1' >/dev/null || fail "no se conectó el disco de datos"
  wait_disk 1073741824 || fail "el invitado no vio el disco de datos"
  ssh_vm 'D="$(lsblk -dnbo NAME,SIZE | awk "\$2 == 1073741824 {print \$1}")"; sudo mkfs.ext4 -q -L nueva "/dev/$D" && sudo mkdir -p /nueva && sudo mount LABEL=nueva /nueva && sync' \
    || fail "la VM no preparó el disco de datos"
  TPM_RESETS="$(tpm_resets)"
  JOB="$(jpost /api/backup-jobs "$(jq -nc --arg id "$ID" '{name: "inc", days: [0], time: "00:00", keep_last: 7, enabled: false, incremental: true, verify: true, instances: [$id]}')" | jq -r .id)"
  run_task "/api/backup-jobs/$JOB/run" '{}' 300
  BASE="$(api "$SERVER_URL/api/backups" | jq -r '.[0].id')"
  ssh_vm 'echo vuelve | sudo tee /nueva/marca >/dev/null && sync' || fail "la VM no escribió en el disco de datos"
  run_task "/api/backup-jobs/$JOB/run" '{}' 300
  BID="$(api "$SERVER_URL/api/backups" | jq -r --arg base "$BASE" '.[] | select(.base == $base) | .id')"
  [ -n "$BID" ] || fail "la segunda copia no es incremental: $(api "$SERVER_URL/api/backups")"
  api "$SERVER_URL/api/backups" | jq -e 'map({(if .base then "inc" else "full" end): .size_bytes}) | add | .inc * 4 < .full' >/dev/null \
    || fail "la copia incremental ocupa demasiado: $(api "$SERVER_URL/api/backups")"
  code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/backups/$BASE" || true)"
  [ "$code" = 409 ] || fail "se borró una copia de la que parte otra: HTTP $code"
  estado_copias() { api "$SERVER_URL/api/backups" | jq -c 'map(if .verify_error then "mal" elif .verified_at then "bien" else "?" end)'; }
  [ "$(estado_copias)" = '["bien","bien"]' ] || fail "la tarea no comprobó sus copias: $(api "$SERVER_URL/api/backups")"
  # Comprobarla mira también su base: con un byte cambiado en ella, las dos quedan como dañadas.
  (cd "$WORK/backups" && for s in *.sha256; do sha256sum -c --quiet "$s" || exit 1; done) || fail "sha256sum no da por buenas las copias"
  F="$(ls -S "$WORK"/backups/*.qcow2 | head -1)"
  POS=$(($(stat -c %s "$F") / 2))
  BYTE="$(od -An -tu1 -j"$POS" -N1 "$F" | tr -d ' ')"
  poner_byte() { printf "\\x$(printf %02x "$1")" | dd of="$F" bs=1 seek="$POS" conv=notrunc status=none; }
  poner_byte $((BYTE ^ 1))
  if (run_task "/api/backups/$BID/verify" '{}' 300) >/dev/null 2>&1; then fail "una copia dañada pasó la comprobación"; fi
  [ "$(estado_copias)" = '["mal","mal"]' ] || fail "la copia dañada no quedó apuntada: $(api "$SERVER_URL/api/backups")"
  poner_byte "$BYTE"
  run_task "/api/backups/$BID/verify" '{}' 300
  nidal vm delete e2e-nodo
  run_task "/api/backups/$BID/instance" '{"name": "e2e-nodo"}' 300
  vm="$(api "$SERVER_URL/api/instances/e2e-nodo")"
  echo "$vm" | jq -e --arg id "$ID" '.id != $id and .tpm and .secure_boot and .firmware == "uefi" and (.data_disks | map({slot, size_gb})) == [{slot: 1, size_gb: 1}]' >/dev/null \
    || fail "la VM nueva no tiene la configuración de la copia: $vm"
  ID="$(echo "$vm" | jq -r .id)"
  IP="$(echo "$vm" | jq -r .ip)"
  nidal vm start e2e-nodo
  wait_ssh 120 || fail "SSH no respondió en la VM creada desde la copia ($IP)"
  [ "$(ssh_vm 'sudo mkdir -p /nueva && sudo mount LABEL=nueva /nueva && cat /nueva/marca')" = vuelve ] || fail "la VM nueva no lleva el disco de datos"
  [ "$(secure_boot)" = 1 ] || fail "la VM nueva no arrancó con Secure Boot"
  [ "$(ssh_vm "sudo cat $EFIVAR | tail -c +5")" = nidal ] || fail "la VM nueva no lleva las variables UEFI"
  RESETS="$(tpm_resets)"
  [ "${RESETS:-0}" -gt "$TPM_RESETS" ] || fail "la VM nueva no lleva el TPM: $TPM_RESETS -> $RESETS"
  ssh_vm sudo umount /nueva
  code="$(api -X DELETE -o /dev/null -w '%{http_code}' "$SERVER_URL/api/instances/$ID/disks/1")"
  [ "$code" = 204 ] || fail "quitar el disco de la VM nueva dio HTTP $code"
  api -X DELETE "$SERVER_URL/api/backups/$BID" >/dev/null
  api -X DELETE "$SERVER_URL/api/backups/$BASE" >/dev/null
  api -X DELETE "$SERVER_URL/api/backup-jobs/$JOB" >/dev/null
  [ -z "$(ls "$WORK/backups")" ] || fail "borrar la copia dejó ficheros: $(ls "$WORK/backups")"
else
  log "5a. la VM no tiene Internet y no instaló qemu-guest-agent: se omite"
fi

if command -v exportfs >/dev/null && command -v mount.nfs >/dev/null; then
  log "5b. almacén NFS compartido: copia en caliente y a imagen en el otro nodo"
  NFS_DIR="$(mktemp -d /srv/nidal-e2e-nfs.XXXXXX)"
  systemctl start nfs-server
  exportfs -o rw,sync,no_root_squash,no_subtree_check "127.0.0.1:$NFS_DIR"
  jpost /api/backup-stores "$(jq -nc --arg e "$NFS_DIR" '{name: "nas", server: "127.0.0.1", export: $e}')" \
    | jq -e '.name == "nas"' >/dev/null || fail "no se creó el almacén"
  # El reconciliador lo monta en cada nodo sin esperar a su próxima vuelta.
  for _ in $(seq 90); do
    mountpoint -q "$WORK/backup-stores/nas" && mountpoint -q "$WORK2/backup-stores/nas" && break
    sleep 1
  done
  mountpoint -q "$WORK/backup-stores/nas" || fail "el control no montó el almacén"
  mountpoint -q "$WORK2/backup-stores/nas" || fail "el nodo no montó el almacén"
  api "$SERVER_URL/api/stores" | jq -e '.[] | select(.name == "nas") | .problems == [] and .free > 0 and .total >= .free' >/dev/null \
    || fail "el estado del almacén no cuadra: $(api "$SERVER_URL/api/stores")"
  run_task "/api/instances/$ID/backup" '{"store": "nas"}' 300
  ls "$NFS_DIR"/e2e-nodo-*.qcow2 >/dev/null || fail "la copia no está en el servidor NFS"
  BID="$(api "$SERVER_URL/api/backups" | jq -r '.[] | select(.store == "nas") | .id')"
  [ -n "$BID" ] || fail "la copia no figura en el almacén nas"
  run_task "/api/backups/$BID/image" "$(jq -nc --arg n "$NODE" '{name: "de-nas", node: $n}')" 300
  [ -f "$WORK2/images/de-nas.qcow2" ] || fail "la imagen no se creó en el nodo"
  api -X DELETE "$SERVER_URL/api/backups/$BID" >/dev/null
  ls "$NFS_DIR"/e2e-nodo-*.qcow2 >/dev/null 2>&1 && fail "borrar la copia no borró el fichero del NAS"

  log "5c. v0.8: VM con discos en el almacén NFS, migrada en frío al otro nodo sin copiarlos"
  vm="$(jpost /api/instances "$(jq -nc --arg k "$(cat "$WORK/key.pub")" \
    '{image: "debian-13", vcpus: 1, memory_mb: 1024, name: "e2e-nfs", store: "nas", node: "local", guest_agent: false, ssh_keys: [$k]}')")"
  ID2="$(echo "$vm" | jq -r .id)"
  [ "$ID2" != null ] || fail "no se creó la VM en el almacén: $vm"
  [ -L "$WORK/instances/$ID2" ] && [ -d "$NFS_DIR/vms/$ID2" ] || fail "los discos no están en el NFS"
  IP_NODO="$IP"; IP="$(echo "$vm" | jq -r .ip)"
  wait_ssh 120 || fail "SSH no respondió en la VM del almacén ($IP)"
  ssh_vm 'echo nidal | sudo tee /var/marca-nfs >/dev/null && sync'
  nidal vm stop e2e-nfs
  # v0.43: el host arranca antes que el NAS. La VM espera, y se enciende sola cuando el NFS vuelve.
  kill -TERM "$SERVER_PID"; wait "$SERVER_PID" || true; SERVER_PID=""
  umount "$WORK/backup-stores/nas"
  exportfs -u "127.0.0.1:$NFS_DIR"
  rm "$RUN_DIR/host-booted"
  start_server --notify-webhook "http://127.0.0.1:$HOOK_PORT"
  api "$SERVER_URL/api/instances/$ID2/events" \
    | jq -e '.[0] | .action == "autostart" and (.error | contains("no está montado"))' >/dev/null \
    || fail "la VM no quedó esperando al NAS"
  sleep 35 # una vuelta entera de la reconciliación: no se da por apagada
  api "$SERVER_URL/api/instances/$ID2" \
    | jq -e '.desired_state == "running" and .observed_state == "stopped"' >/dev/null \
    || fail "la VM dejó de esperar al NAS"
  exportfs -o rw,sync,no_root_squash,no_subtree_check "127.0.0.1:$NFS_DIR"
  wait_ssh 180 || fail "la VM no se encendió sola al volver el NAS"
  nidal vm stop e2e-nfs
  run_task "/api/instances/$ID2/migrate" "$(jq -nc --arg n "$NODE" '{node: $n}')" 300
  [ "$(api "$SERVER_URL/api/instances/$ID2" | jq -r .node)" = "$NODE" ] || fail "la VM no pasó a $NODE"
  [ -L "$WORK2/instances/$ID2" ] || fail "el destino no enlazó los discos"
  [ ! -e "$WORK/instances/$ID2" ] || fail "el origen conserva el enlace"
  nidal vm start e2e-nfs
  wait_ssh 120 || fail "SSH no volvió tras migrar la VM del almacén"
  [ "$(ssh_vm cat /var/marca-nfs)" = nidal ] || fail "el disco migrado no es el mismo"
  # Clon de la VM encendida: no se para, y lo escrito desde que arrancó también va en la copia.
  ssh_vm 'echo caliente | sudo tee /var/marca-viva >/dev/null && sync'
  ARRANQUE="$(ssh_vm cat /proc/sys/kernel/random/boot_id)"
  run_task "/api/instances/$ID2/clone" '{"name": "e2e-clon", "node": "local"}' 300
  clon="$(api "$SERVER_URL/api/instances/e2e-clon")"
  ID3="$(echo "$clon" | jq -r .id)"
  [ "$(echo "$clon" | jq -r .node)" = local ] || fail "el clon no nació en el otro nodo: $clon"
  [ "$(ssh_vm cat /proc/sys/kernel/random/boot_id)" = "$ARRANQUE" ] || fail "clonar reinició la VM origen"
  [ -L "$WORK/instances/$ID3" ] || fail "el nodo del clon no enlazó sus discos"
  [ ! -L "$WORK2/instances/$ID3" ] || fail "el nodo de la origen conserva el enlace del clon"
  nidal vm start e2e-clon
  IP="$(echo "$clon" | jq -r .ip)"
  wait_ssh 120 || fail "SSH no respondió en el clon ($IP)"
  [ "$(ssh_vm cat /var/marca-nfs)" = nidal ] || fail "el clon no lleva los datos de la origen"
  [ "$(ssh_vm cat /var/marca-viva)" = caliente ] || fail "el clon no lleva lo último que escribió la origen"
  nidal vm delete e2e-clon
  [ -f "$NFS_DIR/vms/$ID2/disk0.qcow2" ] || fail "borrar el clon borró los discos de la origen"
  nidal vm stop e2e-nfs
  # Clon enlazado: el disco se apoya en el de la plantilla, que no se puede borrar mientras exista.
  code() { api -o /dev/null -w '%{http_code}' "$@"; }
  [ "$(code -X PATCH -H 'content-type: application/json' -d '{"template": true}' "$SERVER_URL/api/instances/$ID2")" = 200 ] \
    || fail "no se pudo marcar la plantilla"
  run_task "/api/instances/$ID2/clone" '{"name": "e2e-enlazado", "node": "local", "linked": true}' 60
  clon="$(api "$SERVER_URL/api/instances/e2e-enlazado")"
  ID3="$(echo "$clon" | jq -r .id)"
  [ "$(echo "$clon" | jq -r .linked_to)" = "$ID2" ] || fail "el clon no apunta a su plantilla: $clon"
  qemu-img info "$NFS_DIR/vms/$ID3/disk0.qcow2" | grep "backing file: ../$ID2/disk0.qcow2" >/dev/null \
    || fail "el disco del clon no se apoya en el de la plantilla"
  [ "$(code -X DELETE "$SERVER_URL/api/instances/$ID2")" = 409 ] || fail "se pudo borrar una plantilla con clones"
  nidal vm start e2e-enlazado
  IP="$(echo "$clon" | jq -r .ip)"
  wait_ssh 120 || fail "SSH no respondió en el clon enlazado ($IP)"
  [ "$(ssh_vm cat /var/marca-nfs)" = nidal ] || fail "el clon enlazado no lee los datos de la plantilla"
  nidal vm delete e2e-enlazado
  [ -f "$NFS_DIR/vms/$ID2/disk0.qcow2" ] || fail "borrar el clon enlazado borró los discos de la plantilla"
  nidal vm delete e2e-nfs
  [ ! -e "$NFS_DIR/vms/$ID2" ] || fail "borrar la VM no borró sus discos del NFS"
  IP="$IP_NODO"
  # v0.50.1: con el NAS caído se puede desactivar, y al activarlo se monta desde su dirección nueva.
  store() { api -o /dev/null -w '%{http_code}' -X PATCH -H 'content-type: application/json' -d "$1" "$SERVER_URL/api/backup-stores/nas"; }
  [ "$(store '{"export": "/otra"}')" = 409 ] || fail "se cambió la dirección de un almacén activado"
  nft 'add table ip nidal_e2e_nfs; add chain ip nidal_e2e_nfs in { type filter hook input priority -10; }; add rule ip nidal_e2e_nfs in tcp dport 2049 drop'
  t0=$SECONDS; st="$(store '{"enabled": false}')"
  for _ in $(seq 60); do
    mountpoint -q "$WORK/backup-stores/nas" || mountpoint -q "$WORK2/backup-stores/nas" || break
    sleep 1
  done
  echo "desactivado con el servidor caído en $((SECONDS - t0)) s"
  nft delete table ip nidal_e2e_nfs
  [ "$st" = 204 ] || fail "no se pudo desactivar el almacén: $st"
  ! mountpoint -q "$WORK/backup-stores/nas" || fail "desactivado, sigue montado en el control"
  ! mountpoint -q "$WORK2/backup-stores/nas" || fail "desactivado, sigue montado en el nodo"
  mkdir "$NFS_DIR/mudado"
  [ "$(store "$(jq -nc --arg e "$NFS_DIR/mudado" '{export: $e, enabled: true}')")" = 204 ] || fail "no se pudo cambiar la dirección"
  for d in "$WORK" "$WORK2"; do
    for _ in $(seq 60); do mountpoint -q "$d/backup-stores/nas" && break; sleep 1; done
    findmnt -no SOURCE "$d/backup-stores/nas" | grep -q '/mudado$' || fail "no se montó la dirección nueva en $d"
  done
  [ "$(api -o /dev/null -w '%{http_code}' -X DELETE "$SERVER_URL/api/backup-stores/nas")" = 204 ] \
    || fail "no se pudo quitar el almacén"
  ! mountpoint -q "$WORK/backup-stores/nas" || fail "el almacén sigue montado en el control"
  ! mountpoint -q "$WORK2/backup-stores/nas" || fail "el almacén sigue montado en el nodo"
else
  log "5b. sin exportfs o mount.nfs: se omite la prueba del almacén NFS"
fi

if [ -n "${NIDAL_TEST_S3:-}" ]; then
  log "5d. v0.42: copia a un S3 y a imagen en el otro nodo"
  S3="$(jq -nc --arg e "$NIDAL_TEST_S3" '{name: "nube", s3: {endpoint: $e, region: "us-east-1", bucket: "copias", prefix: "e2e",
    access_key: "clave", secret_key: "secreto-de-prueba"}}')"
  jpost /api/backup-stores "$S3" | jq -e '.s3.bucket == "copias" and (.s3 | has("secret_key") | not)' >/dev/null \
    || fail "no se creó el almacén S3"
  run_task "/api/instances/$ID/backup" '{"store": "nube"}' 300
  BID="$(api "$SERVER_URL/api/backups" | jq -r '.[] | select(.store == "nube") | .id')"
  [ -n "$BID" ] || fail "la copia no figura en el almacén nube"
  run_task "/api/backups/$BID/verify" '{}' 300
  # El otro nodo recibe las claves sin esperar a la próxima vuelta del reconciliador.
  for _ in $(seq 60); do
    api "$SERVER_URL/api/stores" | jq -e '.[] | select(.name == "nube") | .problems == []' >/dev/null && break
    sleep 1
  done
  run_task "/api/backups/$BID/image" "$(jq -nc --arg n "$NODE" '{name: "de-s3", node: $n}')" 300
  [ -f "$WORK2/images/de-s3.qcow2" ] || fail "la imagen no se creó en el nodo"
  api -X DELETE "$SERVER_URL/api/backups/$BID" >/dev/null
  api -X DELETE "$SERVER_URL/api/backup-stores/nube" >/dev/null
  ! ls -d "$WORK"/backups/.s3.part-* "$WORK2"/backups/.s3.part-* 2>/dev/null || fail "quedaron carpetas temporales"
else
  log "5d. sin NIDAL_TEST_S3: se omite la prueba del almacén S3"
fi

log "6. limpieza"
nidal vm delete e2e-nodo
[ "$(systemctl is-active "nidal-vm-$ID" || true)" != active ] || fail "la unidad sigue activa tras delete"
[ "$(systemctl is-active "nidal-tpm-$ID" || true)" != active ] || fail "el TPM sigue activo tras delete"
[ ! -e "$WORK/instances/$ID" ] || fail "quedó el directorio de la instancia"

log "OK"
