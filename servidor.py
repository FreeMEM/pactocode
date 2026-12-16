"""PactoCode en vivo.

    python3 pactocode/servidor.py          # sirve la interfaz en http://127.0.0.1:8940/ y vigila modelos/
    python3 pactocode/servidor.py --mcp    # lo mismo, y además habla MCP por stdio con Claude

La página se redibuja sola cuando cambia un modelo, lo cambie Claude por MCP o una persona a mano. Lo que el usuario
mira y decide en la página vuelve al servidor, y Claude lo lee con la herramienta `que_mira_el_usuario`.

Si el puerto ya está ocupado por otro PactoCode, el modo MCP se apoya en ese: escribe los ficheros (el otro los ve
cambiar) y le reenvía los avisos para la pantalla.

Solo escucha en 127.0.0.1, y rechaza peticiones con otro Host u Origin.
"""
import json
import os
import queue
import sys
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import nucleo

PUERTO = int(os.environ.get("PACTOCODE_PUERTO", "8940"))
PROPIOS = {f"127.0.0.1:{PUERTO}", f"localhost:{PUERTO}"}
TIPOS = {"capa": ("capas", "id"), "pieza": ("piezas", "id"), "conexion": ("conexiones", ("de", "a", "efecto")),
         "dato": ("datos", "id"), "recorrido": ("recorridos", "id"), "promesa": ("promesas", "id"), "rol": ("roles", "id"),
         "hallazgo": ("hallazgos", "frase"), "cambio": ("cambios", "id")}


class Estado:
    lock = threading.Lock()
    modelos = {}
    fuentes = {}
    errores = {}
    clientes = []
    seleccion = None
    decisiones = {}
    remoto = False


E = Estado()


def log(*a):
    print("[pactocode]", *a, file=sys.stderr, flush=True)


def emitir(evento, datos):
    msg = f"event: {evento}\ndata: {json.dumps(datos, ensure_ascii=False)}\n\n".encode()
    with E.lock:
        clientes = list(E.clientes)
    for q in clientes:
        q.put(msg)


def recargar(avisar=True):
    nuevos, errores = nucleo.cargar_todos()
    fuentes = {}
    for f in nucleo.ficheros():
        try:
            fuentes[nucleo.leer(f)["sistema"]["id"]] = f
        except Exception:
            pass
    with E.lock:
        viejos = E.modelos
        for i, m in viejos.items():
            if i not in nuevos and i in fuentes:
                nuevos[i] = m  # el fichero tiene errores: se sigue enseñando la última versión buena
        E.modelos, E.errores, E.fuentes = nuevos, errores, fuentes
    if not avisar:
        return
    for i, m in nuevos.items():
        if json.dumps(viejos.get(i), sort_keys=True) != json.dumps(m, sort_keys=True):
            emitir("modelo", m)
    for i in viejos:
        if i not in nuevos:
            emitir("borrado", {"id": i})
    if errores:
        emitir("errores", errores)
        log("errores:", json.dumps(errores, ensure_ascii=False))


def vigilar():
    firma = None
    while True:
        try:
            actual = tuple((p.name, p.stat().st_mtime_ns) for p in sorted(nucleo.MODELOS.glob("*.json")))
            plantilla = (nucleo.AQUI / "plantilla.html").stat().st_mtime_ns
        except OSError:
            time.sleep(0.6)
            continue
        if firma is not None:
            if actual != firma[0]:
                recargar()
            if plantilla != firma[1]:
                emitir("recarga", {})
        firma = (actual, plantilla)
        time.sleep(0.6)


class Peticion(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _propia(self):
        if self.headers.get("Host") not in PROPIOS:
            return False
        origen = self.headers.get("Origin")
        return origen is None or origen.split("://", 1)[-1] in PROPIOS

    def _enviar(self, codigo, cuerpo=b"", tipo="application/json; charset=utf-8"):
        self.send_response(codigo)
        self.send_header("Content-Type", tipo)
        self.send_header("Content-Length", str(len(cuerpo)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(cuerpo)

    def _json(self, obj):
        self._enviar(200, json.dumps(obj, ensure_ascii=False).encode())

    def do_GET(self):
        if not self._propia():
            return self._enviar(403)
        ruta = self.path.split("?")[0]
        if ruta in ("/", "/index.html"):
            return self._enviar(200, nucleo.pagina(None).encode(), "text/html; charset=utf-8")
        if ruta == "/api/modelos":
            with E.lock:
                return self._json(E.modelos)
        if ruta == "/api/estado":
            with E.lock:
                return self._json({"seleccion": E.seleccion, "decisiones": E.decisiones, "errores": E.errores,
                                   "clientes": len(E.clientes)})
        if ruta == "/api/eventos":
            return self._eventos()
        self._enviar(404)

    def _eventos(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        q = queue.Queue()
        with E.lock:
            E.clientes.append(q)
        try:
            self.wfile.write(b": hola\n\n")
            self.wfile.flush()
            while True:
                try:
                    msg = q.get(timeout=15)
                except queue.Empty:
                    msg = b": latido\n\n"
                self.wfile.write(msg)
                self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError, OSError):
            pass
        finally:
            with E.lock:
                if q in E.clientes:
                    E.clientes.remove(q)

    def do_POST(self):
        if not self._propia() or not self.headers.get("Content-Type", "").startswith("application/json"):
            return self._enviar(403)
        try:
            n = min(int(self.headers.get("Content-Length", 0)), 1_000_000)
            cuerpo = json.loads(self.rfile.read(n) or b"{}")
        except (ValueError, json.JSONDecodeError):
            return self._enviar(400)
        ruta = self.path.split("?")[0]
        if ruta == "/api/seleccion":
            with E.lock:
                E.seleccion = {**cuerpo, "hora": time.strftime("%H:%M:%S")}
        elif ruta == "/api/decision":
            with E.lock:
                E.decisiones[f"{cuerpo.get('sis')}/{cuerpo.get('cambio')}"] = {**cuerpo, "hora": time.strftime("%H:%M:%S")}
        elif ruta == "/api/foco":
            emitir("foco", cuerpo)
        elif ruta == "/api/recargar":
            recargar()
        else:
            return self._enviar(404)
        self._enviar(204)


# ---------- herramientas MCP ----------

class Fallo(Exception):
    pass


def _remoto(ruta, cuerpo=None):
    req = urllib.request.Request(f"http://127.0.0.1:{PUERTO}{ruta}", method="POST" if cuerpo is not None else "GET",
                                 data=None if cuerpo is None else json.dumps(cuerpo).encode(),
                                 headers={"Content-Type": "application/json", "Origin": f"http://127.0.0.1:{PUERTO}"})
    with urllib.request.urlopen(req, timeout=5) as r:
        datos = r.read()
    return json.loads(datos) if datos else None


def _fuente(sistema):
    for f in nucleo.ficheros():
        try:
            if nucleo.leer(f)["sistema"]["id"] == sistema:
                return f
        except Exception:
            continue
    raise Fallo(f"No hay ningún sistema '{sistema}'. Usa ver_sistemas.")


def _guardar(ruta, fuente):
    errores = nucleo.validar(nucleo.fusionar(fuente))
    if errores:
        raise Fallo("No se ha guardado nada. Problemas:\n- " + "\n- ".join(errores))
    nucleo.escribir(ruta, fuente)
    if not E.remoto:
        recargar()


def ver_sistemas():
    modelos, errores = nucleo.cargar_todos()
    lineas = [f"PactoCode: http://127.0.0.1:{PUERTO}/"]
    for m in modelos.values():
        lineas.append(f"- {m['sistema']['id']}: {m['sistema']['nombre']} ({len(m['piezas'])} piezas, "
                      f"{len(m['conexiones'])} conexiones, {len(m['recorridos'])} recorridos, {len(m['cambios'])} cambios)")
    for f, es in errores.items():
        lineas.append(f"- {f} tiene errores: " + "; ".join(es))
    return "\n".join(lineas)


def ver_modelo(sistema, fusionado=False):
    f = _fuente(sistema)
    m = nucleo.leer(f)
    return json.dumps(nucleo.fusionar(m) if fusionado else m, ensure_ascii=False, indent=1)


def _clave(tipo, obj):
    k = TIPOS[tipo][1]
    return tuple(obj.get(x) for x in k) if isinstance(k, tuple) else obj.get(k)


def cambiar_modelo(sistema, operaciones):
    f = _fuente(sistema)
    m = nucleo.leer(f)
    hecho = []
    for op in operaciones:
        tipo, accion = op.get("tipo"), op.get("op")
        if tipo == "sistema" and accion in ("poner", "ajustar"):
            m["sistema"].update(op.get("valor", {}))
            hecho.append("sistema ajustado")
            continue
        if tipo not in TIPOS:
            raise Fallo(f"Tipo desconocido: {tipo}. Usa uno de: sistema, {', '.join(TIPOS)}.")
        lista = m.setdefault(TIPOS[tipo][0], [])
        valor = op.get("valor") or {}
        clave = _clave(tipo, valor) if valor else (op.get("id") if not isinstance(TIPOS[tipo][1], tuple)
                                                   else tuple(op.get(x) for x in TIPOS[tipo][1]))
        i = next((n for n, x in enumerate(lista) if _clave(tipo, x) == clave), None)
        if accion == "poner":
            if i is None:
                lista.append(valor)
                hecho.append(f"{tipo} {clave} añadido")
            else:
                lista[i] = valor
                hecho.append(f"{tipo} {clave} sustituido")
        elif accion == "ajustar":
            if i is None:
                raise Fallo(f"No existe {tipo} {clave} para ajustarlo.")
            lista[i].update(valor)
            hecho.append(f"{tipo} {clave} ajustado")
        elif accion == "quitar":
            if i is None:
                raise Fallo(f"No existe {tipo} {clave}.")
            lista.pop(i)
            hecho.append(f"{tipo} {clave} quitado")
            if tipo == "pieza":
                antes = len(m.get("conexiones", []))
                m["conexiones"] = [c for c in m.get("conexiones", []) if clave not in (c["de"], c["a"])]
                if antes != len(m["conexiones"]):
                    hecho.append(f"{antes - len(m['conexiones'])} conexiones de {clave} quitadas")
        else:
            raise Fallo(f"Operación desconocida: {accion}. Usa poner, ajustar o quitar.")
    _guardar(f, m)
    return "Guardado. " + "; ".join(hecho) + ". La pantalla ya lo enseña."


def crear_sistema(modelo):
    sid = modelo.get("sistema", {}).get("id")
    if not sid or not sid.replace("-", "").replace("_", "").isalnum():
        raise Fallo("El modelo necesita sistema.id, solo con letras, números, - o _.")
    ruta = nucleo.MODELOS / f"{sid}.json"
    if ruta.exists():
        raise Fallo(f"Ya existe {ruta.name}. Usa cambiar_modelo.")
    modelo.setdefault("version", 0)
    _guardar(ruta, modelo)
    return f"Sistema {sid} creado en {ruta}."


def senalar(texto="", sistema=None, piezas=None, recorrido=None, dato=None, lente=None, nivel=None, reproducir=False):
    foco = {"texto": texto, "sis": sistema, "piezas": piezas or [], "recorrido": recorrido, "dato": dato,
            "lente": lente, "nivel": nivel, "reproducir": reproducir}
    foco = {k: v for k, v in foco.items() if v not in (None, [], "")}
    if E.remoto:
        _remoto("/api/foco", foco)
        n = _remoto("/api/estado")["clientes"]
    else:
        emitir("foco", foco)
        with E.lock:
            n = len(E.clientes)
    if not n:
        return f"Nadie tiene PactoCode abierto. Pide al usuario que abra http://127.0.0.1:{PUERTO}/"
    return f"Enseñado en {n} pantalla{'s' if n != 1 else ''}."


def que_mira_el_usuario():
    if E.remoto:
        est = _remoto("/api/estado")
    else:
        with E.lock:
            est = {"seleccion": E.seleccion, "decisiones": E.decisiones, "errores": E.errores, "clientes": len(E.clientes)}
    if not est["clientes"]:
        est["aviso"] = f"Nadie tiene PactoCode abierto ahora (http://127.0.0.1:{PUERTO}/)."
    return json.dumps(est, ensure_ascii=False, indent=1)


OPERACION = {"type": "object", "properties": {
    "op": {"type": "string", "enum": ["poner", "ajustar", "quitar"],
           "description": "poner: añade o sustituye entero. ajustar: cambia solo los campos dados. quitar: borra (una pieza se lleva sus conexiones)."},
    "tipo": {"type": "string", "enum": ["sistema", *TIPOS]},
    "valor": {"type": "object", "description": "El objeto (poner) o los campos a cambiar (ajustar), con su clave: id; conexión: de, a, efecto; hallazgo: frase."},
    "id": {"type": "string", "description": "Para quitar por id."},
    "de": {"type": "string"}, "a": {"type": "string"}, "efecto": {"type": "string"}},
    "required": ["op", "tipo"]}

HERRAMIENTAS = [
    {"name": "ver_sistemas", "description": "Lista los sistemas que hay en PactoCode, con su tamaño, y la dirección de la interfaz.",
     "inputSchema": {"type": "object", "properties": {}}, "fn": ver_sistemas},
    {"name": "ver_modelo", "description": "Devuelve el modelo de un sistema (formato en pactocode/FORMATO.md). Por defecto el fichero fuente, que es lo que se edita; con fusionado=true, lo que ve la pantalla, con lo añadido por el análisis automático.",
     "inputSchema": {"type": "object", "properties": {"sistema": {"type": "string"}, "fusionado": {"type": "boolean"}}, "required": ["sistema"]}, "fn": ver_modelo},
    {"name": "cambiar_modelo", "description": "Cambia un sistema con una lista de operaciones y lo guarda. Se valida entero antes de guardar: si algo no cuadra (una conexión a una pieza que no existe, un recorrido roto), no se guarda nada y se devuelven los problemas. La pantalla del usuario se actualiza sola y resalta lo que cambió.",
     "inputSchema": {"type": "object", "properties": {"sistema": {"type": "string"}, "operaciones": {"type": "array", "items": OPERACION}}, "required": ["sistema", "operaciones"]}, "fn": cambiar_modelo},
    {"name": "crear_sistema", "description": "Crea un sistema nuevo a partir de un modelo completo (al menos sistema.id, sistema.nombre, capas y piezas).",
     "inputSchema": {"type": "object", "properties": {"modelo": {"type": "object"}}, "required": ["modelo"]}, "fn": crear_sistema},
    {"name": "senalar", "description": "Enseña algo al usuario en su pantalla de PactoCode: resalta piezas con un latido y muestra un texto. Puede abrir un recorrido (y reproducirlo), un dato, una lente o un nivel. Úsalo para guiar la mirada mientras explicas.",
     "inputSchema": {"type": "object", "properties": {
         "texto": {"type": "string"}, "sistema": {"type": "string"}, "piezas": {"type": "array", "items": {"type": "string"}},
         "recorrido": {"type": "string"}, "reproducir": {"type": "boolean"}, "dato": {"type": "string"},
         "lente": {"type": "string", "enum": ["recorridos", "datos", "radio", "preguntas", "cambios"]},
         "nivel": {"type": "string", "enum": ["s", "m", "a"]}}}, "fn": senalar},
    {"name": "que_mira_el_usuario", "description": "Lo que el usuario tiene abierto en PactoCode (sistema, lente, pieza, recorrido, paso, dato) y sus decisiones sobre los cambios (aprobar, pedir cambios, rechazar, con su nota). Las decisiones son del usuario: léelas antes de aplicar un cambio.",
     "inputSchema": {"type": "object", "properties": {}}, "fn": que_mira_el_usuario},
]
INSTRUCCIONES = ("PactoCode enseña sistemas de software como mapas de piezas, datos y recorridos, sin código. "
                 "Mantén el modelo al día con cambiar_modelo mientras trabajas, y usa senalar para enseñar al usuario de qué hablas. "
                 "Nunca apliques un cambio que el usuario haya rechazado; consulta que_mira_el_usuario.")

_salida = threading.Lock()


def _responder(id_, resultado=None, error=None):
    msg = {"jsonrpc": "2.0", "id": id_}
    msg["error" if error else "result"] = error or resultado
    with _salida:
        sys.stdout.write(json.dumps(msg, ensure_ascii=False) + "\n")
        sys.stdout.flush()


def mcp():
    funciones = {h["name"]: h["fn"] for h in HERRAMIENTAS}
    publicas = [{k: v for k, v in h.items() if k != "fn"} for h in HERRAMIENTAS]
    for linea in sys.stdin:
        if not linea.strip():
            continue
        try:
            msg = json.loads(linea)
        except json.JSONDecodeError:
            continue
        metodo, id_ = msg.get("method"), msg.get("id")
        params = msg.get("params") or {}
        if metodo == "initialize":
            _responder(id_, {"protocolVersion": params.get("protocolVersion", "2025-06-18"),
                             "capabilities": {"tools": {}}, "serverInfo": {"name": "pactocode", "version": "0.1"},
                             "instructions": INSTRUCCIONES})
        elif metodo == "tools/list":
            _responder(id_, {"tools": publicas})
        elif metodo == "tools/call":
            nombre, args = params.get("name"), params.get("arguments") or {}
            try:
                if nombre not in funciones:
                    raise Fallo(f"No hay ninguna herramienta '{nombre}'.")
                texto = funciones[nombre](**args)
                _responder(id_, {"content": [{"type": "text", "text": texto}]})
            except (Fallo, TypeError, OSError) as e:
                _responder(id_, {"content": [{"type": "text", "text": str(e)}], "isError": True})
        elif metodo == "ping":
            _responder(id_, {})
        elif id_ is not None:
            _responder(id_, error={"code": -32601, "message": f"Método desconocido: {metodo}"})


def main():
    modo_mcp = "--mcp" in sys.argv
    recargar(avisar=False)
    for f, es in E.errores.items():
        log(f"{f} tiene errores:", "; ".join(es))
    try:
        servidor = ThreadingHTTPServer(("127.0.0.1", PUERTO), Peticion)
        servidor.daemon_threads = True
    except OSError:
        servidor = None
        if not modo_mcp:
            log(f"El puerto {PUERTO} está ocupado. Cambia PACTOCODE_PUERTO.")
            sys.exit(1)
        log(f"El puerto {PUERTO} está ocupado: uso el PactoCode que ya corre allí.")
    if servidor:
        threading.Thread(target=servidor.serve_forever, daemon=True).start()
        threading.Thread(target=vigilar, daemon=True).start()
        log(f"PactoCode en http://127.0.0.1:{PUERTO}/")
    E.remoto = servidor is None
    if modo_mcp:
        mcp()
    else:
        try:
            while True:
                time.sleep(3600)
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
