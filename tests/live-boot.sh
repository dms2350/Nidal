#!/usr/bin/env bash
# T69: arranca el medio live de la ISO en QEMU hasta la TUI del instalador.
#
#   tests/live-boot.sh --iso <ruta> --firmware bios|uefi-sb [--keep]
#
# - bios: la ISO va como CD en SeaBIOS. uefi-sb: va como usb-storage en OVMF Secure Boot (claves de
#   Microsoft). Se exige: menú de GRUB y línea del instalador por la serie, captura de la TUI
#   (VGA, guardada como PNG), `ss -lnt` sin sockets a la escucha y, en UEFI, Secure Boot activo.
# - `ss` y `dmesg` se ejecutan en la shell de depuración de tty2 (autologin de root, ver D52),
#   tecleando con `sendkey` del monitor de QEMU, y su salida se lee por la serie.
# Necesita /dev/kvm (o NIDAL_NO_KVM=1, más lento), qemu-system-x86_64, ovmf y python3. Sin root.
set -euo pipefail

ISO="" FW="" KEEP=0 OUT="${OUT:-$PWD}"
while [ $# -gt 0 ]; do
  case "$1" in
    --iso) ISO="$2"; shift 2 ;;
    --firmware) FW="$2"; shift 2 ;;
    --keep) KEEP=1; shift ;;
    *) echo "opción desconocida: $1" >&2; exit 2 ;;
  esac
done
[ -f "$ISO" ] || { echo "falta --iso" >&2; exit 2; }
case "$FW" in bios | uefi-sb) ;; *) echo "--firmware: bios o uefi-sb" >&2; exit 2 ;; esac
OVMF=/usr/share/OVMF
ACCEL=kvm; [ -z "${NIDAL_NO_KVM:-}" ] || ACCEL=tcg

log() { printf '[live] %s\n' "$*"; }
fail() { log "FALLO: $*"; exit 1; }
WORK="$(mktemp -d)"
cleanup() {
  code=$?
  [ -f "$WORK/pid" ] && kill "$(cat "$WORK/pid")" 2>/dev/null || true
  if [ "$code" -ne 0 ]; then log "--- serie ---"; tail -n 25 "$WORK/serial.log" 2>/dev/null || true; fi
  if [ "$KEEP" -eq 1 ] || [ "$code" -ne 0 ]; then cp "$WORK/serial.log" "$OUT/live-serial-$FW.log" 2>/dev/null || true; fi
  rm -rf "$WORK"
  exit "$code"
}
trap cleanup EXIT

qemu-img create -q -f qcow2 "$WORK/disk.qcow2" 20G
base=(-machine "q35,accel=$ACCEL" -cpu max -smp 2 -m 2048 -display none -vga std
  -serial "file:$WORK/serial.log" -monitor "unix:$WORK/mon,server,nowait"
  -drive "file=$WORK/disk.qcow2,if=none,id=d0" -device virtio-blk-pci,drive=d0,serial=nidaltest
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0
  -daemonize -pidfile "$WORK/pid")
if [ "$FW" = bios ]; then
  qemu-system-x86_64 "${base[@]}" -cdrom "$ISO" -boot d
else
  cp "$OVMF/OVMF_VARS_4M.ms.fd" "$WORK/vars.fd"
  qemu-system-x86_64 "${base[@]}" -machine "q35,smm=on,accel=$ACCEL" \
    -global driver=cfi.pflash01,property=secure,value=on \
    -drive "if=pflash,format=raw,unit=0,file=$OVMF/OVMF_CODE_4M.secboot.fd,readonly=on" \
    -drive "if=pflash,format=raw,unit=1,file=$WORK/vars.fd" \
    -device qemu-xhci -drive "if=none,id=usb0,file=$ISO,format=raw,readonly=on" \
    -device usb-storage,drive=usb0,bootindex=0
fi

wait_for() { # patrón segundos descripción
  for _ in $(seq "$2"); do
    grep -aq -- "$1" "$WORK/serial.log" 2>/dev/null && return 0
    kill -0 "$(cat "$WORK/pid")" 2>/dev/null || fail "QEMU terminó esperando: $3"
    sleep 1
  done
  fail "tiempo agotado esperando: $3"
}

T0=$(date +%s)
wait_for 'Instalar Nidal' 120 'menú de GRUB por la serie'
log "menú de GRUB visible ($(($(date +%s) - T0)) s)"
wait_for 'NIDAL-INSTALLER-START' 240 'línea del instalador por la serie'
log "línea del instalador en la serie ($(($(date +%s) - T0)) s)"
sleep 8 # tiempo para que la TUI pinte tty1

shot() { # destino.png: captura de la pantalla VGA; devuelve 1 si está vacía
  python3 -I - "$WORK/mon" "$WORK/screen.ppm" "$1" <<'PY'
import socket, sys, time, zlib, struct
mon, ppm, png = sys.argv[1:4]
s = socket.socket(socket.AF_UNIX); s.connect(mon); time.sleep(0.3); s.recv(65536)
def hmp(cmd, wait=0.2):
    s.send((cmd + "\n").encode()); time.sleep(wait); s.recv(65536)
hmp(f"screendump {ppm}", 1.0)
d = open(ppm, "rb").read()
parts = d.split(b"\n", 3)          # P6 / w h / 255 / datos
w, h = map(int, parts[1].split()); raw = parts[3]
rows = b"".join(b"\0" + raw[y*w*3:(y+1)*w*3] for y in range(h))
def chunk(t, b): c = struct.pack(">I", len(b)) + t + b; return c + struct.pack(">I", zlib.crc32(t + b))
open(png, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
nonblack = sum(1 for i in range(0, len(raw), 3) if raw[i] or raw[i+1] or raw[i+2])
print(f"captura {w}x{h}, píxeles con contenido: {nonblack}")
sys.exit(0 if nonblack > 2000 else 1)
PY
}
shot "$OUT/live-tui-$FW.png" || fail "la pantalla de tty1 está vacía"
log "TUI en tty1 capturada: $OUT/live-tui-$FW.png"

# Shell de depuración en tty2: se teclea con sendkey y la salida va a la serie.
type_cmd() {
  python3 -I - "$WORK/mon" "$1" <<'PY'
import socket, sys, time
mon, text = sys.argv[1:3]
s = socket.socket(socket.AF_UNIX); s.connect(mon); time.sleep(0.3); s.recv(65536)
M = {" ": "spc", "-": "minus", "/": "slash", ".": "dot", ">": "shift-dot", "|": "shift-backslash", "_": "shift-minus", "\n": "ret"}
for c in text:
    k = M.get(c) or ("shift-" + c.lower() if c.isupper() else c)
    s.send(f"sendkey {k}\n".encode()); time.sleep(0.06); s.recv(65536)
PY
}
python3 -I - "$WORK/mon" <<'PY'
import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); time.sleep(0.3); s.recv(65536)
s.send(b"sendkey alt-f2\n"); time.sleep(0.5)
PY
sleep 6
type_cmd $'echo NIDAL-SS-BEGIN>/dev/ttyS0\n'
type_cmd $'ss -lnt>/dev/ttyS0\n'
type_cmd $'echo NIDAL-SS-END>/dev/ttyS0\n'
shot "$OUT/live-tty2-$FW.png" || true
wait_for 'NIDAL-SS-END' 40 'salida de ss -lnt (¿shell de tty2?)'
SS="$(sed -n '/NIDAL-SS-BEGIN/,/NIDAL-SS-END/p' "$WORK/serial.log" | tr -d '\r' | grep -v 'NIDAL-SS')"
log "ss -lnt:"; printf '%s\n' "$SS" | sed 's/^/        /'
! printf '%s\n' "$SS" | grep -q 'LISTEN' || fail "hay sockets a la escucha en el live"
printf '%s\n' "$SS" | grep -q 'State' || fail "ss no produjo salida"
log "ss -lnt vacío: ok"

if [ "$FW" = uefi-sb ]; then
  type_cmd $'dmesg|grep -i secure>/dev/ttyS0\n'
  type_cmd $'echo NIDAL-DM-END>/dev/ttyS0\n'
  wait_for 'NIDAL-DM-END' 40 'salida de dmesg'
  grep -aqi 'secure boot enabled' "$WORK/serial.log" || fail "Secure Boot no activo en el kernel del live"
  log "kernel del live: $(grep -ai 'secure boot enabled' "$WORK/serial.log" | head -n1 | tr -d '\r')"
fi
log "OK ($FW, $(($(date +%s) - T0)) s)"
