#!/usr/bin/env bash
# Genera target/debian/nidal_<versión>_amd64.deb con la UI embebida.
# Requiere Node 24 (solo para compilar la UI), Rust y las dependencias de compilación.
# En WSL con el repositorio en /mnt/c, npm no puede hacer chmod: usar un clon en ext4.
set -euo pipefail
cd "$(dirname "$0")/.."

(cd web && npm ci && npm run build)
cargo build --release -p nidal-server -p nidal-cli
command -v cargo-deb >/dev/null || cargo install cargo-deb --locked --version '^3.8'
cargo deb -p nidal-server --no-build
ls -l target/debian/nidal_*_amd64.deb
