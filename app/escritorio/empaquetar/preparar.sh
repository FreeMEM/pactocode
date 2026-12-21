#!/bin/sh
# Deja en empaquetar/pacto lo que va dentro de los paquetes para abrir y ejecutar ficheros .pacto: el binario pacto
# del compilador en Rust (compilador/ del repositorio FreeMEM/pacto), en bin/pacto, y sus licencias.
# Uso: empaquetar/preparar.sh [CARPETA_DEL_REPO_PACTO]
set -eu
aqui=$(cd "$(dirname "$0")" && pwd)
pacto=${1:-$aqui/../../../..}
[ -f "$pacto/compilador/Cargo.toml" ] || { echo "No encuentro el compilador en $pacto/compilador (clona FreeMEM/pacto y pasa su carpeta)" >&2; exit 1; }
(cd "$pacto/compilador" && cargo build --release --locked -p pacto)
rm -rf "$aqui/pacto"
mkdir -p "$aqui/pacto/bin"
cp "$pacto/compilador/target/release/pacto" "$aqui/pacto/bin/pacto"
cp "$pacto"/LICENSE-MIT "$pacto"/LICENSE-APACHE "$aqui/pacto/" 2>/dev/null || true
echo "Binario de Pacto copiado en $aqui/pacto/bin/pacto"
