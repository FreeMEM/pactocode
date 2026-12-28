// Prueba en Chrome sin ventana la bandeja de avisos (cambio bandeja-avisos): lo que señala un agente no sale en el
// panel de la derecha, sino en «Avisos (N)», agrupado por proyecto; sin sistema va al proyecto de la carpeta de su
// sesión (nunca al que miras) o a «Sin proyecto»; «Leído» no borra; la bandeja sigue tras reiniciar el servidor;
// «Verlo en el mapa» lleva a su proyecto. Las piezas señaladas siguen latiendo en el mapa mientras no esté leído.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal.
// Necesita node 22+ y Chrome o Chromium. Uso: node pactocode/probar-avisos.mjs   (antes: cargo build en app/).
// Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = carpetaTemporal('avisos');
const datos = path.join(tmp, 'datos');
fs.mkdirSync(path.join(datos, 'modelos'), {recursive: true});
// Dos proyectos, uno dentro del otro (como pacto y pactocode), y otro aparte (como Tachyon).
const raiz = path.join(tmp, 'raiz'), dentro = path.join(raiz, 'dentro'), aparte = path.join(tmp, 'aparte');
for (const d of [raiz, dentro, path.join(dentro, 'app'), aparte]) fs.mkdirSync(d, {recursive: true});
const modelo = (id, nombre, ruta) => fs.writeFileSync(path.join(datos, 'modelos', id + '.json'), JSON.stringify({
  version: 1, sistema: {id, nombre, que: 'Proyecto de prueba.', fuente: {ruta}},
  capas: [{id: 'c', nombre: 'Todo'}], piezas: [{id: 'p', nombre: 'Pieza de ' + nombre, tipo: 'modulo', capa: 'c', que: 'Algo.'}],
  conexiones: [], datos: [], promesas: [], roles: [], recorridos: [], cambios: [], hallazgos: [], alertas: [], tareas: [], mediciones: [],
}));
modelo('raiz', 'Raíz', raiz); modelo('dentro', 'Dentro', dentro); modelo('aparte', 'Aparte', aparte);

const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const arrancar = () => spawn(EXE, ['--servidor'], {env: {...process.env, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR}, stdio: 'ignore'});
let srv = arrancar();
const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  setTimeout(() => { fs.rmSync(tmp, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500);
};
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });
alCortar(cerrar);
const listo = async () => { for (let i = 0; i < 80; i++) { try { await fetch(U + '/api/terminales'); return; } catch { await espera(100); } } };
await listo();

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
const cdp = (method, params = {}) => new Promise(r => { const id = ++n; pend[id] = r; ws.send(JSON.stringify({id, method, params})); });
ws.onmessage = m => {
  const v = JSON.parse(m.data);
  if (v.method === 'Runtime.exceptionThrown') errores.push(v.params.exceptionDetails.exception?.description || v.params.exceptionDetails.text);
  pend[v.id]?.(v);
};
const ev = async e => (await cdp('Runtime.evaluate', {expression: e, returnByValue: true, awaitPromise: true})).result?.result?.value;
async function hasta(expr, ms = 10000, cada = 150) {
  const t0 = Date.now();
  while (Date.now() - t0 < ms) { const v = await ev(expr); if (v) return Date.now() - t0 || 1; await espera(cada); }
  return null;
}
let fallos = 0;
const comprobar = (bien, que, detalle = '') => { fallos += !bien; console.log((bien ? 'ok     ' : 'FALLA  ') + que + (detalle ? ` (${detalle})` : '')); };
const senalar = cuerpo => fetch(U + '/api/foco', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: JSON.stringify(cuerpo)}).then(r => r.json());
await cdp('Runtime.enable'); await cdp('Page.enable');

const PANEL = `document.getElementById('panel').textContent`;
const CUENTA = `(document.getElementById('btn-avisos')?.textContent || '')`;
const BANDEJA = `(document.getElementById('dlg-avisos')?.textContent || '')`;
await cdp('Page.navigate', {url: U + '/#aparte'});
comprobar(!!await hasta(`typeof S !== 'undefined' && S.vivo && S.sis === 'aparte' && !!document.querySelector('#mapa .pz')`, 15000), 'la página abre Aparte en vivo');

// 1. Un agente de Dentro señala sin decir sistema mientras miras Aparte: va a Dentro, el más concreto, no a Aparte.
const a = await senalar({texto: 'Mensaje de Dentro', carpeta: path.join(dentro, 'app')});
comprobar(a.sis === 'dentro', 'sin sistema, va al proyecto más concreto de la carpeta de la sesión', a.sis);
await hasta(`${CUENTA}.includes('1')`);
comprobar(!(await ev(PANEL)).includes('Mensaje de Dentro'), 'no sale en el panel del proyecto que miras');
comprobar((await ev(CUENTA)).includes('1'), 'el botón Avisos cuenta 1 sin leer', await ev(CUENTA));

// 2. Uno de Aparte, con piezas: tampoco va al panel, pero la pieza late en el mapa.
await senalar({texto: 'Mensaje de Aparte', sis: 'aparte', piezas: ['p']});
await hasta(`${CUENTA}.includes('2')`);
comprobar(!(await ev(PANEL)).includes('Mensaje de Aparte') && !(await ev(PANEL)).includes('te señala'), 'el panel no lleva mensajes de agentes, ni del propio proyecto');
comprobar(!!await hasta(`!!document.querySelector('#mapa .pz.claude')`), 'la pieza señalada late en el mapa');

// 3. Desde una carpeta que no es de ningún proyecto: «Sin proyecto».
const c = await senalar({texto: 'Mensaje suelto', carpeta: '/'});
comprobar(c.sis === '', 'fuera de todo proyecto queda sin proyecto', JSON.stringify(c.sis));
await hasta(`${CUENTA}.includes('3')`);

// 4. La bandeja, agrupada por proyecto.
await ev(`document.getElementById('btn-avisos').click()`);
comprobar(!!await hasta(`document.getElementById('dlg-avisos')?.open`), 'el botón abre la bandeja');
const grupos = await ev(`[...document.querySelectorAll('#dlg-avisos [data-grupo]')].map(g => g.dataset.grupo + ':' + g.textContent)`);
const grupo = id => (grupos || []).find(g => g.startsWith(id + ':')) || '';
comprobar(grupo('dentro').includes('Mensaje de Dentro') && grupo('dentro').includes('Dentro'), 'el de Dentro, en el grupo de Dentro', grupo('dentro').slice(0, 120));
comprobar(grupo('aparte').includes('Mensaje de Aparte'), 'el de Aparte, en el grupo de Aparte');
comprobar(grupo('').includes('Sin proyecto') && grupo('').includes('Mensaje suelto'), 'el suelto, en «Sin proyecto»');
comprobar(grupo('dentro').includes('app'), 'se ve desde qué carpeta lo dijo la sesión');

// 5. «Leído» no borra.
await ev(`document.querySelector('#dlg-avisos [data-senal-leido="${a.id}"]').click()`);
comprobar(!!await hasta(`${CUENTA}.includes('2')`), 'marcar leído baja la cuenta', await ev(CUENTA));
comprobar((await ev(BANDEJA)).includes('Mensaje de Dentro'), 'y el aviso sigue en la bandeja');
comprobar(!!await ev(`document.querySelector('#dlg-avisos [data-senal="${a.id}"]')?.classList.contains('leido')`), 'marcado como leído');

// 6. Tras reiniciar el servidor, la bandeja sigue igual.
srv.kill(); await espera(500); srv = arrancar(); await listo();
await cdp('Page.reload');
comprobar(!!await hasta(`typeof S !== 'undefined' && S.vivo && ${CUENTA}.includes('2')`, 15000), 'tras reiniciar, la cuenta sigue en 2', await ev(CUENTA));
await ev(`document.getElementById('btn-avisos').click()`);
await hasta(`document.getElementById('dlg-avisos')?.open`);
comprobar((await ev(BANDEJA)).includes('Mensaje de Dentro') && (await ev(BANDEJA)).includes('Mensaje suelto'), 'tras reiniciar, la bandeja sigue con todo');

// 7. «Verlo en el mapa» lleva a su proyecto y cierra la bandeja.
await ev(`document.querySelector('#dlg-avisos [data-senal-ver="${a.id}"]').click()`);
comprobar(!!await hasta(`S.sis === 'dentro' && !S.inicio && !document.getElementById('dlg-avisos').open`), '«Verlo en el mapa» lleva a Dentro', await ev(`S.sis`));

// 8. «Marcar todo leído» de un grupo.
await ev(`document.getElementById('btn-avisos').click()`);
await hasta(`document.getElementById('dlg-avisos')?.open`);
await ev(`document.querySelector('#dlg-avisos [data-senal-leido-sis="aparte"]').click()`);
comprobar(!!await hasta(`${CUENTA}.includes('1')`), '«Marcar todo leído» del grupo baja la cuenta', await ev(CUENTA));

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nLa bandeja de avisos pasa');
ws.close();
cerrar(fallos ? 1 : 0);
