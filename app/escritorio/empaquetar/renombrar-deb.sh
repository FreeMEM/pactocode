#!/bin/sh
# Tauri llama al paquete .deb como el producto en kebab-case ("pacto-code"); aquí se llama pactocode, como en pacman.
# Uso: empaquetar/renombrar-deb.sh FICHERO.deb...  Escribe la ruta del .deb nuevo.
set -eu
for deb in "$@"; do
  t=$(mktemp -d)
  dpkg-deb -R "$deb" "$t/x"
  sed -i 's/^Package: .*/Package: pactocode/' "$t/x/DEBIAN/control"
  v=$(sed -n 's/^Version: //p' "$t/x/DEBIAN/control")
  a=$(sed -n 's/^Architecture: //p' "$t/x/DEBIAN/control")
  dest="$(dirname "$deb")/pactocode_${v}_${a}.deb"
  dpkg-deb --root-owner-group -Zxz -b "$t/x" "$dest" >/dev/null
  rm -rf "$t"
  [ "$dest" = "$deb" ] || rm -f "$deb"
  echo "$dest"
done
