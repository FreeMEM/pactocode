#!/bin/sh
# Deja en empaquetar/prototipo el prototipo de Pacto (el paquete pacto/ del repositorio FreeMEM/pacto), que va dentro
# de los paquetes para abrir y ejecutar ficheros .pacto. Uso: empaquetar/preparar.sh [CARPETA_DEL_REPO_PACTO]
set -eu
aqui=$(cd "$(dirname "$0")" && pwd)
pacto=${1:-$aqui/../../../..}
[ -f "$pacto/pacto/__main__.py" ] || { echo "No encuentro el prototipo en $pacto/pacto (clona FreeMEM/pacto y pasa su carpeta)" >&2; exit 1; }
rm -rf "$aqui/prototipo"
mkdir -p "$aqui/prototipo/pacto"
cp "$pacto"/pacto/*.py "$aqui/prototipo/pacto/"
cp "$pacto"/LICENSE-MIT "$pacto"/LICENSE-APACHE "$aqui/prototipo/" 2>/dev/null || true
echo "Prototipo de Pacto copiado en $aqui/prototipo"
