#!/usr/bin/env bash
# Construye la ISO instalable de Nidal (ver docs/iso-plan.md). Siempre en Debian 13 (trixie):
# si el host no lo es (WSL Ubuntu, runner de GitHub) se relanza dentro de `docker run --privileged`.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=../iso/snapshot.env
. "$REPO/iso/snapshot.env"

usage() {
  cat <<USAGE
Uso: build-iso.sh --deb <nidal.deb> --installer <nidal-installer> [--out <dir>] [--stage rootfs|live|all] [--check-repro]

  --deb         paquete .deb de Nidal (cargo deb)
  --installer   binario nidal-installer (release)
  --out         directorio de salida (por defecto <repo>/target/iso)
  --stage       etapa a ejecutar: rootfs (rootfs.squashfs + debs), live (medio live) o all
  --check-repro construye dos veces en directorios distintos y compara rootfs.squashfs (debe coincidir)
                y la ISO (solo se informa). Usa la misma caché; tarda el doble

Entorno:
  NIDAL_ISO_WORK  directorio de trabajo, en ext4 (por defecto \$HOME/nidal-iso-build; nunca bajo /mnt)
  NIDAL_MIRROR    p. ej. deb.debian.org: sustituye snapshot.debian.org (solo desarrollo)
  SOURCE_DATE_EPOCH  por defecto, la fecha del último commit
USAGE
}

DEB="" INSTALLER="" OUT="$REPO/target/iso" STAGE=all REPRO=0
while [ $# -gt 0 ]; do
  case "$1" in
    --deb) DEB="$2"; shift 2 ;;
    --installer) INSTALLER="$2"; shift 2 ;;
    --out) OUT="$2"; shift 2 ;;
    --stage) STAGE="$2"; shift 2 ;;
    --check-repro) REPRO=1; shift ;;
    -h | --help) usage; exit 0 ;;
    *) echo "opción desconocida: $1" >&2; usage >&2; exit 2 ;;
  esac
done
case "$STAGE" in rootfs | live | all) ;; *) echo "--stage: rootfs, live o all" >&2; exit 2 ;; esac
[ -f "$DEB" ] && [ -f "$INSTALLER" ] || { echo "faltan --deb y --installer (ficheros existentes)" >&2; usage >&2; exit 2; }
DEB="$(realpath "$DEB")" INSTALLER="$(realpath "$INSTALLER")"
WORK="${NIDAL_ISO_WORK:-$HOME/nidal-iso-build}"
mkdir -p "$WORK" "$OUT"
WORK="$(realpath "$WORK")" OUT="$(realpath "$OUT")"
case "$WORK" in /mnt/*) echo "NIDAL_ISO_WORK ($WORK) no puede estar en /mnt: drvfs no admite nodos de dispositivo" >&2; exit 2 ;; esac

CACHE="$WORK/cache"
mkdir -p "$CACHE"

if [ "$REPRO" = 1 ] && [ -z "${NIDAL_IN_CONTAINER:-}" ]; then
  for w in a b; do
    rm -rf "$WORK/repro-$w"; mkdir -p "$WORK/repro-$w"; cp -al "$CACHE" "$WORK/repro-$w/cache"  # enlaces duros: sin copiar GB
    NIDAL_ISO_WORK="$WORK/repro-$w" bash "${BASH_SOURCE[0]}" \
      --deb "$DEB" --installer "$INSTALLER" --out "$OUT/repro-$w" --stage all
  done
  r1="$(sha256sum <"$WORK/repro-a/binary/nidal/rootfs.squashfs")"; r2="$(sha256sum <"$WORK/repro-b/binary/nidal/rootfs.squashfs")"
  i1="$(sha256sum <"$OUT"/repro-a/nidal-*.iso)"; i2="$(sha256sum <"$OUT"/repro-b/nidal-*.iso)"
  echo "rootfs.squashfs: ${r1%% *} / ${r2%% *}"; echo "ISO:             ${i1%% *} / ${i2%% *}"
  [ "$i1" = "$i2" ] && echo "ISO: idéntica (informativo)" || echo "ISO: difiere (solo se informa)"
  [ "$r1" = "$r2" ] && { echo "REPRO OK: rootfs.squashfs idéntico"; exit 0; } || { echo "REPRO FALLO: rootfs.squashfs difiere" >&2; exit 1; }
fi

is_trixie() { [ "$(. /etc/os-release && echo "${ID}-${VERSION_CODENAME:-}")" = debian-trixie ]; }

if ! is_trixie && [ -z "${NIDAL_IN_CONTAINER:-}" ]; then
  command -v docker >/dev/null || { echo "falta docker (apt install docker.io)" >&2; exit 1; }
  epoch="${SOURCE_DATE_EPOCH:-$(git -C "$REPO" log -1 --format=%ct)}"
  mirror=(); [ -z "${NIDAL_MIRROR:-}" ] || mirror=(-e "NIDAL_MIRROR=$NIDAL_MIRROR")
  exec docker run --rm --privileged -e NIDAL_IN_CONTAINER=1 -e "SOURCE_DATE_EPOCH=$epoch" "${mirror[@]}" \
    -e NIDAL_ISO_WORK=/work -e "HOST_UID=$(id -u)" -e "HOST_GID=$(id -g)" \
    -v "$REPO:/src:ro" -v "$WORK:/work" -v "$OUT:/out" \
    -v "$DEB:/in/nidal.deb:ro" -v "$INSTALLER:/in/nidal-installer:ro" \
    "$BUILD_IMAGE" bash /src/scripts/build-iso.sh --deb /in/nidal.deb --installer /in/nidal-installer \
    --out /out --stage "$STAGE"
fi

# ---- A partir de aquí: Debian trixie (en el contenedor o nativo) ----
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(git -C "$REPO" log -1 --format=%ct)}"
export DEBIAN_FRONTEND=noninteractive
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/Cargo.toml" | head -n1)"
if [ -n "${NIDAL_MIRROR:-}" ]; then
  MIRROR="http://$NIDAL_MIRROR/debian"
  SECURITY="http://$NIDAL_MIRROR/debian-security"
else
  MIRROR="http://snapshot.debian.org/archive/debian/$SNAPSHOT_DEBIAN/"
  SECURITY="http://snapshot.debian.org/archive/debian-security/$SNAPSHOT_SECURITY/"
fi
log() { printf '\n==> %s\n' "$*"; }
T0=$(date +%s)
stage_time() { printf '    [%s: %ss]\n' "$1" "$(($(date +%s) - T0))"; T0=$(date +%s); }

log "Herramientas de construcción"
rm -f /etc/apt/apt.conf.d/docker-clean
mkdir -p "$CACHE/apt-archives"
apt-get -o Dir::Cache::archives="$CACHE/apt-archives" update -qq
apt-get -o Dir::Cache::archives="$CACHE/apt-archives" install -y -qq --no-install-recommends \
  live-build mmdebstrap squashfs-tools xorriso mtools dosfstools ca-certificates libcap2-bin \
  grub-pc-bin grub-efi-amd64-bin >/dev/null
stage_time herramientas

stage_rootfs() {
  log "Rootfs destino (mmdebstrap)"
  local bin="$WORK/binary/nidal" pk
  pk="$(sed 's/#.*//' "$REPO/iso/rootfs/packages.list" | tr -s ' \n' ',' | sed 's/^,//; s/,$//')"
  rm -rf "$WORK/rootfs" "$bin"
  mkdir -p "$bin/debs" "$CACHE/debs"
  export NIDAL_DEBS_OUT="$bin/debs" NIDAL_DEB_CACHE="$CACHE/debs" NIDAL_DEB_NAME="$(basename "$DEB")"
  mmdebstrap --mode=root --variant=minbase --components="main non-free-firmware" \
    --aptopt='APT::Install-Recommends "false"' --include="$pk" \
    --setup-hook='mkdir -p "$1/var/cache/apt/archives"; cp "$NIDAL_DEB_CACHE"/*.deb "$1/var/cache/apt/archives/" 2>/dev/null || true' \
    --customize-hook="copy-in $DEB /tmp" \
    --customize-hook="sync-in $REPO/iso/rootfs/overlay /" \
    --customize-hook="bash $REPO/iso/rootfs/customize.sh \"\$1\"" \
    trixie "$WORK/rootfs" \
    "deb [check-valid-until=no] $MIRROR trixie trixie-updates main non-free-firmware" \
    "deb [check-valid-until=no] $SECURITY trixie-security main non-free-firmware"
  stage_time mmdebstrap
  # Directorio + mksquashfs (no la salida squashfs de mmdebstrap, que pierde los xattrs).
  # mksquashfs lee SOURCE_DATE_EPOCH (mkfs-time y all-time); no admite pasarlo también por opciones.
  mksquashfs "$WORK/rootfs" "$bin/rootfs.squashfs" -comp xz -noappend -quiet
  stage_time mksquashfs
  ls -l "$bin/rootfs.squashfs"
  sha256sum "$bin/rootfs.squashfs"
}

stage_live() {
  log "Medio live (live-build)"
  local lb="$WORK/live" bin="$WORK/binary/nidal"
  [ -f "$bin/rootfs.squashfs" ] || { echo "falta $bin/rootfs.squashfs: ejecuta antes la etapa rootfs" >&2; return 1; }
  rm -rf "$lb"
  mkdir -p "$lb" "$CACHE/lb"
  ln -s "$CACHE/lb" "$lb/cache"
  cp -r "$REPO/iso/live/auto" "$REPO/iso/live/config" "$lb/"
  find "$lb/config" -type f -exec chmod 644 {} +
  chmod 755 "$lb/auto/config" "$lb"/config/hooks/live/*
  install -D -m 755 "$INSTALLER" "$lb/config/includes.chroot/usr/local/bin/nidal-installer"
  mkdir -p "$lb/config/includes.binary/nidal"
  cp -l "$bin/rootfs.squashfs" "$lb/config/includes.binary/nidal/"
  cp -r "$bin/debs" "$lb/config/includes.binary/nidal/"
  (
    cd "$lb"
    export NIDAL_VERSION="$VERSION" LB_MIRROR="$MIRROR" LB_MIRROR_SECURITY="$SECURITY"
    lb config
    lb build
  )
  stage_time live-build
  local iso="$OUT/nidal-$VERSION-amd64.iso"
  cp "$lb/live-image-amd64.hybrid.iso" "$iso"
  local size; size="$(stat -c %s "$iso")"
  if [ "$size" -gt $((3 << 29)) ]; then echo "la ISO pesa $((size >> 20)) MiB: pasa del límite de 1,5 GiB" >&2; return 1; fi
  if [ "$size" -gt $((1 << 30)) ]; then echo "AVISO: la ISO pesa $((size >> 20)) MiB (objetivo: 1 GiB)" >&2; fi
  cp "$bin/rootfs.squashfs" "$OUT/rootfs.squashfs"
  (cd "$OUT" && sha256sum "nidal-$VERSION-amd64.iso" rootfs.squashfs >SHA256SUMS && sha256sum -c SHA256SUMS)
  ls -l "$iso"
}

case "$STAGE" in
  rootfs) stage_rootfs ;;
  live) stage_live ;;
  all) stage_rootfs; stage_live ;;
esac

# En CI el usuario no es root: lo creado en el contenedor se devuelve a quien lo lanzó.
if [ -n "${HOST_UID:-}" ]; then chown -R "$HOST_UID:${HOST_GID:-$HOST_UID}" "$OUT" "$WORK" "$CACHE" || true; fi
