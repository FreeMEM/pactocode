// Prueba en Chrome sin ventana la nota de los problemas de Auditar: se escribe al marcar uno (o sola, con "Guardar la
// nota"), se ve en su tarjeta y en los cerrados, y marcar uno de dos avisos con la misma frase marca ese y no el otro.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal.
// Uso: node pactocode/probar-notas.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = carpetaTemporal('notas');
const datos = path.join(tmp, 'datos');
fs.mkdirSync(path.join(datos, 'modelos'), {recursive: true});
// Dos avisos automáticos con la misma frase en piezas distintas, como da el análisis de consultas en bucles.
const FRASE = '4 consultas a la base de datos dentro de bucles (2 ficheros): cada vuelta es un viaje a la base de datos.';
const aviso = p => ({frase: FRASE, gravedad: 'baja', tipo: 'rendimiento', piezas: [p], auto: true, origen: 'analisis',
  codigo: [{ruta: p + '/a.py', linea: 3}], arreglo: 'Traer todo de una vez antes del bucle.'});
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba'},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: ['iot', 'informes'].map(id => ({id, nombre: id, capa: 'c', tipo: 'modulo', que: 'Hace algo'})),
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], cambios: [], hallazgos: [aviso('iot'), aviso('informes')],
}, null, 1));
const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
const srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});
const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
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
const modelo = () => JSON.parse(fs.readFileSync(path.join(datos, 'modelos', 'prueba.json'), 'utf8'));

// 1. El servidor no elige al azar entre dos avisos con la misma frase: hace falta su posición (o su id).
let r = await api('/api/hallazgo', {sis: 'prueba', frase: FRASE, estado: 'aceptado'});
comprobar(r.status === 400 && modelo().hallazgos.every(h => !h.estado), 'con la frase sola y dos iguales, no marca ninguno', `${r.status} ${r.error || ''}`);
r = await api('/api/hallazgo', {sis: 'prueba', frase: FRASE, i: 1, estado: 'aceptado', nota: 'Informes: pocas filas.'});
let h = modelo().hallazgos;
comprobar(r.ok && h[1].estado === 'aceptado' && h[1].nota === 'Informes: pocas filas.' && !h[0].estado && !h[0].nota, 'con su posición marca el segundo y solo ese', JSON.stringify(h.map(x => [x.estado, x.nota])));
r = await api('/api/hallazgo', {sis: 'prueba', frase: FRASE, i: 0, estado: 'cerrado'});
comprobar(r.status === 400, 'un estado que no existe no vale', String(r.status));

// 2. En Auditar: escribir la nota no cierra la tarjeta, "Guardar la nota" la guarda sin cambiar el estado.
await cdp('Page.navigate', {url: U + '/#prueba/auditar/m'});
await hasta(`!!document.querySelector('[data-hall-det="0"]')`, 15000);
await ev(`document.querySelector('[data-hall-det="0"]').click()`);
await hasta(`!!document.querySelector('[data-nota-hall="0"]')`, 5000);
await ev(`(() => { const t = document.querySelector('[data-nota-hall="0"]'); t.click(); t.value = 'IoT: datos de demostración.'; t.dispatchEvent(new Event('input', {bubbles: true})); })()`);
comprobar(!!await ev(`!!document.querySelector('[data-nota-hall="0"]')`), 'pulsar en la nota no cierra la tarjeta');
await ev(`document.querySelector('[data-hest=""][data-id="0"]').click()`);
await hasta(`(() => { try { return MOD.prueba.hallazgos[0].nota; } catch {} })()`, 5000);
h = modelo().hallazgos;
comprobar(h[0].nota === 'IoT: datos de demostración.' && !h[0].estado, 'Guardar la nota la guarda y deja el problema abierto', JSON.stringify(h[0]));
comprobar(!!await hasta(`[...document.querySelectorAll('.hall')].some(c => c.textContent.includes('Nota: IoT: datos de demostración.'))`, 5000), 'la tarjeta enseña la nota');

// 3. "Lo acepto así" con la nota ya escrita: queda aceptado y la nota sale en los cerrados.
await hasta(`!!document.querySelector('[data-hest="aceptado"][data-id="0"]')`, 5000) || await ev(`document.querySelector('[data-hall-det="0"]').click()`);
await hasta(`!!document.querySelector('[data-hest="aceptado"][data-id="0"]')`, 5000);
await ev(`document.querySelector('[data-hest="aceptado"][data-id="0"]').click()`);
await hasta(`MOD.prueba?.hallazgos[0].estado === 'aceptado'`, 5000);
h = modelo().hallazgos;
comprobar(h[0].estado === 'aceptado' && h[0].nota === 'IoT: datos de demostración.', 'aceptado sin perder la nota', JSON.stringify(h[0]));
const cerrados = await hasta(`(() => { const d = [...document.querySelectorAll('details.tarjeta')].find(x => x.textContent.includes('aceptado')); return d?.textContent; })()`, 5000);
comprobar(!!cerrados && cerrados.includes('IoT: datos de demostración.') && cerrados.includes('Informes: pocas filas.'), 'los cerrados enseñan la nota de cada uno', (cerrados || '').slice(0, 200));

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nNotas pasa');
ws.close();
cerrar(fallos ? 1 : 0);
