#!/usr/bin/env bash
# T38: test E2E del backend de la Fase 2 (ISOs, descargas sin SSRF, VM desde ISO, métricas,
# consola VNC, CD en caliente, clonado de disco y UI embebida).
# Requiere root, KVM, systemd, xorriso, nc (OpenBSD), jq, la imagen debian-13 y salida a Internet.
# Uso: sudo -E bash tests/e2e-fase2.sh   (desde la raíz del repositorio)
# Variables: IMAGES_DIR (/var/lib/nidal-dev/images), NIDAL_SERVER_BIN, NIDAL_BIN, E2E_ISO_URL
# (sustituye la ISO de Alpine; opcional E2E_ISO_SHA256) y E2E_CACHE_DIR (/var/cache/nidal-e2e):
# la ISO descargada se guarda ahí para no repetir la descarga; las ejecuciones siguientes la suben
# por PUT en lugar de descargarla. Para probar la descarga real otra vez: borrar esa carpeta.
set -euo pipefail

IMAGES_DIR="${IMAGES_DIR:-/var/lib/nidal-dev/images}"
CACHE_DIR="${E2E_CACHE_DIR:-/var/cache/nidal-e2e}"
SERVER_BIN="${NIDAL_SERVER_BIN:-target/debug/nidal-server}"
CLI_BIN="${NIDAL_BIN:-target/debug/nidal}"
ALPINE_BASE="https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64"
PORT=18443
SERVER_URL="https://localhost:$PORT"

[ "$(id -u)" -eq 0 ] || { echo "ejecutar como root" >&2; exit 2; }
[ -f "$IMAGES_DIR/debian-13.qcow2" ] || { echo "falta $IMAGES_DIR/debian-13.qcow2 (scripts/fetch-image.sh)" >&2; exit 2; }
for bin in jq nc xorriso curl; do
  command -v "$bin" >/dev/null || { echo "falta $bin" >&2; exit 2; }
done

WORK="$(mktemp -d /var/lib/nidal-e2e.XXXXXX)"
RUN_DIR="/run/nidal-e2e"
# Directorio propio (no el del host): las ISO y el clon que crea el test se borran con él.
mkdir "$WORK/images"
ln -s "$IMAGES_DIR/debian-13.qcow2" "$WORK/images/debian-13.qcow2"
export NIDAL_CONFIG="$WORK/cli.json"
export NIDAL_ADMIN_PASSWORD="e2e-$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')"
export NIDAL_PASSWORD="$NIDAL_ADMIN_PASSWORD"

# shellcheck source=tests/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
trap cleanup EXIT

api() { curl -sS --cacert "$WORK/tls/ca.pem" -H "Authorization: Bearer $TOKEN" "$@"; }
status() { api -o /dev/null -w '%{http_code}' "$@"; }
jpost() { api -X POST -H 'Content-Type: application/json' -d "$2" "$SERVER_URL$1"; }
jstatus() { status -X "$1" -H 'Content-Type: application/json' -d "$3" "$SERVER_URL$2"; }
expect() { [ "$1" = "$2" ] || fail "$3: se esperaba HTTP $2 y llegó $1"; }

# poll_task <id> <máx s>: imprime la tarea terminada (JSON)
poll_task() {
  local id=$1 max=$2 t
  for _ in $(seq "$max"); do
    t="$(api "$SERVER_URL/api/tasks/$id")"
    [ "$(echo "$t" | jq -r .status)" != running ] && { echo "$t"; return 0; }
    sleep 1
  done
  fail "la tarea $id sigue en curso tras $max s"
}

log "1. servidor y login"
start_server
nidal login --server "$SERVER_URL" --ca-cert "$WORK/tls/ca.pem"
TOKEN="$(jq -r .token "$NIDAL_CONFIG")"

log "2. UI embebida"
if curl -s --cacert "$WORK/tls/ca.pem" "$SERVER_URL/" | grep -q "Web UI no est"; then
  log "   omitido: la UI no está compilada en este binario (cd web && npm ci && npm run build)"
else
  curl -sI --cacert "$WORK/tls/ca.pem" "$SERVER_URL/" | tr -d '\r' >"$WORK/headers.txt"
  head -n1 "$WORK/headers.txt" | grep -q ' 200' || fail "GET / no es 200"
  grep -i '^content-security-policy:' "$WORK/headers.txt" | grep -q "script-src 'self' 'sha256-" \
    || fail "la CSP no lleva el hash del script inline"
  read -r code ctype < <(curl -s -o /dev/null -w '%{http_code} %{content_type}\n' --cacert "$WORK/tls/ca.pem" "$SERVER_URL/vms/x")
  [ "$code" = 200 ] && [ "${ctype%%;*}" = text/html ] || fail "/vms/x debería devolver el índice (200 text/html): $code $ctype"
  read -r code ctype < <(curl -s -o /dev/null -w '%{http_code} %{content_type}\n' --cacert "$WORK/tls/ca.pem" "$SERVER_URL/api/nope")
  [ "$code" = 404 ] && [ "${ctype%%;*}" = application/json ] || fail "/api/nope debería ser un 404 JSON: $code $ctype"
fi

log "3. SSRF"
expect "$(jstatus POST /api/isos/download '{"url":"http://127.0.0.1:18443/x.iso"}')" 400 "IP literal privada"
out="$(jpost /api/isos/download '{"url":"http://localhost:18443/x.iso","name":"x.iso"}')"
task="$(poll_task "$(echo "$out" | jq -r .task_id)" 30)"
[ "$(echo "$task" | jq -r .status)" = failed ] || fail "la descarga a localhost no falló: $task"
echo "$task" | jq -r .error | grep -qi 'bloquead' || fail "el error no menciona la dirección bloqueada: $(echo "$task" | jq -r .error)"

log "4. ISO de Alpine"
if [ -n "${E2E_ISO_URL:-}" ]; then
  ISO_URL="$E2E_ISO_URL"; ISO_NAME="$(basename "${ISO_URL%%\?*}")"; ISO_SHA="${E2E_ISO_SHA256:-}"
else
  read -r ISO_NAME ISO_SHA < <(curl -fsSL "$ALPINE_BASE/latest-releases.yaml" | awk '
    /^-/ { iso = ""; sha = ""; flavor = "" }
    /^  iso:/ { iso = $2 }
    /^  sha256:/ { sha = $2 }
    /^  flavor:/ { flavor = $2 }
    flavor == "alpine-virt" && iso != "" && sha != "" { print iso, sha; exit }')
  [ -n "$ISO_NAME" ] || fail "no se encontró alpine-virt en latest-releases.yaml"
  ISO_URL="$ALPINE_BASE/$ISO_NAME"
fi
mkdir -p "$CACHE_DIR"
if [ -n "$ISO_SHA" ] && [ -f "$CACHE_DIR/$ISO_NAME" ] && echo "$ISO_SHA  $CACHE_DIR/$ISO_NAME" | sha256sum -c --status; then
  log "   ISO en caché ($CACHE_DIR): se sube por PUT, sin descargarla otra vez"
  expect "$(status -X PUT -T "$CACHE_DIR/$ISO_NAME" "$SERVER_URL/api/isos/$ISO_NAME")" 201 "subida de la ISO en caché"
else
  body="$(jq -nc --arg url "$ISO_URL" --arg name "$ISO_NAME" --arg sha "$ISO_SHA" \
    '{url: $url, name: $name} + (if $sha == "" then {} else {sha256: $sha} end)')"
  out="$(jpost /api/isos/download "$body")"
  task="$(poll_task "$(echo "$out" | jq -r .task_id)" 300)"
  [ "$(echo "$task" | jq -r .status)" = succeeded ] || fail "la descarga falló: $task"
  echo "$task" | jq -e '(.log | length) > 0' >/dev/null || fail "el log de la descarga está vacío"
  find "$CACHE_DIR" -maxdepth 1 -name 'alpine-virt-*.iso' -delete
  cp "$WORK/images/$ISO_NAME" "$CACHE_DIR/$ISO_NAME"
fi
api "$SERVER_URL/api/images" | jq -e --arg n "$ISO_NAME" 'any(.[]; .name == $n and .format == "iso")' >/dev/null \
  || fail "$ISO_NAME no figura como ISO en /api/images"

log "5. subida y borrado de una ISO"
mkdir "$WORK/iso-src" && echo hola >"$WORK/iso-src/hola.txt"
xorriso -as mkisofs -quiet -o "$WORK/mini.iso" "$WORK/iso-src" >/dev/null 2>&1
expect "$(status -X PUT -T "$WORK/mini.iso" "$SERVER_URL/api/isos/mini.iso")" 201 "subida de mini.iso"
echo "esto no es una ISO" >"$WORK/falsa.iso"
expect "$(status -X PUT -T "$WORK/falsa.iso" "$SERVER_URL/api/isos/falsa.iso")" 400 "subida de un fichero que no es ISO"
[ ! -e "$WORK/images/falsa.iso" ] || fail "quedó el fichero que no era una ISO"
expect "$(status -X DELETE "$SERVER_URL/api/images/mini.iso")" 204 "borrado de mini.iso"

log "6. VM desde ISO"
body="$(jq -nc --arg iso "$ISO_NAME" '{image: $iso, vcpus: 1, memory_mb: 512, disk_gb: 2, name: "e2e-iso"}')"
vm="$(jpost /api/instances "$body")"
ID="$(echo "$vm" | jq -r .id)"
[ "$ID" != null ] || fail "no se creó la VM: $vm"
[ "$(echo "$vm" | jq -r '.cdroms[0]')" = "$ISO_NAME" ] || fail "el CD 0 no es la ISO: $vm"
banner="$( (sleep 2) | timeout 5 nc -U "$RUN_DIR/$ID/vnc.sock" | head -c 12)"
[ "$banner" = "RFB 003.008" ] || fail "el VNC no habla RFB: '$banner'"

log "6b. alta con disco de datos, segunda tarjeta y etiquetas, sin encender"
body="$(jq -nc --arg iso "$ISO_NAME" '{image: $iso, vcpus: 1, memory_mb: 512, disk_gb: 2, name: "e2e-alta", start: false,
  tags: ["prueba"], start_order: 2, data_disks: [{size_gb: 1}], extra_nics: [{network: "default", model: "e1000"}]}')"
vm="$(jpost /api/instances "$body")"
ID2="$(echo "$vm" | jq -r .id)"
echo "$vm" | jq -e '.observed_state == "stopped" and .tags == ["prueba"] and (.data_disks | map({slot, size_gb})) == [{slot: 1, size_gb: 1}]
  and .extra_nics[0].model == "e1000"' >/dev/null || fail "el alta no es la pedida: $vm"
[ "$(systemctl is-active "nidal-vm-$ID2" || true)" != active ] || fail "la VM se encendió sin pedirlo"
expect "$(status -X POST "$SERVER_URL/api/instances/$ID2/start")" 200 "arranque de la VM con disco y tarjeta"
[ "$(systemctl is-active "nidal-vm-$ID2" || true)" = active ] || fail "la VM no está encendida"
ip -o link | grep -q "nv$(echo "$ID2" | tr -d - | cut -c1-12)1" || fail "no existe el tap de la segunda tarjeta"
[ -s "$WORK/instances/$ID2/disk1.qcow2" ] || fail "no existe el disco de datos"
expect "$(status -X DELETE "$SERVER_URL/api/instances/$ID2")" 204 "borrado de la VM"
[ ! -e "$WORK/instances/$ID2" ] || fail "quedó el directorio de la instancia"

log "7. métricas"
# Cada ronda es de 5 s y una tasa necesita dos muestras: 20 s dan al menos dos puntos.
api -N --max-time 20 "$SERVER_URL/api/metrics/stream" >"$WORK/sse.txt" 2>/dev/null || true  # curl sale con 28 al agotar el tiempo
grep -q '^event: metrics' "$WORK/sse.txt" || fail "el SSE no emitió ningún evento"
grep -q "$ID" "$WORK/sse.txt" || fail "el SSE no incluye la VM"
[ "$(api "$SERVER_URL/api/instances/$ID/metrics" | jq length)" -ge 1 ] || fail "la VM no tiene puntos de métricas"

log "8. expulsar el CD en caliente"
out="$(api -X PUT -H 'Content-Type: application/json' -d '{"iso":null}' "$SERVER_URL/api/instances/$ID/cdroms/0")"
[ "$(echo "$out" | jq -r '.cdroms[0]')" = null ] || fail "el CD sigue montado: $out"

log "9. clonado del disco"
nidal vm stop --force e2e-iso
out="$(jpost "/api/instances/$ID/save-image" '{"name":"e2e-tpl"}')"
task="$(poll_task "$(echo "$out" | jq -r .task_id)" 120)"
[ "$(echo "$task" | jq -r .status)" = succeeded ] || fail "el clonado falló: $task"
api "$SERVER_URL/api/images" | jq -e 'any(.[]; .name == "e2e-tpl" and .format == "qcow2")' >/dev/null \
  || fail "e2e-tpl no figura en /api/images"

log "10. limpieza"
nidal vm delete e2e-iso
expect "$(status -X DELETE "$SERVER_URL/api/images/e2e-tpl")" 204 "borrado de e2e-tpl"
expect "$(status -X DELETE "$SERVER_URL/api/images/$ISO_NAME")" 204 "borrado de $ISO_NAME"
[ -z "$(systemctl list-units --plain --no-legend 'nidal-vm-*')" ] || fail "quedan unidades nidal-vm-*"
[ -z "$(ls "$WORK/instances" 2>/dev/null)" ] || fail "quedó un directorio de instancia"

log "OK"
