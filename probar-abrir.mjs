// Prueba en Chrome sin ventana "Abrir proyecto…" (elegir.rs): pide la carpeta al explorador del sistema por el portal de
// escritorio, abre la elegida, no hace nada si se cierra sin elegir, no abre dos a la vez y, sin portal, enseña la lista
// de carpetas de PactoCode. El portal es de mentira, en un bus propio: no sale ninguna ventana en la pantalla.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal.
// Necesita node 22+, Chrome o Chromium, dbus-daemon y python3 con gi. Uso: node pactocode/probar-abrir.mjs   (antes: cargo
// build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
import {spawn, execFileSync} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import net from 'node:net';
import {alCortar, carpetaTemporal} from './probar-temporal.mjs';

const DIR = path.dirname(new URL(import.meta.url).pathname);
const EXE = path.join(DIR, 'app/target/debug/pactocode');
const espera = ms => new Promise(r => setTimeout(r, ms));
const noSePuede = msg => { console.log('sin probar: ' + msg); process.exit(2); };
if (!fs.existsSync(EXE)) noSePuede('falta app/target/debug/pactocode (cargo build en app/)');
const CHROME = ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser'].find(c => {
  try { execFileSync('which', [c], {stdio: 'ignore'}); return true; } catch { return false; }
});
if (!CHROME) noSePuede('no hay Chrome ni Chromium');
if (typeof WebSocket === 'undefined') noSePuede('este node no trae WebSocket (hace falta node 22 o más)');

const tmp = carpetaTemporal('abrir');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), raiz = path.join(tmp, 'mis proyectos');
for (const d of [datos, bin, path.join(raiz, 'añil uno'), path.join(datos, 'modelos')]) fs.mkdirSync(d, {recursive: true});
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba'},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}, null, 1));
fs.writeFileSync(path.join(bin, 'gh'), '#!/bin/bash\necho "gh de prueba" >&2; exit 1\n', {mode: 0o755});
// Un portal de escritorio de mentira en un bus propio: contesta lo que diga el fichero `respuesta` y apunta lo pedido.
const respuesta = path.join(tmp, 'respuesta.json'), pedido = path.join(tmp, 'pedido.json');
fs.writeFileSync(path.join(tmp, 'portal.py'), `
import json, os, sys
from gi.repository import Gio, GLib
X = """<node><interface name="org.freedesktop.portal.FileChooser"><method name="OpenFile"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method><property name="version" type="u" access="read"/></interface></node>"""
RESPUESTA, PEDIDO = sys.argv[1:3]
def llamada(con, quien, ruta, inter, metodo, par, inv):
    _, titulo, op = par.unpack()
    json.dump({"titulo": titulo, "directory": op.get("directory"), "desde": bytes(op.get("current_folder", [])).rstrip(b"\\0").decode()}, open(PEDIDO, "w"))
    asa = "/org/freedesktop/portal/desktop/request/%s/%s" % (quien[1:].replace(".", "_"), op["handle_token"])
    inv.return_value(GLib.Variant("(o)", (asa,)))
    r = json.load(open(RESPUESTA))
    def contesta():
        con.emit_signal(quien, asa, "org.freedesktop.portal.Request", "Response", GLib.Variant("(ua{sv})", (r["codigo"], {"uris": GLib.Variant("as", r.get("uris", []))})))
        return False
    GLib.timeout_add(r.get("tarda", 50), contesta)
con = Gio.bus_get_sync(Gio.BusType.SESSION)
con.register_object("/org/freedesktop/portal/desktop", Gio.DBusNodeInfo.new_for_xml(X).interfaces[0], llamada, lambda *a: GLib.Variant("u", 4), None)
Gio.bus_own_name_on_connection(con, "org.freedesktop.portal.Desktop", 0, lambda *a: print("listo", flush=True), None)
GLib.MainLoop().run()
`);
// El bus, sin servicios que se lancen solos: ni el portal ni el llavero de verdad.
fs.writeFileSync(path.join(tmp, 'bus.conf'), `<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path=${tmp}/bus</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>`);
try { execFileSync('python3', ['-c', 'from gi.repository import Gio'], {stdio: 'ignore'}); execFileSync('which', ['dbus-daemon'], {stdio: 'ignore'}); }
catch { fs.rmSync(tmp, {recursive: true, force: true}); noSePuede('faltan dbus-daemon o python3 con gi'); }
const BUS = `unix:path=${tmp}/bus`;
const bus = spawn('dbus-daemon', ['--config-file=' + path.join(tmp, 'bus.conf'), '--nofork'], {stdio: 'ignore'});
for (let i = 0; i < 50 && !fs.existsSync(path.join(tmp, 'bus')); i++) await espera(100);
const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR, PACTOCODE_RAIZ: raiz, HOME: tmp, DBUS_SESSION_BUS_ADDRESS: BUS};
const srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});
let portal = null;
const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  try { portal?.kill(); } catch {}
  try { bus.kill(); } catch {}
  for (const p of fs.readdirSync('/proc').filter(p => /^\d+$/.test(p))) {
    try { if (+p !== process.pid && fs.readFileSync(`/proc/${p}/environ`, 'latin1').split('\0').includes('PACTOCODE_DATOS=' + datos)) process.kill(+p, 'SIGKILL'); } catch {}
  }
  setTimeout(() => { fs.rmSync(tmp, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500);
};
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });
alCortar(cerrar);

const api = (r, cuerpo) => fetch(U + r, {method: 'POST', headers: {'Content-Type': 'application/json', Origin: U}, body: JSON.stringify(cuerpo)})
  .then(async x => ({status: x.status, ...(await x.json().catch(() => ({})))}));
for (let i = 0; i < 50; i++) { try { await fetch(U + '/api/terminales'); break; } catch { await espera(100); } }

let puerto;
for (let i = 0; i < 100 && !puerto; i++) { await espera(100); try { puerto = fs.readFileSync(path.join(perfil, 'DevToolsActivePort'), 'utf8').split('\n')[0]; } catch {} }
if (!puerto) { console.log('sin probar: Chrome no arrancó'); cerrar(2); await espera(1e9); }
let pagina;
for (let i = 0; i < 50 && !pagina; i++) {
  try { pagina = (await (await fetch(`http://127.0.0.1:${puerto}/json/list`)).json()).find(p => p.type === 'page'); } catch {}
  if (!pagina) await espera(100);
}
const ws = new WebSocket(pagina.webSocketDebuggerUrl);
await new Promise(r => ws.onopen = r);
let n = 0; const pend = {}; const errores = [];
ws.onmessage = m => {
  const v = JSON.parse(m.data);
  if (v.method === 'Runtime.exceptionThrown') errores.push(v.params.exceptionDetails.exception?.description || v.params.exceptionDetails.text);
  pend[v.id]?.(v);
};
const cdp = (method, params = {}) => new Promise(r => { const id = ++n; pend[id] = r; ws.send(JSON.stringify({id, method, params})); });
const ev = async e => (await cdp('Runtime.evaluate', {expression: e, returnByValue: true, awaitPromise: true})).result?.result?.value;
await cdp('Runtime.enable'); await cdp('Page.enable');
async function hasta(expr, ms, cada = 100) {
  const t0 = Date.now();
  while (Date.now() - t0 < ms) { const v = await ev(expr); if (v) return v; await espera(cada); }
  return null;
}
let fallos = 0;
const comprobar = (bien, que, detalle = '') => { fallos += !bien; console.log((bien ? 'ok     ' : 'FALLA  ') + que + (detalle ? ` (${detalle})` : '')); };
const toastDe = t => `(document.querySelector('#toast-txt')?.textContent || '').includes(${JSON.stringify(t)})`;
const clic = (mayus = false) => ev(`document.querySelector('#btn-abrir').dispatchEvent(new MouseEvent('click', {bubbles: true, shiftKey: ${mayus}}))`);
const ABIERTO = `document.querySelector('#dlg-abrir').open`;

await cdp('Page.navigate', {url: U + '/#inicio'});
comprobar(await hasta(`typeof S !== 'undefined' && S.vivo && !document.querySelector('#btn-abrir').hidden`, 15000), 'la página abre en vivo');

// 1. Sin portal: la lista propia, y lo dice.
await clic();
comprobar(await hasta(`${ABIERTO} && document.querySelector('#msg-abrir').textContent.includes('explorador del sistema')`, 8000), 'sin portal sale la lista de PactoCode, y dice por qué');
comprobar(await hasta(`!!document.querySelector('#sug-abrir [data-ruta$="añil uno"]')`, 5000), 'con las carpetas de siempre');
await ev(`document.querySelector('#dlg-abrir').close()`);

// 2. Con portal: se le pide una carpeta, y la elegida se abre.
portal = spawn('python3', [path.join(tmp, 'portal.py'), respuesta, pedido], {env: {...process.env, DBUS_SESSION_BUS_ADDRESS: BUS}, stdio: ['ignore', 'pipe', 'inherit']});
await new Promise(r => { portal.stdout.once('data', r); setTimeout(r, 8000); });
const contesta = r => fs.writeFileSync(respuesta, JSON.stringify(r));
contesta({codigo: 1});
await clic();
await hasta(`!document.querySelector('#btn-abrir').disabled`, 5000);
const pide = fs.existsSync(pedido) ? JSON.parse(fs.readFileSync(pedido, 'utf8')) : {};
comprobar(pide.directory === true && pide.desde === raiz, 'se piden carpetas, empezando en la de proyectos', JSON.stringify(pide));
comprobar(await ev(`!${ABIERTO} && S.inicio`), 'cerrarlo sin elegir no hace nada');
contesta({codigo: 0, uris: ['file://' + encodeURI(path.join(raiz, 'añil uno'))]});
await clic();
comprobar(await hasta(`!S.inicio && MOD[S.sis]?.sistema.fuente?.ruta?.endsWith('/mis proyectos/añil uno')`, 10000), 'la carpeta elegida se abre, con espacios y eñes en la ruta', await ev(`S.sis`));
comprobar(await ev(`!${ABIERTO} && consSis() === S.sis`), 'sin pasar por la lista, y las consolas quedan en ella');

// 3. Una carpeta que ya no existe: se dice.
contesta({codigo: 0, uris: ['file:///no/existe']});
await clic();
comprobar(await hasta(toastDe('No existe la carpeta'), 5000), 'si no se puede abrir, se dice en un aviso');

// 4. Uno a la vez, y desde el móvil ninguno.
contesta({codigo: 1, tarda: 1500});
const uno = api('/api/elegir-carpeta', {}); await espera(400);
comprobar((await api('/api/elegir-carpeta', {})).status === 409, 'con uno abierto no se abre otro');
comprobar((await uno).status === 200, 'el primero sigue');
contesta({codigo: 1});
comprobar((await api('/api/elegir-carpeta', {})).status === 200, 'y al cerrarlo se puede abrir otro');
const movil = await fetch(U + '/api/elegir-carpeta', {method: 'POST', headers: {'Content-Type': 'application/json', Origin: U, 'x-pactocode-aparato': 'movil'}, body: '{}'});
comprobar(movil.status === 403, 'desde el móvil no se abre', String(movil.status));

// 5. Con Mayúsculas, escribir la ruta.
await clic(true);
comprobar(await hasta(ABIERTO, 3000), 'con Mayúsculas sale el cuadro para escribir la ruta');

comprobar(!errores.length, 'sin errores en la página', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} fallos` : '\nAbrir proyecto pasa');
cerrar(fallos ? 1 : 0);
