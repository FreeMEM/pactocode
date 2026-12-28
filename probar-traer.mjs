// Prueba en Chrome sin ventana "Traer aquí": una sesión de Claude Code abierta en otra terminal se cierra allí y se
// reanuda en una consola de PactoCode, con su conversación, su cuenta, su nombre, sus permisos y su modelo. Y cuándo no:
// la que trabaja pide confirmarlo, y no se toca la que va en segundo plano, la que no tiene conversación guardada ni
// (nunca a la fuerza) la que no se cierra.
// Arranca su propio PactoCode en un puerto libre, con una carpeta personal y de datos temporales y un claude de mentira.
// Uso: node pactocode/probar-traer.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = carpetaTemporal('traer');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin');
fs.mkdirSync(datos); fs.mkdirSync(bin);
const casa = path.join(tmp, 'casa'), proy = path.join(casa, 'proy'), dentro = path.join(proy, 'rama');
for (const d of [dentro, path.join(casa, '.claude/projects/x'), path.join(casa, '.claude/sessions'), path.join(casa, '.claude-otra/projects/x'), path.join(casa, '.claude-otra/sessions')]) fs.mkdirSync(d, {recursive: true});
fs.mkdirSync(path.join(datos, 'modelos'));
fs.writeFileSync(path.join(datos, 'modelos/prueba.json'), JSON.stringify({sistema: {id: 'prueba', nombre: 'Prueba', fuente: {ruta: proy}}, piezas: [], conexiones: [], recorridos: []}));
// Un claude de mentira: deja su ficha en sessions/ como el de verdad, apunta con qué lo lanzaron y se va con SIGTERM
// (salvo TERCO=1).
const lanzados = path.join(tmp, 'lanzados');
fs.writeFileSync(path.join(bin, 'claude'), `#!/bin/bash
conf="\${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
printf '%s\\n' "$$|$CLAUDE_CONFIG_DIR|$PWD|$*" >> "${lanzados}"
s="$SESION"; n="$NOMBRE"; a=("$@")
for ((i = 0; i < $#; i++)); do case "\${a[i]}" in --resume) s="\${a[i+1]}";; -n) n="\${a[i+1]}";; esac; done
arr=$(sed 's/.*) //' /proc/$$/stat | cut -d' ' -f20)
echo "{\\"pid\\":$$,\\"sessionId\\":\\"$s\\",\\"cwd\\":\\"$PWD\\",\\"startedAt\\":$(date +%s)000,\\"procStart\\":\\"$arr\\",\\"kind\\":\\"\${TIPO:-interactive}\\",\\"entrypoint\\":\\"cli\\",\\"name\\":\\"$n\\",\\"status\\":\\"\${ESTADO:-idle}\\"}" > "$conf/sessions/$$.json"
if [ "$TERCO" = 1 ]; then trap '' TERM; else trap 'rm -f "$conf/sessions/$$.json"; exit 0' TERM; fi
echo "claude de prueba: $n"
while :; do sleep 0.1; done
`, {mode: 0o755});
const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, HOME: casa, CLAUDE_CONFIG_DIR: '', PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
delete entorno.CLAUDE_CONFIG_DIR;
const srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});

// El proceso de las consolas de esta prueba (y sus hijos): el que lleva nuestra carpeta de datos en su entorno.
const deLaPrueba = () => fs.readdirSync('/proc').filter(p => /^\d+$/.test(p)).filter(p => {
  try { return fs.readFileSync(`/proc/${p}/environ`, 'latin1').split('\0').includes('PACTOCODE_DATOS=' + datos); } catch { return false; }
}).map(Number).filter(p => p !== process.pid);
const matar = () => { for (const p of deLaPrueba()) { try { process.kill(p, 'SIGKILL'); } catch {} } };

const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  matar();
  setTimeout(() => { fs.rmSync(tmp, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500);
};
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });
alCortar(cerrar);

const api = (r, cuerpo) => fetch(U + r, cuerpo === undefined ? {} : {method: 'POST', headers: {'Content-Type': 'application/json', Origin: U}, body: JSON.stringify(cuerpo)}).then(x => x.json());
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

const vivo = p => { try { return !/\) Z /.test(fs.readFileSync(`/proc/${p}/stat`, 'latin1')); } catch { return false; } };
const lineas = () => { try { return fs.readFileSync(lanzados, 'utf8').trim().split('\n').map(l => { const [pid, cuenta, cwd, args] = l.split('|'); return {pid: Number(pid), cuenta, cwd, args}; }); } catch { return []; } };
// Una sesión en "otra terminal": un proceso suelto, que no cuelga de ninguna consola.
let nid = 0;
async function abrir(nombre, args = [], env = {}, conv = true) {
  const id = `0199aa11-2222-4333-8444-5555666677${String(10 + nid++)}`;
  const conf = env.CLAUDE_CONFIG_DIR || path.join(casa, '.claude');
  if (conv) fs.writeFileSync(path.join(conf, 'projects/x', id + '.jsonl'), '{}\n');
  const p = spawn(path.join(bin, 'claude'), [...args, '-n', nombre], {cwd: env.EN || dentro, env: {...entorno, SESION: id, ...env}, stdio: 'ignore'});
  for (let i = 0; i < 50 && !fs.existsSync(path.join(conf, `sessions/${p.pid}.json`)); i++) await espera(50);
  return {pid: p.pid, id};
}
const boton = pid => `document.querySelector('#inicio [data-act="sesion-traer"][data-id="s${pid}"]')`;
const traer = (pid, mas = {}) => api('/api/terminal/traer', {pid, ...mas});

// Un proyecto en ~/proy: la sesión de una carpeta de dentro va a sus consolas.
const [a, b2, fondo, sin, terca] = await Promise.all([
  abrir('jefe', ['--model', 'opus', '--dangerously-skip-permissions'], {CLAUDE_CONFIG_DIR: path.join(casa, '.claude-otra')}),
  abrir('ocupada', [], {ESTADO: 'busy'}), abrir('fondo', [], {TIPO: 'bg'}), abrir('sin-guardar', [], {}, false), abrir('terca', [], {TERCO: '1'})]);

// 1. El botón, en Inicio, y la sesión parada se trae a la primera.
await cdp('Page.navigate', {url: U + '/#inicio'});
comprobar(!!await hasta(`!!${boton(a.pid)}`, 20000), 'Inicio enseña "Traer aquí" en una sesión de otra terminal');
comprobar(await ev(`!!document.querySelector('[data-ini-sesion="s${fondo.pid}"]') && !${boton(fondo.pid)}`), 'una sesión en segundo plano no lo lleva');
await ev(`${boton(a.pid)}.click()`);
const tab = await hasta(`[...document.querySelectorAll('.cons-tab')].map(t => t.textContent).find(t => t.startsWith('jefe'))`, 15000);
comprobar(!!tab, 'se abre su consola con su nombre', tab || await ev(`document.querySelector('#toast')?.textContent`));
comprobar(!vivo(a.pid), 'la de la otra terminal se ha cerrado');
await hasta(`true`, 1); await espera(300);
const l = lineas().find(x => x.args.includes('--resume ' + a.id));
comprobar(!!l, 'reanuda la misma conversación', l?.args);
comprobar(!!l && l.args.includes('--model opus') && l.args.includes('--dangerously-skip-permissions') && l.args.includes('-n jefe'), 'con su modelo, sus permisos y su nombre');
comprobar(l?.cuenta === path.join(casa, '.claude-otra') && l?.cwd === dentro, 'con su cuenta y en su carpeta', `${l?.cuenta} ${l?.cwd}`);
comprobar(!!await hasta(`!${boton(l?.pid)}`, 5000), 'la traída ya no lleva el botón');
let g = [];
for (let i = 0; i < 30 && !g.some(c => c.sesion === a.id); i++) { await espera(200); try { g = JSON.parse(fs.readFileSync(path.join(datos, 'consolas.json'), 'utf8')); } catch {} }
comprobar(g.find(c => c.sesion === a.id)?.opciones?.join(' ') === '--model opus --dangerously-skip-permissions', 'y se guarda para reabrirla igual tras un apagón', JSON.stringify(g));
comprobar(g.find(c => c.sesion === a.id)?.sis === 'prueba', 'va a las consolas del proyecto que contiene su carpeta', g.find(c => c.sesion === a.id)?.sis);
const ya = await traer(l?.pid);
comprobar(ya.ya === true && ya.id === g.find(c => c.sesion === a.id)?.id && vivo(l.pid), 'pedir traer una que ya está aquí lleva a su consola, sin tocarla', JSON.stringify(ya));

// 2. La que trabaja: la primera pulsación avisa, la segunda la trae.
await ev(`${boton(b2.pid)}.click()`);
const aviso = await hasta(`(document.querySelector('#toast')?.textContent || '').includes('está trabajando') && document.querySelector('#toast').textContent`, 5000);
comprobar(!!aviso && vivo(b2.pid), 'una que trabaja avisa y no se toca', aviso || '');
await ev(`${boton(b2.pid)}.click()`);
comprobar(!!await hasta(`[...document.querySelectorAll('.cons-tab')].some(t => t.textContent.startsWith('ocupada'))`, 15000) && !vivo(b2.pid), 'pulsando otra vez, se trae');

// 3. Las que no.
const antes = lineas().length;
const [ef, es, et, no] = await Promise.all([traer(fondo.pid), traer(sin.pid), traer(terca.pid), traer(process.pid)]);
comprobar(/segundo plano/.test(ef.error) && vivo(fondo.pid), 'en segundo plano: no', ef.error);
comprobar(/conversación guardada/.test(es.error) && vivo(sin.pid), 'sin conversación guardada: no, que se perdería', es.error);
comprobar(/no termina de cerrarse/.test(et.error) && vivo(terca.pid), 'si no se cierra, ni se mata ni se abre dos veces', et.error);
comprobar(/ya no está abierta/.test(no.error), 'un proceso que no es una sesión: no', no.error);
comprobar(lineas().length === antes, 'ninguna de esas ha abierto otra');
const otro = await fetch(U + '/api/terminal/traer', {method: 'POST', headers: {'Content-Type': 'application/json', Origin: 'http://malo.example'}, body: JSON.stringify({pid: sin.pid})});
comprobar(otro.status === 403 && vivo(sin.pid), 'otra página no puede pedirlo', String(otro.status));

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nTraer aquí pasa');
ws.close();
cerrar(fallos ? 1 : 0);
