# PactoCode

*[Read it in English](README.md)*

Una interfaz para entender un sistema de software sin leer su código: mapa por capas, recorridos animados, datos, radio de daño de un cambio, preguntas exactas y revisión de cambios. Cada hecho cita su `fichero:línea`.

Lee modelos de sistema en JSON (formato en [FORMATO.md](FORMATO.md)). Un programa en [Pacto](https://github.com/FreeMEM/pacto) da su mapa exacto; de otros lenguajes se saca analizando el código (hay un extractor de Django), observando trazas y registros, o lo escribe una persona o un agente.

## Instalar

Cada versión está en [Releases](https://github.com/FreeMEM/pactocode/releases), con tres paquetes para Linux x86-64:

- **Arch, CachyOS, Manjaro:** `sudo pacman -U pactocode-X.Y.Z-1-x86_64.pkg.tar.zst`
- **Debian, Ubuntu (22.04 o posterior):** `sudo apt install ./pactocode_X.Y.Z_amd64.deb`
- **Otras distribuciones:** la AppImage: `chmod +x PactoCode_X.Y.Z_amd64.AppImage` y ejecútala.

`pactocode` abre la ventana. Con pacman o apt viene además un servicio de usuario que deja el servidor en marcha sin ventana, en http://127.0.0.1:8940/:

```
systemctl --user enable --now pactocode
systemctl --user edit pactocode    # otro puerto: [Service] Environment=PACTOCODE_PUERTO=8950
```

Trae dentro el binario `pacto`, para abrir y ejecutar programas en Pacto. Para las consolas necesita [Claude Code](https://claude.com/claude-code). Cada PactoCode puede llevar su tema (claro, oscuro verde u oscuro amarillo, en la barra de arriba), para distinguir varios abiertos a la vez.

Para publicar una versión: sube la versión en `app/Cargo.toml` y `app/escritorio/tauri.conf.json`, haz commit y sube una etiqueta `vX.Y.Z`. GitHub Actions compila los paquetes en Ubuntu 22.04 y Arch y crea la release (`.github/workflows/release.yml`).

## Compilar y usar

La aplicación es Rust + Tauri, en `app/` (crates `nucleo` y `escritorio`):

```
cd app
cargo build --release
target/release/pactocode              # abre la ventana
target/release/pactocode --servidor   # solo sirve http://127.0.0.1:8940/
target/release/pactocode --mcp        # servidor MCP para agentes de IA
target/release/pactocode --detectar RUTA [--json]
cargo test -p pactocode-nucleo
```

Los proyectos abiertos se guardan en `~/.local/share/pactocode/modelos` (`PACTOCODE_DATOS`), nunca dentro de sus repos.

`servidor.py`, `nucleo.py` y `extraer_django.py` son la versión de referencia en Python. `python3 construir.py` genera `pactocode.html`, una página suelta sin servidor.

## Licencia

Con doble licencia, a tu elección: [MIT](LICENSE-MIT) o [Apache 2.0](LICENSE-APACHE). `app/escritorio/vendor/` incluye xterm.js y su complemento WebGL, con su propia licencia MIT ([LICENSE-xterm](app/escritorio/vendor/LICENSE-xterm), [LICENSE-xterm-webgl](app/escritorio/vendor/LICENSE-xterm-webgl)).
