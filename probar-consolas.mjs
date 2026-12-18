// Prueba en Chrome sin ventana el ancho de las consolas: una pestaña oculta no se queda en 80×24 (el tamaño con que
// nace xterm.js) mientras le llega la salida, su PTY tiene el tamaño de la que se ve, y al conectar lo que corre dentro
// recibe un SIGWINCH para volver a pintarse entero. Sin esto, Claude Code dibuja para un ancho y xterm.js lo pinta en
// otro, y la pantalla se llena de trozos (plantilla.html, medirCons y repintarCons).
// Arranca su propio PactoCode en un puerto libre, con una carpeta de datos temporal y un codex de mentira que apunta
// cada tamaño que le da el PTY. Necesita node 22+ y Chrome o Chromium.
// Uso: node pactocode/probar-consolas.mjs   (antes: cargo build en app/; PACTOCODE_EXE para usar otro binario).
// Sale con 0 si pasa, 1 si falla, 2 si no puede.
import {spawn, execFileSync} from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';

const DIR = path.dirname(new URL(import.meta.url).pathname);
const EXE = process.env.PACTOCODE_EXE || path.join(DIR, 'app/target/debug/pactocode');
const espera = ms => new Promise(r => setTimeout(r, ms));
const noSePuede = msg => { console.log('sin probar: ' + msg); process.exit(2); };
if (!fs.existsSync(EXE)) noSePuede('falta app/target/debug/pactocode (cargo build en app/)');
const CHROME = ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser'].find(c => {
  try { execFileSync('which', [c], {stdio: 'ignore'}); return true; } catch { return false; }
});
if (!CHROME) noSePuede('no hay Chrome ni Chromium');
if (typeof WebSocket === 'undefined') noSePuede('este node no trae WebSocket (hace falta node 22 o más)');

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pactocode-consolas-'));
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), tams = path.join(tmp, 'tams');
fs.mkdirSync(datos); fs.mkdirSync(bin); fs.mkdirSync(tams);
// Un codex de mentira: apunta "filas columnas" al arrancar y con cada SIGWINCH, en un fichero por proceso.
fs.writeFileSync(path.join(bin, 'codex'), `#!/bin/bash
f="${tams}/$$"
apunta() { stty size < /dev/tty >> "$f"; }
trap apunta WINCH
apunta
echo "codex de prueba"
while :; do sleep 0.1; done
`, {mode: 0o755});
const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
const srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});

const deLaPrueba = () => fs.readdirSync('/proc').filter(p => /^\d+$/.test(p)).filter(p => {
  try { return fs.readFileSync(`/proc/${p}/environ`, 'latin1').split('\0').includes('PACTOCODE_DATOS=' + datos); } catch { return false; }
}).map(Number).filter(p => p !== process.pid);
const matar = () => { for (const p of deLaPrueba()) { try { process.kill(p, 'SIGKILL'); } catch {} } };

const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', '--window-size=1600,1000', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  matar();
  setTimeout(() => { fs.rmSync(tmp, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500);
};
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });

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
// Lo que apuntó cada codex, en orden de arranque: [[filas, columnas], ...] por proceso.
const tamanos = () => fs.readdirSync(tams).sort((a, b) => a - b).map(f => fs.readFileSync(path.join(tams, f), 'utf8').trim().split('\n').map(l => l.split(' ').map(Number)));
const ultimo = l => l[l.length - 1] || [];

// 1. Dos consolas de Codex: la segunda se ve, la primera queda oculta.
await cdp('Page.navigate', {url: U + '/#inicio'});
await hasta(`document.getElementById('btn-cons') && !document.getElementById('btn-cons').hidden`, 15000);
await ev(`document.getElementById('btn-cons').click()`);
await hasta(`document.querySelector('[data-cons-agente]')`, 10000);
await ev(`(() => { const s = document.querySelector('[data-cons-agente]'); s.value = 'codex'; s.dispatchEvent(new Event('change', {bubbles: true})); })()`);
await hasta(`document.querySelector('[data-cons-nueva]')?.textContent === '+ Codex CLI'`, 5000);
for (const k of [1, 2]) {
  await ev(`document.querySelector('[data-cons-nueva]').click()`);
  comprobar(!!await hasta(`[...document.querySelectorAll('.cons-tab')].some(t => t.textContent.startsWith('Codex ${k}'))`, 15000), `se abre "Codex ${k}"`);
}
await hasta(`fetch('/api/terminales').then(r => r.json()).then(l => l.length === 2)`, 5000);

// 2. Se recarga la página, como al volver a conectar: la oculta se crea sin poder medirse.
await cdp('Page.reload');
await hasta(`document.getElementById('btn-cons') && !document.getElementById('btn-cons').hidden`, 15000);
await ev(`document.getElementById('btn-cons').click()`);
await hasta(`document.querySelectorAll('[data-term]').length === 2`, 10000);
await espera(1500);
// El tamaño de cada xterm, [filas, columnas]: la que se ve y la oculta.
const medir = () => ev(`(() => { const [v, o] = [...document.querySelectorAll('[data-term]')].sort((a, b) => a.hidden - b.hidden).map(e => TERMS[e.dataset.term].term); return {visible: [v.rows, v.cols], oculta: [o.rows, o.cols]}; })()`);
const vista = await medir();
comprobar(vista?.visible[1] > 100, 'la consola que se ve ocupa su ancho', JSON.stringify(vista?.visible));
comprobar(JSON.stringify(vista?.oculta) === JSON.stringify(vista?.visible), 'la oculta tiene el tamaño de la que se ve, no 80×24', `oculta ${JSON.stringify(vista?.oculta)}`);
const t = tamanos();
comprobar(t.length === 2 && t.every(l => JSON.stringify(ultimo(l)) === JSON.stringify(vista?.visible)), 'el PTY de las dos tiene ese tamaño', JSON.stringify(t.map(ultimo)));
comprobar(t.length === 2 && t.every(l => l.some(([f, c]) => c === vista.visible[1] - 1)), 'al conectar, cada una recibe el SIGWINCH que la hace repintarse', JSON.stringify(t));

// 3. Cambia el ancho de la ventana: la oculta lo sigue.
await cdp('Emulation.setDeviceMetricsOverride', {width: 1200, height: 900, deviceScaleFactor: 1, mobile: false});
await espera(1000);
const otra = await medir();
comprobar(otra?.visible[1] < vista?.visible[1], 'la que se ve se estrecha con la ventana', JSON.stringify(otra?.visible));
comprobar(JSON.stringify(otra?.oculta) === JSON.stringify(otra?.visible), 'la oculta la sigue', JSON.stringify(otra?.oculta));
comprobar(tamanos().every(l => JSON.stringify(ultimo(l)) === JSON.stringify(otra?.visible)), 'y su PTY también', JSON.stringify(tamanos().map(ultimo)));

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nEl ancho de las consolas pasa');
ws.close();
cerrar(fallos ? 1 : 0);
