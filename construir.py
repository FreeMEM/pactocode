"""Genera pactocode.html, una página suelta con todos los modelos dentro (para publicarla o abrirla sin servidor).

Uso: python3 pactocode/construir.py
"""
import sys

from nucleo import AQUI, cargar_todos, pagina

modelos, errores = cargar_todos()
for f, es in errores.items():
    print(f"{f}:", file=sys.stderr)
    for e in es:
        print(f"  - {e}", file=sys.stderr)
(AQUI / "pactocode.html").write_text(pagina(modelos), encoding="utf-8")
for m in modelos.values():
    print(f"{m['sistema']['nombre']}: {len(m['piezas'])} piezas, {len(m['conexiones'])} conexiones, {len(m['recorridos'])} recorridos")
sys.exit(1 if errores else 0)
