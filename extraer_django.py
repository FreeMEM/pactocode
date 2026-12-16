"""Saca de un proyecto Django la parte del modelo del sistema que se puede obtener sin leer a mano.

Uso: python3 extraer_django.py RUTA_BACKEND [--repo NOMBRE] > parcial.json

Encuentra, con el analizador de Python (ast) y sin ejecutar nada:
- apps (carpetas con apps.py) y sus modelos con campos, en models.py o en un paquete models/ (y si parecen de solo añadir o de borrado lógico),
- rutas de la API (path/re_path y routers de DRF) y la vista a la que llevan,
- tareas de Celery y órdenes de gestión (management commands),
- llamadas que salen fuera: HTTP (requests, httpx, urllib), correo (send_mail, EmailMessage, smtplib), push,
- ajustes de infraestructura: base de datos, Redis, caché, broker de Celery, correo.

Todo lo que produce lleva origen "analisis" y su fichero:línea. Lo que no puede saber (qué hace cada paso,
qué promete el sistema) queda para la lectura humana o de un agente.
"""
import ast
import json
import pathlib
import sys

SALIDAS = {
    "requests": ("net.send", "HTTP"), "httpx": ("net.send", "HTTP"), "urlopen": ("net.send", "HTTP"),
    "send_mail": ("mail.send", "SMTP"), "send_mass_mail": ("mail.send", "SMTP"), "EmailMessage": ("mail.send", "SMTP"),
    "EmailMultiAlternatives": ("mail.send", "SMTP"), "SMTP": ("mail.send", "SMTP"), "SMTP_SSL": ("mail.send", "SMTP"),
    "webpush": ("push.send", "Web Push"), "messaging": ("push.send", "FCM"),
}
AJUSTES = ("DATABASES", "CACHES", "CELERY_BROKER_URL", "CELERY_RESULT_BACKEND", "EMAIL_BACKEND", "EMAIL_HOST",
           "SESSION_ENGINE", "REDIS_URL", "CHANNEL_LAYERS")


def nombre(n):
    if isinstance(n, ast.Name):
        return n.id
    if isinstance(n, ast.Attribute):
        return n.attr
    if isinstance(n, ast.Call):
        return nombre(n.func)
    return ""


def cadena(n):
    return n.value if isinstance(n, ast.Constant) and isinstance(n.value, str) else None


def analizar(base: pathlib.Path):
    base = base.resolve()
    rel = lambda p: p.relative_to(base.parent).as_posix()
    apps, rutas, tareas, salidas, ajustes = {}, [], [], [], []
    for f in sorted(base.rglob("*.py")):
        partes = f.relative_to(base).parts
        if any(p in ("migrations", "tests", ".venv", "node_modules", "__pycache__") for p in partes) or f.name.startswith("test"):
            continue
        try:
            arbol = ast.parse(f.read_text(encoding="utf-8"), str(f))
        except (SyntaxError, UnicodeDecodeError):
            continue
        # La app de Django: la carpeta más cercana con apps.py (dpms/compos, apps/punches...); si no hay, apps/<x>.
        app = next((d.name for d in f.parents if d != base and base in d.parents and (d / "apps.py").is_file()), None) \
            or (partes[1] if len(partes) > 2 and partes[0] == "apps" else None)
        for n in ast.walk(arbol):
            # modelos: clases con campos models.XField
            if isinstance(n, ast.ClassDef) and (f.name == "models.py" or (len(partes) > 1 and partes[-2] == "models")):
                campos = []
                for s in n.body:
                    if isinstance(s, ast.Assign) and isinstance(s.value, ast.Call) and nombre(s.value).endswith(("Field", "Key")):
                        campos.append({"nombre": s.targets[0].id if isinstance(s.targets[0], ast.Name) else "?",
                                       "tipo": nombre(s.value), "linea": s.lineno})
                if campos:
                    nombres = {c["nombre"] for c in campos}
                    metodos = {s.name for s in n.body if isinstance(s, ast.FunctionDef)}
                    apps.setdefault(app or partes[0], []).append({
                        "modelo": n.name, "hereda": [ast.unparse(b) for b in n.bases], "campos": campos,
                        "codigo": [{"ruta": rel(f), "linea": n.lineno}],
                        "borrado_logico": bool(nombres & {"deleted_at", "is_deleted", "deleted", "voided_at", "anulado"}),
                        "bloquea_borrar": "delete" in metodos, "bloquea_cambiar": "save" in metodos})
            # rutas
            if isinstance(n, ast.Call) and nombre(n.func) in ("path", "re_path") and n.args:
                patron = cadena(n.args[0])
                if patron is not None and len(n.args) > 1:
                    rutas.append({"ruta": patron, "vista": ast.unparse(n.args[1])[:80], "codigo": [{"ruta": rel(f), "linea": n.lineno}]})
            if isinstance(n, ast.Call) and nombre(n.func) == "register" and len(n.args) >= 2 and cadena(n.args[0]) is not None:
                rutas.append({"ruta": cadena(n.args[0]) + "/", "vista": ast.unparse(n.args[1])[:80], "codigo": [{"ruta": rel(f), "linea": n.lineno}]})
            # tareas de Celery y órdenes de gestión
            if isinstance(n, ast.FunctionDef):
                for d in n.decorator_list:
                    if nombre(d) in ("shared_task", "task", "periodic_task"):
                        tareas.append({"tarea": n.name, "tipo": "celery", "codigo": [{"ruta": rel(f), "linea": n.lineno}]})
            if isinstance(n, ast.ClassDef) and n.name == "Command" and "management" in partes and "commands" in partes:
                tareas.append({"tarea": f.stem, "tipo": "orden", "codigo": [{"ruta": rel(f), "linea": n.lineno}]})
            # llamadas que salen fuera
            if isinstance(n, ast.Call):
                q = nombre(n.func)
                mod = n.func.value.id if isinstance(n.func, ast.Attribute) and isinstance(n.func.value, ast.Name) else ""
                clave = mod if mod in ("requests", "httpx", "smtplib", "messaging") else q
                if clave in SALIDAS or q in SALIDAS:
                    efecto, proto = SALIDAS.get(clave) or SALIDAS[q]
                    salidas.append({"llamada": ast.unparse(n.func)[:60], "efecto": efecto, "protocolo": proto,
                                    "app": app, "codigo": [{"ruta": rel(f), "linea": n.lineno}]})
            # ajustes de infraestructura
            if isinstance(n, ast.Assign) and "settings" in partes:
                for t in n.targets:
                    if isinstance(t, ast.Name) and t.id in AJUSTES:
                        ajustes.append({"ajuste": t.id, "valor": ast.unparse(n.value)[:120], "codigo": [{"ruta": rel(f), "linea": n.lineno}]})
    return {"apps": apps, "rutas": rutas, "tareas": tareas, "salidas": salidas, "ajustes": ajustes}


def main(argv):
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    base = pathlib.Path(argv[0])
    repo = argv[argv.index("--repo") + 1] if "--repo" in argv else base.resolve().parent.name
    r = analizar(base)
    r["origen"] = "analisis"
    r["sistema"] = {"repo": repo}
    print(json.dumps(r, ensure_ascii=False, indent=1))
    n = r
    print(f"{sum(len(v) for v in n['apps'].values())} modelos en {len(n['apps'])} apps, {len(n['rutas'])} rutas, "
          f"{len(n['tareas'])} tareas, {len(n['salidas'])} llamadas a fuera, {len(n['ajustes'])} ajustes", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
