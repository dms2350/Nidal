set -u
export NVM_DIR=/home/pulse_15_b13v/.nvm; . $NVM_DIR/nvm.sh >/dev/null
W=$(mktemp -d /var/lib/nidal-e2e.XXXXXX); RUN=/run/nidal-e2e
mkdir $W/images; ln -s /var/lib/nidal-dev/images/debian-13.qcow2 $W/images/
export NIDAL_ADMIN_PASSWORD="ui-$(head -c 9 /dev/urandom | od -An -tx1 | tr -d ' \n')"
/home/pulse_15_b13v/nidal-target/debug/nidal-server --data-dir $W --run-dir $RUN --listen 127.0.0.1:18443 >$W/server.log 2>&1 &
SP=$!
cleanup() { kill $SP 2>/dev/null; wait $SP 2>/dev/null; for u in $(systemctl list-units --plain --no-legend 'nidal-vm-*' | awk '{print $1}'); do systemctl stop $u 2>/dev/null; done; rm -rf $W $RUN; }
trap cleanup EXIT
for i in $(seq 100); do curl -fs --cacert $W/tls/ca.pem https://localhost:18443/api/health >/dev/null && break; sleep 0.2; done
cd /root/pw && cp /tmp/ui.mjs . && BASE=https://localhost:18443 PASS=$NIDAL_ADMIN_PASSWORD node ui.mjs
rc=$?; echo rc=$rc; tail -5 $W/server.log; exit $rc
