#!/bin/sh
# Hook de mmdebstrap (--customize-hook): $1 es la raíz del chroot. Se ejecuta en el host.
# Entorno: NIDAL_DEB_NAME (.deb de Nidal ya copiado en /tmp), NIDAL_DEBS_OUT (destino de
# grub-cloud-amd64) y NIDAL_DEB_CACHE (caché de .deb).
set -eu
R="$1"
OVERLAY="$(cd "$(dirname "$0")" && pwd)/overlay"
c() { chroot "$R" "$@"; }

# 1. Dueño y permisos del overlay: llega con el usuario de la máquina que construye, y desde drvfs como 777.
(cd "$OVERLAY" && find . \( -type d -o -type f \)) | while read -r p; do chown 0:0 "$R/$p"; done
(cd "$OVERLAY" && find . -type d) | while read -r d; do chmod 755 "$R/$d"; done
(cd "$OVERLAY" && find . -type f) | while read -r f; do chmod 644 "$R/$f"; done

# 2. El overlay trae las fuentes reales de apt; se apartan mientras la construcción usa las suyas.
mv "$R/etc/apt/sources.list.d/debian.sources" "$R/etc/apt/debian.sources.pending"

# 3. El .deb de Nidal (mmdebstrap --include con rutas locales pierde el fichero en /tmp a mitad
# de la instalación).
c apt-get install -y --no-install-recommends "/tmp/$NIDAL_DEB_NAME"
rm -f "$R/tmp/$NIDAL_DEB_NAME"

# 4. grub-cloud-amd64 va suelto: su postinst necesita un /boot real y se instala con el disco montado.
mkdir -p "$NIDAL_DEBS_OUT"
rm -f "$NIDAL_DEBS_OUT"/*.deb
c sh -c 'cd /tmp && apt-get download grub-cloud-amd64'
mv "$R"/tmp/grub-cloud-amd64_*.deb "$NIDAL_DEBS_OUT"/

# 5. La caché de .deb sobrevive entre construcciones (snapshot.debian.org no debe saturarse).
if [ -n "${NIDAL_DEB_CACHE:-}" ]; then
  mkdir -p "$NIDAL_DEB_CACHE"
  for d in "$R"/var/cache/apt/archives/*.deb; do
    case "$d" in */nidal_*) ;; *) cp -n "$d" "$NIDAL_DEB_CACHE"/ ;; esac
  done
fi

# 6. Identidad: nada de claves de host, hostname ni machine-id heredados de la construcción.
rm -f "$R"/etc/ssh/ssh_host_*
: >"$R/etc/hostname"
: >"$R/etc/machine-id"
rm -f "$R/var/lib/dbus/machine-id"
echo 'LANG=C.UTF-8' >"$R/etc/default/locale"

# 7. Servicios; resolv.conf lo gestiona systemd-resolved.
c systemctl enable nftables.service systemd-networkd.service systemd-resolved.service systemd-timesyncd.service
rm -f "$R/etc/resolv.conf"
ln -s ../run/systemd/resolve/stub-resolv.conf "$R/etc/resolv.conf"

# 8. Las fuentes de apt de la construcción (snapshot) no se quedan: las reales son las del overlay.
rm -f "$R/etc/apt/sources.list"
mv "$R/etc/apt/debian.sources.pending" "$R/etc/apt/sources.list.d/debian.sources"
c apt-get clean
rm -rf "$R"/var/lib/apt/lists/*
