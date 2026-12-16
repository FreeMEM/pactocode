"""Carga, fusiona y valida los modelos de sistema de PactoCode.

Un modelo vive en `modelos/<id>.json` (ver FORMATO.md). Si declara `sistema.analisis`, se le suma lo que sacó un
extractor automático (por ejemplo `extraer_django.py`): módulos, sus tablas y sus llamadas a fuera.
"""
import json
import pathlib

AQUI = pathlib.Path(__file__).resolve().parent
MODELOS = AQUI / "modelos"
LISTAS = ("capas", "piezas", "conexiones", "datos", "promesas", "roles", "recorridos", "cambios", "hallazgos", "mediciones", "pantallas",
          "tareas", "alertas")


def ficheros(carpeta=MODELOS):
    return sorted(p for p in carpeta.glob("*.json") if not p.stem.endswith("-analisis"))


def leer(ruta):
    return json.loads(pathlib.Path(ruta).read_text(encoding="utf-8"))


def escribir(ruta, modelo):
    ruta = pathlib.Path(ruta)
    tmp = ruta.with_suffix(".tmp")
    tmp.write_text(json.dumps(modelo, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    tmp.replace(ruta)


def fusionar(fuente, carpeta=MODELOS):
    """Devuelve una copia del modelo con lo del análisis automático añadido."""
    m = json.loads(json.dumps(fuente))
    for k in LISTAS:
        m.setdefault(k, [])
    cfg = m.pop("apps", None)
    nombre_an = m.get("sistema", {}).get("analisis")
    if not (cfg and nombre_an and (carpeta / nombre_an).exists()):
        return m
    an = leer(carpeta / nombre_an)
    by = {p["id"]: p for p in m["piezas"]}
    padre = cfg["padre"]
    capa = by[padre]["capa"]
    destino_db = cfg.get("db", "db")
    existe = {(c["de"], c["a"]) for c in m["conexiones"]}

    def pieza(app, codigo=None):
        pid = f"{padre}.{app}"
        if pid not in by:
            p = {"id": pid, "nombre": cfg.get("nombres", {}).get(app, app), "tipo": "modulo", "capa": capa, "nivel": 2,
                 "padre": padre, "que": cfg.get("que", {}).get(app, ""), "codigo": codigo or [], "origen": "analisis"}
            m["piezas"].append(p)
            by[pid] = p
        return pid

    for app, modelos in an.get("apps", {}).items():
        pid = pieza(app, modelos[0]["codigo"][:1])
        by[pid].setdefault("modelos", [x["modelo"] for x in modelos])
        if (pid, destino_db) not in existe:
            m["conexiones"].append({"de": pid, "a": destino_db, "efecto": "db.write", "protocolo": "SQL",
                                    "lleva": f"{len(modelos)} tablas", "codigo": modelos[0]["codigo"][:1], "origen": "analisis"})
            existe.add((pid, destino_db))
    for s in an.get("salidas", []):
        app = s.get("app")
        if not app:
            continue
        sal = cfg.get("salidas", {})
        destino = sal.get(f"{s['efecto']}:{app}") or sal.get(s["efecto"])
        if not destino or destino not in by:
            continue
        pid = pieza(app, s["codigo"])
        if (pid, destino) not in existe:
            m["conexiones"].append({"de": pid, "a": destino, "efecto": s["efecto"], "protocolo": s["protocolo"],
                                    "lleva": s["llamada"], "codigo": s["codigo"], "origen": "analisis"})
            existe.add((pid, destino))
    tareas = [p for p in m["piezas"] if p["tipo"] == "planificador"]
    if tareas and an.get("tareas"):
        tareas[0]["lista"] = sorted({t["tarea"] for t in an["tareas"]})
        tareas[0]["lista_titulo"] = "Trabajos que encontró el análisis"
    m["sistema"]["resumen_analisis"] = {
        "modelos": sum(len(v) for v in an.get("apps", {}).values()), "rutas": len(an.get("rutas", [])),
        "tareas": len(an.get("tareas", [])), "salidas": len(an.get("salidas", []))}
    return m


def validar(m):
    """Lista de problemas en un modelo fusionado. Vacía si está bien."""
    errores = []
    if not m.get("sistema", {}).get("id"):
        errores.append("falta sistema.id")
    capas = {c["id"] for c in m.get("capas", [])}
    ids = [p.get("id") for p in m.get("piezas", [])]
    piezas = set(ids)
    for i in {x for x in ids if ids.count(x) > 1}:
        errores.append(f"pieza repetida: {i}")
    cambios = {c.get("id") for c in m.get("cambios", [])}
    datos = {d.get("id") for d in m.get("datos", [])}

    def nuevo(x, donde):
        if x.get("nuevo_en") and x["nuevo_en"] not in cambios:
            errores.append(f"{donde}: nuevo_en '{x['nuevo_en']}' no es un cambio del modelo")

    for p in m.get("piezas", []):
        if p.get("capa") not in capas:
            errores.append(f"pieza {p.get('id')}: la capa '{p.get('capa')}' no existe")
        if p.get("padre") and p["padre"] not in piezas:
            errores.append(f"pieza {p['id']}: el padre '{p['padre']}' no existe")
        enlace = p.get("enlace")
        if enlace is not None and not (isinstance(enlace, dict) and isinstance(enlace.get("sistema"), str) and enlace["sistema"]):
            errores.append(f"pieza {p.get('id')}: el enlace tiene que decir a qué sistema lleva")
        carga = p.get("carga")
        if carga is not None:
            for k in ("capacidad", "trafico"):
                v = carga.get(k) if isinstance(carga, dict) else None
                if v is not None and (isinstance(v, bool) or not isinstance(v, (int, float)) or v < 0):
                    errores.append(f"pieza {p.get('id')}: carga.{k} tiene que ser un número de 0 en adelante")
        nuevo(p, f"pieza {p.get('id')}")
    for c in m.get("conexiones", []):
        for k in ("de", "a"):
            if c.get(k) not in piezas:
                errores.append(f"conexión {c.get('de')} → {c.get('a')}: '{c.get(k)}' no es una pieza")
        for d in c.get("datos", []):
            if d not in datos:
                errores.append(f"conexión {c.get('de')} → {c.get('a')}: el dato '{d}' no existe")
        nuevo(c, f"conexión {c.get('de')} → {c.get('a')}")
    for d in m.get("datos", []):
        for x in d.get("donde", []):
            if x not in piezas:
                errores.append(f"dato {d.get('id')}: vive en '{x}', que no es una pieza")
        nuevo(d, f"dato {d.get('id')}")
    for r in m.get("recorridos", []):
        for i, st in enumerate(r.get("pasos", []), 1):
            for k in ("de", "a"):
                if st.get(k) not in piezas:
                    errores.append(f"recorrido {r.get('id')}, paso {i}: '{st.get(k)}' no es una pieza")
            nuevo(st, f"recorrido {r.get('id')}, paso {i}")
    for r in m.get("roles", []):
        for x in r.get("toca", []):
            if x not in piezas:
                errores.append(f"rol {r.get('id')}: toca '{x}', que no es una pieza")
    for c in m.get("cambios", []):
        if c.get("recorrido") and c["recorrido"] not in {r.get("id") for r in m.get("recorridos", [])}:
            errores.append(f"cambio {c.get('id')}: el recorrido '{c['recorrido']}' no existe")
        for x in c.get("cambian", []):
            if x not in piezas:
                errores.append(f"cambio {c.get('id')}: '{x}' no es una pieza")
    for i, h in enumerate(m.get("hallazgos", []), 1):
        for x in h.get("piezas", []):
            if x not in piezas:
                errores.append(f"hallazgo {h.get('id', i)}: '{x}' no es una pieza")
    recs = {r.get("id") for r in m.get("recorridos", [])}
    for p in m.get("pantallas", []):
        if p.get("pieza") and p["pieza"] not in piezas:
            errores.append(f"pantalla {p.get('id')}: '{p['pieza']}' no es una pieza")
        for z in p.get("zonas", []):
            if z.get("recorrido") and z["recorrido"] not in recs:
                errores.append(f"pantalla {p.get('id')}, zona {z.get('nombre')}: el recorrido '{z['recorrido']}' no existe")
            for x in z.get("piezas", []):
                if x not in piezas:
                    errores.append(f"pantalla {p.get('id')}, zona {z.get('nombre')}: '{x}' no es una pieza")
    for i, x in enumerate(m.get("mediciones", []), 1):
        for k in ("pieza", "de", "a"):
            if x.get(k) and x[k] not in piezas:
                errores.append(f"medición {i}: '{x[k]}' no es una pieza")
        if x.get("recorrido") and x["recorrido"] not in recs:
            errores.append(f"medición {i}: el recorrido '{x['recorrido']}' no existe")
    for k, nombre in (("tareas", "tarea"), ("alertas", "alerta")):
        for i, x in enumerate(m.get(k, []), 1):
            for v in list(x.get("piezas", [])) + ([x["pieza"]] if x.get("pieza") else []):
                if v not in piezas:
                    errores.append(f"{nombre} {x.get('id', i)}: '{v}' no es una pieza")
    # Los estados tienen valores fijos: uno mal escrito se pinta sin color y no cuenta donde debe.
    for k, nombre, validos in (("promesas", "promesa", ESTADOS_PROMESA), ("hallazgos", "hallazgo", ESTADOS_HALLAZGO)):
        for i, x in enumerate(m.get(k, []), 1):
            v = x.get("estado")
            if isinstance(v, str) and v not in validos:
                errores.append(f"{nombre} {x.get('id', i)}: el estado '{v}' no vale (vale: {', '.join(validos)})")
    return errores


ESTADOS_PROMESA = ("comprobada", "parcial", "sin prueba", "rota")
ESTADOS_HALLAZGO = ("abierto", "arreglado", "aceptado")


def cargar_todos(carpeta=MODELOS):
    """{id: modelo fusionado} y {fichero: [errores]}."""
    modelos, errores = {}, {}
    for f in ficheros(carpeta):
        try:
            m = fusionar(leer(f), carpeta)
        except (json.JSONDecodeError, KeyError) as e:
            errores[f.name] = [f"no se puede leer: {e}"]
            continue
        e = validar(m)
        if e:
            errores[f.name] = e
        else:
            modelos[m["sistema"]["id"]] = m
    orden = sorted(modelos.values(), key=lambda m: (m["sistema"].get("orden", 99), m["sistema"]["id"]))
    return {m["sistema"]["id"]: m for m in orden}, errores


def pagina(modelos=None):
    """La plantilla con los modelos dentro (o sin ellos, para que los pida al servidor)."""
    html = (AQUI / "plantilla.html").read_text(encoding="utf-8")
    datos = "null" if modelos is None else json.dumps(modelos, ensure_ascii=False).replace("</", "<\\/")
    return html.replace("/*MODELOS*/null", datos)
