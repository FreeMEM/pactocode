#!/bin/sh
# Deja en empaquetar/prototipo lo que va dentro de los paquetes para abrir y ejecutar ficheros .pacto: el binario
# pacto del compilador en Rust (compilador/ del repositorio FreeMEM/pacto, en bin/pacto) y, mientras dure la fase F1,
# también el prototipo en Python (el paquete pacto/), por si falta el binario. Uso: empaquetar/preparar.sh [CARPETA_DEL_REPO_PACTO]
set -eu
aqui=$(cd "$(dirname "$0")" && pwd)
pacto=${1:-$aqui/../../../..}
[ -f "$pacto/pacto/__main__.py" ] || { echo "No encuentro el prototipo en $pacto/pacto (clona FreeMEM/pacto y pasa su carpeta)" >&2; exit 1; }
rm -rf "$aqui/prototipo"
mkdir -p "$aqui/prototipo/pacto"
cp "$pacto"/pacto/*.py "$aqui/prototipo/pacto/"
cp "$pacto"/LICENSE-MIT "$pacto"/LICENSE-APACHE "$aqui/prototipo/" 2>/dev/null || true
if [ -f "$pacto/compilador/Cargo.toml" ]; then
  (cd "$pacto/compilador" && cargo build --release --locked -p pacto)
  mkdir -p "$aqui/prototipo/bin"
  cp "$pacto/compilador/target/release/pacto" "$aqui/prototipo/bin/pacto"
  echo "Binario de Pacto copiado en $aqui/prototipo/bin/pacto"
fi
echo "Prototipo de Pacto copiado en $aqui/prototipo"
