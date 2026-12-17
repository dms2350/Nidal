#!/usr/bin/env bash
# T16: descarga y verifica la imagen debian-13 en <data-dir>/images/debian-13.qcow2.
# Idempotente: si el archivo ya existe y su SHA512 coincide, no descarga nada.
# Uso: sudo bash scripts/fetch-image.sh [data-dir]   (por defecto /var/lib/nidal-dev)
set -euo pipefail

DATA_DIR="${1:-/var/lib/nidal-dev}"
BASE_URL="https://cloud.debian.org/images/cloud/trixie/latest"
FILE="debian-13-genericcloud-amd64.qcow2"
DEST="$DATA_DIR/images/debian-13.qcow2"

mkdir -p "$DATA_DIR/images"
tmp="$(mktemp -d "$DATA_DIR/images/.fetch.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

curl -fsSL --retry 3 -o "$tmp/SHA512SUMS" "$BASE_URL/SHA512SUMS"
expected="$(awk -v f="$FILE" '$2 == f { print $1 }' "$tmp/SHA512SUMS")"
[ -n "$expected" ] || { echo "SHA512SUMS no lista $FILE" >&2; exit 1; }

if [ -f "$DEST" ] && echo "$expected  $DEST" | sha512sum -c --status; then
  echo "debian-13 ya está descargada y verificada: $DEST"
  exit 0
fi

echo "descargando $FILE ..."
# Barra de progreso solo en una terminal; en logs (CI, ssh sin tty) ensucia la salida.
if [ -t 2 ]; then progress=--progress-bar; else progress=-sS; fi
curl -fL "$progress" --retry 3 -o "$tmp/$FILE" "$BASE_URL/$FILE"
(cd "$tmp" && grep -F "  $FILE" SHA512SUMS | sha512sum -c -)
chmod 0644 "$tmp/$FILE"
mv "$tmp/$FILE" "$DEST"
echo "listo: $DEST"
