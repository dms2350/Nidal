#!/usr/bin/env bash
# T71: instalación completa desde la ISO real en QEMU y arranque del disco instalado.
#
#   tests/iso-install.sh --iso <ruta> --firmware uefi-sb|bios --media usb|cdrom --answers <fichero> [--keep]
#
# 1. La ISO arranca (USB en OVMF Secure Boot, o CD en SeaBIOS) con un segundo CD "NIDAL-AUTO" que
#    lleva las respuestas; el instalador del live instala solo y apaga (NIDAL-INSTALL-OK por la serie).
# 2. Se arranca SOLO el disco con el mismo firmware, las mismas vars y la misma disposición de NIC
#    (root-port 1 -> enp1s0), y se comprueban HTTPS, login, SSH, cortafuegos, red y Secure Boot.
# No necesita root: red de usuario de QEMU y /dev/kvm (o NIDAL_NO_KVM=1, mucho más lento).
set -euo pipefail

ISO="" FW="" MEDIA="" ANS="" KEEP=0 OUT="${OUT:-$PWD}"
SSH_PORT="${SSH_PORT:-2222}" HTTPS_PORT="${HTTPS_PORT:-18443}" PROBE_PORT="${PROBE_PORT:-19999}"
OVMF=/usr/share/OVMF
while [ $# -gt 0 ]; do
  case "$1" in
    --iso) ISO="$2"; shift 2 ;;
    --firmware) FW="$2"; shift 2 ;;
    --media) MEDIA="$2"; shift 2 ;;
    --answers) ANS="$2"; shift 2 ;;
    --keep) KEEP=1; shift ;;
    *) echo "opción desconocida: $1" >&2; exit 2 ;;
  esac
done
[ -f "$ISO" ] && [ -f "$ANS" ] || { echo "faltan --iso y --answers" >&2; exit 2; }
case "$FW" in bios | uefi-sb) ;; *) echo "--firmware: bios o uefi-sb" >&2; exit 2 ;; esac
case "$MEDIA" in usb | cdrom) ;; *) echo "--media: usb o cdrom" >&2; exit 2 ;; esac
for t in qemu-system-x86_64 qemu-img xorriso ssh ssh-keygen curl; do command -v "$t" >/dev/null || { echo "falta $t" >&2; exit 2; }; done
ACCEL=kvm; [ -z "${NIDAL_NO_KVM:-}" ] || ACCEL=tcg

log() { printf '[iso] %s\n' "$*"; }
fail() { log "FALLO: $*"; exit 1; }
WORK="$(mktemp -d)"; PIDFILE="$WORK/pid"
stop_vm() { [ -f "$PIDFILE" ] && kill "$(cat "$PIDFILE")" 2>/dev/null || true; rm -f "$PIDFILE"; }
cleanup() {
  code=$?
  stop_vm
  if [ "$code" -ne 0 ]; then
    log "--- final de install.log ---"; tail -n 25 "$WORK/install.log" 2>/dev/null || true
    log "--- final de boot.log ---"; tail -n 25 "$WORK/boot.log" 2>/dev/null || true
  fi
  if [ "$code" -ne 0 ] || [ "$KEEP" -eq 1 ]; then
    cp "$WORK/install.log" "$OUT/iso-install-$FW-$MEDIA.log" 2>/dev/null || true
    cp "$WORK/boot.log" "$OUT/iso-boot-$FW-$MEDIA.log" 2>/dev/null || true
  fi
  rm -rf "$WORK"
  exit "$code"
}
trap cleanup EXIT

# --- respuestas con una clave SSH efímera ---
ssh-keygen -q -t ed25519 -N '' -C nidal-iso-test -f "$WORK/key"
mkdir "$WORK/auto"
sed "s|^ssh_authorized_keys = .*|ssh_authorized_keys = [\"$(cat "$WORK/key.pub")\"]|" "$ANS" >"$WORK/auto/nidal-answers.toml"
grep -q "$(cut -d' ' -f2 "$WORK/key.pub")" "$WORK/auto/nidal-answers.toml" || fail "no se pudo inyectar la clave en las respuestas"
PW="$(sed -n 's/^password = "\(.*\)"/\1/p' "$ANS")"
HOSTNAME_EXPECTED="$(sed -n 's/^hostname = "\(.*\)"/\1/p' "$ANS")"
STATIC=0; grep -q '^mode = "static"' "$ANS" && STATIC=1
xorriso -as mkisofs -quiet -V NIDAL-AUTO -o "$WORK/auto.iso" "$WORK/auto" 2>/dev/null
qemu-img create -q -f qcow2 "$WORK/disk.qcow2" 20G

# --- firmware, NIC y disco comunes a la instalación y al arranque ---
FWARGS=(-machine "q35,accel=$ACCEL")
if [ "$FW" = uefi-sb ]; then
  cp "$OVMF/OVMF_VARS_4M.ms.fd" "$WORK/vars.fd"
  FWARGS=(-machine "q35,smm=on,accel=$ACCEL" -global driver=cfi.pflash01,property=secure,value=on
    -drive "if=pflash,format=raw,unit=0,file=$OVMF/OVMF_CODE_4M.secboot.fd,readonly=on"
    -drive "if=pflash,format=raw,unit=1,file=$WORK/vars.fd")
fi
COMMON=("${FWARGS[@]}" -cpu host -smp 2 -m 2048 -display none
  -drive "file=$WORK/disk.qcow2,if=none,id=d0,format=qcow2" -device virtio-blk-pci,drive=d0,serial=nidaltest
  -device pcie-root-port,id=rp1,chassis=1,slot=1 -device virtio-net-pci,bus=rp1,netdev=n0)

# --- 1. instalación desatendida desde la ISO ---
if [ "$MEDIA" = usb ]; then
  MEDIAARGS=(-device qemu-xhci -drive "if=none,id=iso,file=$ISO,format=raw,readonly=on" -device usb-storage,drive=iso,bootindex=0
    -drive "if=none,id=auto,file=$WORK/auto.iso,format=raw,media=cdrom,readonly=on" -device ide-cd,drive=auto,bus=ide.0)
else
  MEDIAARGS=(-drive "if=none,id=iso,file=$ISO,format=raw,media=cdrom,readonly=on" -device ide-cd,drive=iso,bus=ide.0,bootindex=0
    -drive "if=none,id=auto,file=$WORK/auto.iso,format=raw,media=cdrom,readonly=on" -device ide-cd,drive=auto,bus=ide.1)
fi
log "instalando ($FW, $MEDIA)"
T0=$(date +%s)
rc=0
timeout 1200 qemu-system-x86_64 "${COMMON[@]}" "${MEDIAARGS[@]}" -netdev user,id=n0 \
  -no-reboot -serial "file:$WORK/install.log" || rc=$?
T_INSTALL=$(($(date +%s) - T0))
[ "$rc" -ne 124 ] || fail "la instalación superó los 20 min"
grep -aq 'NIDAL-INSTALL-OK' "$WORK/install.log" || fail "no apareció NIDAL-INSTALL-OK en la serie"
grep -aq 'NIDAL-INSTALL-FAIL' "$WORK/install.log" && fail "NIDAL-INSTALL-FAIL en la serie"
log "instalación OK en $T_INSTALL s y QEMU terminó solo"

# --- 2. arranque del disco instalado ---
SSH=(ssh -p "$SSH_PORT" -i "$WORK/key" -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=3 -o LogLevel=ERROR root@127.0.0.1)
T1=$(date +%s)
qemu-system-x86_64 "${COMMON[@]}" \
  -netdev "user,id=n0,hostfwd=tcp::$SSH_PORT-:22,hostfwd=tcp::$HTTPS_PORT-:8443,hostfwd=tcp::$PROBE_PORT-:9999" \
  -serial "file:$WORK/boot.log" -daemonize -pidfile "$PIDFILE"
for i in $(seq 150); do
  curl -ks -f "https://127.0.0.1:$HTTPS_PORT/api/health" -o /dev/null && break
  kill -0 "$(cat "$PIDFILE")" 2>/dev/null || fail "QEMU terminó al arrancar el disco"
  [ "$i" -lt 150 ] || fail "https no responde en 5 min"
  sleep 2
done
T_BOOT=$(($(date +%s) - T1))
log "disco: https responde a los $T_BOOT s"

CODE="$(printf '{"username":"admin","password":"%s"}' "$PW" | curl -ks -o /dev/null -w '%{http_code}' -X POST \
  -H 'content-type: application/json' --data @- "https://127.0.0.1:$HTTPS_PORT/api/auth/login")"
case "$CODE" in 200 | 204) ;; *) fail "login admin: HTTP $CODE" ;; esac
log "login admin: HTTP $CODE"

"${SSH[@]}" true || fail "ssh con la clave no entra"
[ "$("${SSH[@]}" 'systemctl is-active nidal-server nftables systemd-networkd' | sort -u)" = active ] || fail "servicios inactivos"
"${SSH[@]}" 'nidal --version' >/dev/null || fail "nidal --version"
[ "$("${SSH[@]}" hostname)" = "$HOSTNAME_EXPECTED" ] || fail "hostname distinto de $HOSTNAME_EXPECTED"
[ "$("${SSH[@]}" "passwd -S root | cut -d' ' -f2")" = P ] || fail "root sin contraseña"
"${SSH[@]}" 'nft list table inet nidal_host' | grep -q 'policy drop' || fail "cortafuegos sin policy drop"
"${SSH[@]}" 'test -e /etc/ssh/ssh_host_ed25519_key' || fail "sin claves de host SSH"
"${SSH[@]}" 'test -s /etc/machine-id' || fail "machine-id vacío"
"${SSH[@]}" 'systemctl is-enabled unattended-upgrades.service || systemctl is-enabled apt-daily-upgrade.timer' >/dev/null || fail "unattended-upgrades no habilitado"
if [ "$FW" = uefi-sb ]; then
  "${SSH[@]}" "dmesg | grep -qi 'secure boot enabled'" || fail "Secure Boot no activo en el kernel instalado"
else
  "${SSH[@]}" '! test -d /sys/firmware/efi' || fail "arrancó por UEFI, no por BIOS"
fi
# ssh sin la clave de la prueba: el secreto (contraseña o frase de paso) va por SSH_ASKPASS.
printf '#!/bin/sh\nprintf %%s "$SECRET"\n' >"$WORK/ask"; chmod 700 "$WORK/ask"
ssh_with() { # ssh_with <secreto> <opciones>
  local secret="$1"; shift
  SECRET="$secret" SSH_ASKPASS="$WORK/ask" SSH_ASKPASS_REQUIRE=force DISPLAY=:0 setsid -w ssh -p "$SSH_PORT" -F /dev/null -o NumberOfPasswordPrompts=1 \
    -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 "$@" root@127.0.0.1 true 2>/dev/null
}
ssh_password() { ssh_with "$PW" -o PubkeyAuthentication=no -o PreferredAuthentications=password,keyboard-interactive; }
ssh_password && fail "ssh con contraseña aceptado"
# Cortafuegos: con un servicio escuchando en 9999 (control: responde por loopback) el puerto no responde desde fuera.
"${SSH[@]}" 'systemd-run -q --collect --unit=nidal-probe /usr/bin/systemd-socket-activate -a --inetd -l 9999 /usr/bin/echo hi' || fail "no se pudo abrir el puerto de prueba"
sleep 2
"${SSH[@]}" 'exec 3<>/dev/tcp/127.0.0.1/9999; read -t 3 -u 3 x; [ "$x" = hi ]' || { "${SSH[@]}" 'systemctl status nidal-probe --no-pager; ls /usr/bin/systemd-socket-activate; ss -lnt' >&2; fail "control: el servicio de prueba no responde por loopback"; }
if timeout 10 bash -c "exec 3<>/dev/tcp/127.0.0.1/$PROBE_PORT && read -t 3 -u 3 x && [ \"\$x\" = hi ]" 2>/dev/null; then
  fail "el puerto 9999 responde desde fuera: el cortafuegos no lo bloquea"
fi
if [ "$STATIC" = 1 ]; then
  "${SSH[@]}" 'ip -4 -o addr show' | grep -q '10.0.2.15/24' || fail "IP estática 10.0.2.15/24 ausente"
  "${SSH[@]}" 'resolvectl dns' | grep -q '10.0.2.3' || fail "DNS 10.0.2.3 ausente"
fi
"${SSH[@]}" '[ -z "$(find / -xdev \( -nouser -o -nogroup \) -print -quit)" ]' || fail "ficheros sin dueño conocido (¿el usuario que construyó la ISO?)"
# Hora y DNS desde la API, en un equipo de verdad: el DNS elegido manda, la red no se toca y se puede volver atrás.
API="https://127.0.0.1:$HTTPS_PORT/api"
printf '{"username":"admin","password":"%s"}' "$PW" | curl -ksf -o /dev/null -c "$WORK/cookies" -H 'content-type: application/json' --data @- "$API/auth/login"
# Con un error, enseña lo que contestó la API.
api_curl() { local r; r="$(curl -ksS --fail-with-body -b "$WORK/cookies" -H 'content-type: application/json' "$@")" || { echo "$r" >&2; return 1; }; echo "$r"; }
put_settings() { api_curl -X PUT -d "$1" "$API/nodes/local/settings"; }
RED="$("${SSH[@]}" 'ip -4 -br addr show br0; ip route')"
put_settings '{"timezone":"Asia/Tokyo","dns":{"servers":["10.0.2.3"],"search":"casa.lan"}}' | grep '"timezone":"Asia/Tokyo"' >/dev/null || fail "no se guardó la hora o el DNS"
"${SSH[@]}" '[ "$(date +%Z)" = JST ] && [ "$(cat /etc/timezone)" = Asia/Tokyo ]' || fail "zona horaria sin cambiar"
"${SSH[@]}" 'resolvectl dns | grep -q "^Global: 10.0.2.3" && resolvectl domain | grep "^Global:" | grep -q "casa.lan" && grep -q "^search.*casa.lan" /etc/resolv.conf' || { "${SSH[@]}" 'resolvectl status; cat /etc/resolv.conf' >&2; fail "DNS elegido ausente"; }
put_settings '{"dns":{"servers":[]}}' | grep '"servers":\[\]' >/dev/null || fail "no se volvió al DNS de la red"
"${SSH[@]}" '! resolvectl dns | grep -q "^Global: 10" && resolvectl dns br0 | grep -q 10.0.2.3' || fail "el DNS de la red no volvió"
[ "$("${SSH[@]}" 'ip -4 -br addr show br0; ip route')" = "$RED" ] || fail "la red del equipo cambió"
log "hora y DNS desde la API: ok"
# Acceso SSH desde la API: la contraseña solo entra mientras está activada, y la llave que crea Nidal, con su frase.
SSHAPI="$API/nodes/local/ssh"
api_curl -X PUT -d '{"password":true}' "$SSHAPI" | grep '"password":true' >/dev/null || fail "no se activó ssh con contraseña"
ssh_password || fail "ssh con contraseña activado y no entra"
api_curl -X PUT -d '{"password":false}' "$SSHAPI" | grep '"password":false' >/dev/null || fail "no se desactivó ssh con contraseña"
ssh_password && fail "ssh con contraseña desactivado y entra"
(umask 077; api_curl -d '{"passphrase":"una frase de paso"}' "$SSHAPI/new-key" | sed 's/.*"private_key":"\([^"]*\)".*/\1/; s/\\n/\n/g' >"$WORK/nidal.key")
ssh_with 'una frase de paso' -i "$WORK/nidal.key" -o PreferredAuthentications=publickey || fail "la llave creada por Nidal no entra"
"${SSH[@]}" true || fail "la clave de la instalación ya no entra"
log "acceso SSH desde la API: ok"
# Contenedores: bajar la plantilla, crear uno, entrar, apagarlo y que no quede nada conectado.
T2=$(date +%s)
TASK="$(api_curl -X POST "$API/container-templates/alpine.ct" | grep -o '"task_id":"[^"]*"' | cut -d'"' -f4)"
for _ in $(seq 90); do STATE="$(api_curl "$API/tasks/$TASK" | grep -o '"status":"[a-z]*"' | head -1)"; case "$STATE" in *queued* | *running*) sleep 2 ;; *) break ;; esac; done
[ "$STATE" = '"status":"succeeded"' ] || { api_curl "$API/tasks/$TASK" >&2; fail "plantilla de contenedor: $STATE"; }
CT="$(api_curl -d '{"name":"ct1","template":"alpine.ct","vcpus":1,"memory_mb":128,"disk_gb":1,"password":"solo-de-prueba"}' "$API/containers" | sed 's/^{"id":"\([^"]*\)".*/\1/')"
[ -n "$CT" ] || { "${SSH[@]}" 'journalctl -n 40 --no-pager' >&2; fail "no se creó el contenedor"; }
"${SSH[@]}" "lxc-attach -P /run/nidal/$CT/lxc -n $CT -- sh -c '[ \"\$(hostname)\" = ct1 ] && [ \"\$(id -u)\" = 0 ] && ! mknod /tmp/x b 8 0 2>/dev/null'" || { "${SSH[@]}" 'journalctl -n 40 --no-pager' >&2; fail "contenedor mal configurado"; }
"${SSH[@]}" "[ \"\$(stat -c %u /proc/\$(lxc-info -P /run/nidal/$CT/lxc -n $CT -pH))\" -ge 1879048192 ]" || fail "contenedor con privilegios"
sleep 8
api_curl -X POST -d '{}' "$API/instances/ct1/stop" >/dev/null || fail "el contenedor no se apagó"
"${SSH[@]}" '! ls /sys/block/nbd*/pid 2>/dev/null && ! ip link show lxcbr0 2>/dev/null' >/dev/null || fail "quedan discos conectados, o el puente de LXC"
api_curl -X DELETE "$API/instances/ct1" >/dev/null || fail "no se borró el contenedor"
# Con systemd: la consola web pide usuario, y al reiniciarse desde dentro vuelve entero y dueño de sus ficheros.
TASK="$(api_curl -X POST "$API/container-templates/debian-13.ct" | grep -o '"task_id":"[^"]*"' | cut -d'"' -f4)"
for _ in $(seq 90); do STATE="$(api_curl "$API/tasks/$TASK" | grep -o '"status":"[a-z]*"' | head -1)"; case "$STATE" in *queued* | *running*) sleep 2 ;; *) break ;; esac; done
[ "$STATE" = '"status":"succeeded"' ] || { api_curl "$API/tasks/$TASK" >&2; fail "plantilla Debian: $STATE"; }
CT="$(api_curl -d '{"name":"ct2","template":"debian-13.ct","vcpus":2,"memory_mb":512,"disk_gb":2,"password":"solo-de-prueba"}' "$API/containers" | sed 's/^{"id":"\([^"]*\)".*/\1/')"
[ -n "$CT" ] || { "${SSH[@]}" 'journalctl -n 40 --no-pager' >&2; fail "no se creó el contenedor con Debian"; }
# Sano, y distinto del proceso 1 que se le diga; escribe el de ahora.
ct_up() { "${SSH[@]}" "D='lxc-attach -P /run/nidal/$CT/lxc -n $CT --'; for i in \$(seq 40); do P=\$(lxc-info -P /run/nidal/$CT/lxc -n $CT -pH 2>/dev/null); S=\$(\$D systemctl is-system-running 2>/dev/null); [ \"\$P\" != '$1' ] && [ \"\$S\" = running ] && [ \"\$(\$D stat -c %u /root)\" = 0 ] && { echo \$P; exit 0; }; sleep 1; done; \$D systemctl --failed --no-legend --plain >&2; exit 1"; }
P="$(ct_up '')" || fail "el Debian del contenedor no arrancó sano"
for ORDER in "systemctl reboot" reboot; do
  "${SSH[@]}" "timeout 5 lxc-attach -P /run/nidal/$CT/lxc -n $CT -- $ORDER" >/dev/null 2>&1 || true
  P="$(ct_up "$P")" || fail "el contenedor no volvió sano tras «$ORDER»"
done
python3 -I tests/console.py "$HTTPS_PORT" "$WORK/cookies" ct2 solo-de-prueba || fail "consola web de un contenedor"
api_curl -X POST -d '{}' "$API/instances/ct2/stop" >/dev/null && api_curl -X DELETE "$API/instances/ct2" >/dev/null || fail "no se borró el contenedor con Debian"
log "contenedores: ok ($(($(date +%s) - T2)) s)"
# Actualizaciones de Debian desde la API: buscar e instalar, con el apt de verdad.
updates() { api_curl "$@" "$API/nodes/local/updates"; }
apt_action() {
  updates -X POST -d "{\"action\":\"$1\"}" || return 1
  for _ in $(seq 150); do updates | grep '"state":"running"' >/dev/null || break; sleep 2; done
  updates | grep '"state":"idle"' >/dev/null
}
# Otro intento si coincide con el apt diario de Debian, que tiene cogidas las listas.
apt_action refresh || { sleep 20; apt_action refresh; } || { "${SSH[@]}" 'journalctl -u nidal-apt --no-pager -n 30' >&2; fail "buscar actualizaciones"; }
SEEN="$(updates | grep -o '"checked_at":[0-9]*' | cut -d: -f2)"
[ $(($("${SSH[@]}" 'date +%s') - SEEN)) -lt 300 ] || fail "checked_at no es de ahora: $SEEN"
log "actualizaciones pendientes: $(updates | grep -o '"name":' | wc -l)"
apt_action install || { "${SSH[@]}" 'journalctl -u nidal-apt --no-pager -n 30' >&2; fail "instalar actualizaciones"; }
updates | grep '"packages":\[\]' >/dev/null || fail "quedan actualizaciones después de instalarlas"
log "actualizaciones de Debian desde la API: ok"
log "OK ($FW, $MEDIA): instalación $T_INSTALL s, arranque hasta https $T_BOOT s"
