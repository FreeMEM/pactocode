// Prueba en Chrome sin ventana las pestañas de las consolas: se llaman como su sesión (no "Claude 4") y, si hay varias
// con el mismo nombre, llevan un número; arrastradas cambian de sitio o de proyecto, también con el teclado, y siguen
// así al reiniciar PactoCode y al apagar la máquina, sin cortar lo que corre dentro.
// Arranca su propio PactoCode en un puerto libre, con datos temporales y un Claude Code de mentira. Al acabar, lo cierra.
// Uso: node pactocode/probar-pestanas.mjs [captura.png]   (antes: cargo build en app/). Sale con 0, 1 (falla) o 2 (no puede).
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

const tmp = carpetaTemporal('pestanas');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), sesiones = path.join(tmp, '.claude/sessions');
for (const d of [bin, sesiones, path.join(datos, 'modelos')]) fs.mkdirSync(d, {recursive: true});
for (const id of ['uno', 'dos', 'tres']) {
  fs.mkdirSync(path.join(tmp, id));
  fs.writeFileSync(path.join(datos, 'modelos', id + '.json'), JSON.stringify({
    sistema: {id, nombre: 'Proyecto ' + id, descripcion: 'De prueba', fuente: {ruta: path.join(tmp, id)}},
    capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
    conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
  }));
}
// Un Claude Code de mentira: deja su ficha de sesión, como el de verdad, con el nombre que le dan al abrirlo.
fs.writeFileSync(path.join(bin, 'claude'), `#!${process.execPath}
const a = process.argv.slice(2);
require('fs').writeFileSync(${JSON.stringify(sesiones)} + '/' + process.pid + '.json', JSON.stringify({pid: process.pid, sessionId: 's-' + process.pid, name: a[a.indexOf('-n') + 1], status: 'idle', cwd: process.cwd()}));
console.log('claude de prueba ' + process.pid); setInterval(() => {}, 1e6);
`, {mode: 0o755});

const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
// HOME es la carpeta temporal: PactoCode solo abre consolas dentro de la carpeta personal.
const entorno = {...process.env, HOME: tmp, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: bin};   // sin su código al lado, Inicio abre en la carpeta personal (aquí, la temporal)
let srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});
const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  // El proceso de las consolas sigue vivo a propósito cuando se cierra PactoCode: aquí se para el de esta prueba y ninguno más.
  if (process.platform === 'linux') for (const p of fs.readdirSync('/proc').filter(x => /^\d+$/.test(x))) {
    try { if (fs.readFileSync(`/proc/${p}/environ`, 'utf8').split('\0').includes('PACTOCODE_DATOS=' + datos)) process.kill(+p); } catch {}
  }
  setTimeout(() => { fs.rmSync(tmp, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500);
};
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });
alCortar(cerrar);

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

const api = async (r, c) => (await fetch(U + r, c && {method: 'POST', headers: {'Content-Type': 'application/json', Origin: U}, body: JSON.stringify(c)})).json();
const arriba = async () => { for (let i = 0; i < 80; i++) { try { await fetch(U + '/api/terminales'); return; } catch { await espera(100); } } };
const renombrar = (pid, name) => { const f = path.join(sesiones, pid + '.json'); fs.writeFileSync(f, JSON.stringify({...JSON.parse(fs.readFileSync(f)), name})); };
// Lo que se lee en la fila de pestañas, de izquierda a derecha.
const FILA = `[...document.querySelectorAll('#cons-tabs [data-cons]')].map(x => x.firstChild.textContent.trim() + (x.querySelector('.calc') ? ' ' + x.querySelector('.calc').textContent.trim() : '')).join(', ')`;
const centro = async (sel, dx = 0) => ev(`(() => { const r = document.querySelector(${JSON.stringify(sel)})?.getBoundingClientRect(); return r && [r.left + r.width / 2 + ${dx} * r.width, r.top + r.height / 2]; })()`);
const raton = (type, [x, y], mas = {}) => cdp('Input.dispatchMouseEvent', {type, x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: 1, ...mas});
// Arrastra una pestaña hasta otro sitio, pasando por el medio; con `antesDeSoltar` se mira o se hace algo con ella en el aire.
async function arrastra(id, hasta, dx = 0, antesDeSoltar) {
  const a = await centro(`#cons-tabs [data-cons="${id}"]`, -0.25);
  await raton('mousePressed', a); await raton('mouseMoved', [a[0] + 12, a[1] + 3]);
  const b = await centro(hasta, dx); if (!b) { await raton('mouseReleased', a); return false; }
  await raton('mouseMoved', [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]); await raton('mouseMoved', b);
  const r = antesDeSoltar ? await antesDeSoltar() : true;
  await raton('mouseReleased', b); return r;
}
const tecla = (key, shift) => cdp('Input.dispatchKeyEvent', {type: 'keyDown', key, code: key, windowsVirtualKeyCode: {Enter: 13, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Escape: 27}[key], modifiers: shift ? 8 : 0});

await arriba();
const ids = [], pids = {};
for (const sis of ['', '', '', 'uno']) { const r = await api('/api/terminal/abrir', {sis, que: 'claude'}); if (r.error) throw new Error(r.error); ids.push(r.id); }
for (let i = 0; i < 50 && fs.readdirSync(sesiones).length < 4; i++) await espera(100);
for (const t of await api('/api/terminales')) pids[t.id] = t.pid;
const [A, B, C, D] = ids;
renombrar(pids[A], 'chipnotik');

await cdp('Emulation.setDeviceMetricsOverride', {width: 1500, height: 950, deviceScaleFactor: 1, mobile: false});
await cdp('Page.navigate', {url: U + '/#inicio'});
await hasta(`document.getElementById('btn-cons') && !document.getElementById('btn-cons').hidden`, 15000);
await ev(`if (document.getElementById('cons').hidden) document.getElementById('btn-cons').click()`);

// 1. Los nombres.
comprobar(await hasta(`${FILA} === 'chipnotik, PactoCode 2, PactoCode 3'`, 8000), 'las pestañas se llaman como su sesión, y las repetidas llevan número', await ev(FILA));
renombrar(pids[C], 'telegram');
comprobar(await hasta(`${FILA} === 'chipnotik, PactoCode, telegram'`, 8000), 'al cambiar el nombre de una sesión cambia su pestaña, y la que ya no se repite pierde el número', await ev(FILA));

// 2. Cambiar de sitio.
comprobar(await arrastra(C, `#cons-tabs [data-cons="${A}"]`, -0.3, () => ev(`!!document.querySelector('#cons-aire') && document.querySelector('#cons-tabs [data-cons="${A}"]').classList.contains('cae-antes')`)), 'al arrastrar se ve la pestaña en el aire y dónde caería');
comprobar(await hasta(`${FILA} === 'telegram, chipnotik, PactoCode'`, 4000), 'soltarla delante de otra la coloca ahí', await ev(FILA));
await arrastra(C, `#cons-tabs [data-cons="${B}"]`, 0.3);
comprobar(await hasta(`${FILA} === 'chipnotik, PactoCode, telegram'`, 4000), 'y detrás de la última, al final', await ev(FILA));
await arrastra(C, `#cons-tabs [data-cons="${A}"]`, -0.3, async () => { await tecla('Escape'); return true; });
await espera(400);
comprobar(await ev(`${FILA} === 'chipnotik, PactoCode, telegram' && !document.querySelector('#cons-aire')`), 'con Escape no se mueve nada', await ev(FILA));
// Un cambio de las consolas mientras se arrastra no deja la pestaña por el camino.
await arrastra(C, `#cons-tabs [data-cons="${A}"]`, -0.3, async () => { renombrar(pids[C], 'vigia'); await espera(2600); return true; });
comprobar(await hasta(`${FILA} === 'vigia, chipnotik, PactoCode'`, 4000), 'si algo cambia mientras se arrastra, llega igual', await ev(FILA));
await ev(`document.querySelector('#cons-tabs [data-cons="${A}"]').click()`);
comprobar(await ev(`document.querySelector('#cons-tabs [aria-selected=true]').dataset.cons === '${A}'`), 'un clic sigue eligiendo la pestaña');

// 3. Cambiar de proyecto.
const vista = async () => { if (process.argv[2]) fs.writeFileSync(process.argv[2], Buffer.from((await cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
  return ev(`document.querySelector('[data-cons-grupo="uno"]').classList.contains('cae-aqui') && !!document.querySelector('[data-cons-grupo="tres"].otro')`); };
comprobar(await arrastra(A, '[data-cons-grupo="uno"]', 0, vista), 'sobre un proyecto de la columna, se marca; y salen también los que no tienen consolas');
comprobar(await hasta(`${FILA} === 'vigia, PactoCode' && !document.querySelector('[data-cons-grupo="tres"]')`, 4000), 'soltada en otro proyecto, sale de este', await ev(FILA));
let l = await api('/api/terminales');
comprobar(l.find(t => t.id === A)?.sis === 'uno' && l.find(t => t.id === A).pid === pids[A] && l.find(t => t.id === A).cwd === fs.realpathSync(tmp), 'es la misma consola, en su carpeta y sin cortarse');
await ev(`document.querySelector('[data-cons-grupo="uno"]').click()`);
comprobar(await hasta(`${FILA} === 'Proyecto uno, chipnotik' && document.querySelector('#cons-tabs [aria-selected=true]').dataset.cons === '${A}'`, 4000), 'y está en el otro, elegida', await ev(FILA));
comprobar((await api('/api/terminal/mover', {id: A, sis: 'no-existe'})).error && (await api('/api/terminal/mover', {id: 999, antes: null})).error && (await api('/api/terminales')).find(t => t.id === A).sis === 'uno', 'un proyecto o una consola que no existen no cambian nada');

// 4. Con el teclado.
await ev(`document.querySelector('#cons-tabs [data-cons="${A}"]').focus()`); await tecla('ArrowLeft', true);
comprobar(await hasta(`${FILA} === 'chipnotik, Proyecto uno'`, 4000), 'Mayús+← la mueve a la izquierda', await ev(FILA));
await hasta(`document.activeElement?.dataset.cons === '${A}'`, 3000); await tecla('ArrowUp', true);
renombrar(pids[A], 'chipnotik2'); await hasta(`/chipnotik2/.test(${FILA})`, 5000); await espera(300);
comprobar(await ev(`document.activeElement?.dataset.cons === '${A}'`), 'al repintarse, la pestaña conserva el foco'); renombrar(pids[A], 'chipnotik');
comprobar(await hasta(`${FILA} === 'vigia, PactoCode, chipnotik' || ${FILA} === 'chipnotik, vigia, PactoCode'`, 4000), 'Mayús+↑ la lleva al proyecto de arriba', await ev(FILA));

await tecla('Enter');
comprobar(await hasta(`document.activeElement?.closest('[data-term]')?.dataset.term === '${A}'`, 3000), 'Intro la elige y deja escribir en ella');
await ev(`document.querySelector('#cons-tabs [data-cons="${C}"]').blur()`);
{ const a = await centro(`#cons-tabs [data-cons="${C}"]`, -0.25); await raton('mousePressed', a); await raton('mouseReleased', a); }
comprobar(await hasta(`document.activeElement?.closest('[data-term]')?.dataset.term === '${C}'`, 3000), 'y con un clic también se puede escribir enseguida');

// 5. Al reiniciar PactoCode (las consolas siguen vivas) y al apagar la máquina (se reabren).
await api('/api/terminal/mover', {id: A, sis: 'dos', antes: null}); await api('/api/terminal/mover', {id: B, antes: C});
const resumen = l => l.map(t => `${t.nombre}@${t.sis}`).join(', '), antes = resumen(await api('/api/terminales'));
srv.kill('SIGKILL'); await espera(300); srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'}); await arriba(); await espera(2500);
comprobar(resumen(await api('/api/terminales')) === antes && /chipnotik@dos/.test(antes), 'al reiniciar PactoCode siguen donde estaban', resumen(await api('/api/terminales')));
await espera(2500); srv.kill('SIGKILL');
for (const p of fs.readdirSync('/proc').filter(x => /^\d+$/.test(x))) { try { if (+p !== process.pid && fs.readFileSync(`/proc/${p}/environ`, 'utf8').split('\0').includes('PACTOCODE_DATOS=' + datos)) process.kill(+p, 'SIGKILL'); } catch {} }
await espera(500); srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'}); await arriba();
let r = ''; for (let i = 0; i < 60 && r !== antes; i++) { await espera(200); r = resumen(await api('/api/terminales')); }
comprobar(r === antes, 'tras apagar la máquina se reabren en su orden y en su proyecto', r);

comprobar(!errores.length, 'sin errores en la página', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} fallos` : '\ntodo bien');
cerrar(fallos ? 1 : 0);
