# PactoCode

Una interfaz para entender un sistema de software sin leer su código: mapa por capas, recorridos animados, datos, radio de daño de un cambio, preguntas exactas y revisión de cambios. Cada hecho cita su `fichero:línea`.

Lee modelos de sistema en JSON (formato en [FORMATO.md](FORMATO.md)). Un programa en [Pacto](https://github.com/FreeMEM/pacto) da su mapa exacto; de otros lenguajes se saca analizando el código (hay un extractor de Django), observando trazas y registros, o lo escribe una persona o un agente.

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

Con doble licencia, a tu elección: [MIT](LICENSE-MIT) o [Apache 2.0](LICENSE-APACHE). `app/escritorio/vendor/` incluye xterm.js, con su propia licencia MIT ([LICENSE-xterm](app/escritorio/vendor/LICENSE-xterm)).
