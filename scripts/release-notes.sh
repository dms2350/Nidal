#!/usr/bin/env bash
# Notas de una release: la entrada «- **vX.Y.Z**: ...» de la hoja de ruta de README.es.md y README.md,
# más cómo verificar la descarga. Falla si la versión no tiene entrada, para no publicar una release
# sin novedades.
# Uso: bash scripts/release-notes.sh vX.Y.Z [nombre-de-la-iso] [owner/repo]
set -euo pipefail
tag="$1"
iso="${2:-nidal-${tag#v}-amd64.iso}"
repo="${3:-dms2350/Nidal}"
root="$(dirname "$0")/.."

entry() {
	local line
	line="$(grep -m1 -F -- "- **${tag}**: " "$root/$1")" || {
		echo "falta la entrada de ${tag} en $1" >&2
		exit 1
	}
	line="${line#- \*\*"${tag}"\*\*: }"
	printf '%s\n' "${line^}"
}
es="$(entry README.es.md)"
en="$(entry README.md)"

cat <<NOTES
## Novedades

${es}

## What's new

${en}

## Descarga / Download

ISO instalable (Debian 13, UEFI con Secure Boot y BIOS) y paquete \`.deb\`. Installer ISO (Debian 13, UEFI with Secure Boot and BIOS) and \`.deb\` package.

\`\`\`
sha256sum -c SHA256SUMS --ignore-missing
gh attestation verify ${iso} -R ${repo}
\`\`\`

Instalación / Install: [README](https://github.com/${repo}#readme).
NOTES
