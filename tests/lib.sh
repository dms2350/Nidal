# Funciones comunes de los e2e (se cargan con `source`). Cada script define antes:
# WORK, RUN_DIR, SERVER_BIN, CLI_BIN, PORT y SERVER_URL, y después instala `trap cleanup EXIT`.
SERVER_PID=""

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

# start_server [opciones extra del servidor]
start_server() {
  "$SERVER_BIN" --data-dir "$WORK" --run-dir "$RUN_DIR" --listen "127.0.0.1:$PORT" "$@" >>"$WORK/server.log" 2>&1 &
  SERVER_PID=$!
  for _ in $(seq 100); do
    curl -fs --cacert "$WORK/tls/ca.pem" "$SERVER_URL/api/health" >/dev/null 2>&1 && return 0
    kill -0 "$SERVER_PID" 2>/dev/null || fail "el servidor terminó al arrancar"
    sleep 0.2
  done
  fail "el servidor no responde"
}
