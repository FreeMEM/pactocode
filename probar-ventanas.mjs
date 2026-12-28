// Prueba en Chrome sin ventana las ventanas (diseño 2026-12-19-ventanas): «⧉ Sacar» lleva la franja (agente,
// consolas, peticiones) a otra ventana y deja una tira en la principal; la consola sigue viva y conectada solo en la
// suelta; «Devolver», cerrar la suelta o que deje de latir la devuelven abajo; la columna de proyectos de la suelta
// mueve la principal; «Nueva ventana» abre otra PactoCode; recargar la principal no abre una segunda suelta.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal.
// Necesita node 22+ y Chrome o Chromium. Uso: node pactocode/probar-ventanas.mjs   (antes: cargo build en app/).
// Sale con 0 si pasa, 1 si falla, 2 si no puede.
import {spawn, execFileSync} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import net from 'node:net';
import {alCortar, carpetaTemporal} from './probar-temporal.mjs';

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

const tmp = carpetaTemporal('ventanas');
const datos = path.join(tmp, 'datos'), proy = path.join(tmp, 'proy');
// Las consolas solo se abren dentro de la carpeta personal: el proyecto que lleva una va junto al programa, no en /tmp.
const enCasa = fs.mkdtempSync(path.join(DIR, 'app/target/prueba-ventanas-'));
fs.mkdirSync(path.join(datos, 'modelos'), {recursive: true}); fs.mkdirSync(proy);
fs.writeFileSync(path.join(datos, 'modelos', 'uno.json'), JSON.stringify({
  version: 1, sistema: {id: 'uno', nombre: 'Uno', que: 'Proyecto de prueba.', fuente: {ruta: proy}},
  capas: [{id: 'c', nombre: 'Todo'}], piezas: [{id: 'p', nombre: 'Pieza', tipo: 'modulo', capa: 'c', que: 'Algo.'}],
  conexiones: [], datos: [], promesas: [], roles: [], recorridos: [], cambios: [], hallazgos: [{tipo: 'seguridad', gravedad: 'alta', piezas: ['p'], estado: 'abierto', verificado: true, frase: 'Hay un secreto escrito en uno/docker/chirpstack/configuration/chirpstack/region_con_un_nombre_larguisimo_y_sin_espacios.toml (una clave).'}], alertas: [], tareas: [], mediciones: [],
}));

const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const srv = spawn(EXE, ['--servidor'], {env: {...process.env, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR}, stdio: 'ignore'});
const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', '--window-size=1600,1000', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  // Las consolas viven en su propio proceso (pactocode --consolas): se paran los procesos con la carpeta de datos de la prueba.
  for (const p of fs.readdirSync('/proc').filter(p => /^\d+$/.test(p))) {
    try { if (+p !== process.pid && fs.readFileSync(`/proc/${p}/environ`, 'latin1').split('\0').includes('PACTOCODE_DATOS=' + datos)) process.kill(+p, 'SIGKILL'); } catch {}
  }
  setTimeout(() => { for (const d of [tmp, enCasa]) fs.rmSync(d, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500);
};
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });
alCortar(cerrar);
for (let i = 0; i < 80; i++) { try { await fetch(U + '/api/terminales'); break; } catch { await espera(100); } }

let puerto;
for (let i = 0; i < 100 && !puerto; i++) { await espera(100); try { puerto = fs.readFileSync(path.join(perfil, 'DevToolsActivePort'), 'utf8').split('\n')[0]; } catch {} }
if (!puerto) { console.log('sin probar: Chrome no arrancó'); cerrar(2); await espera(1e9); }
const D = `http://127.0.0.1:${puerto}`;
const paginas = async () => (await (await fetch(`${D}/json/list`)).json()).filter(p => p.type === 'page');
const errores = [];
async function abrir(p) {
  const ws = new WebSocket(p.webSocketDebuggerUrl); await new Promise(r => ws.onopen = r);
  let n = 0; const pend = {};
  ws.onmessage = m => { const v = JSON.parse(m.data);
    if (v.method === 'Runtime.exceptionThrown') errores.push(v.params.exceptionDetails.exception?.description || v.params.exceptionDetails.text);
    pend[v.id]?.(v); };
  const cdp = (method, params = {}) => new Promise(r => { const id = ++n; pend[id] = r; ws.send(JSON.stringify({id, method, params})); });
  await cdp('Runtime.enable'); await cdp('Page.enable');
  const ev = async e => (await cdp('Runtime.evaluate', {expression: e, returnByValue: true, awaitPromise: true, userGesture: true})).result?.result?.value;
  const hasta = async (expr, ms = 10000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { if (await ev(expr)) return true; await espera(150); } return false; };
  return {ws, cdp, ev, hasta, id: p.id};
}
let pagina;
for (let i = 0; i < 50 && !pagina; i++) { try { pagina = (await paginas())[0]; } catch {} if (!pagina) await espera(100); }
const P = await abrir(pagina);
let fallos = 0;
const comprobar = (bien, que, detalle = '') => { fallos += !bien; console.log((bien ? 'ok     ' : 'FALLA  ') + que + (detalle ? ` (${detalle})` : '')); };
const cerrarPag = async id => { await fetch(`${D}/json/close/${id}`); for (let i = 0; i < 60 && (await paginas()).some(p => p.id === id); i++) await espera(100); };
const buscarSuelta = async (ms = 8000) => { const t0 = Date.now(); while (Date.now() - t0 < ms) { const s = (await paginas()).find(p => p.url.includes('vista=franja')); if (s) return s; await espera(150); } return null; };
const TIRA = `!!document.getElementById('franja-tira') && !document.getElementById('franja-tira').hidden`;
const FRANJA_AQUI = `!document.getElementById('franja').hidden && !document.body.classList.contains('franja-fuera')`;

await P.cdp('Page.navigate', {url: U + '/#inicio'});
comprobar(await P.hasta(`typeof S !== 'undefined' && S.vivo && !document.getElementById('btn-cons').hidden`, 15000), 'la principal abre en vivo');

// En Inicio, una ruta larga sin espacios se parte: ni se sale de su fila ni se mete bajo el botón.
comprobar(await P.hasta(`[...document.querySelectorAll('.ini-i>span')].some(e => e.textContent.includes('larguisimo'))`), 'el problema de la ruta larga sale en Inicio');
comprobar(await P.ev(`[...document.querySelectorAll('.ini-i')].every(li => [...li.children].every(e => e.scrollWidth <= e.clientWidth + 1 || getComputedStyle(e).display === 'inline') && li.scrollWidth <= li.clientWidth + 1)`), 'en Inicio el texto no se sale de su fila');
if (process.env.CAPTURA) fs.writeFileSync(process.env.CAPTURA, Buffer.from((await P.cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));

// Una shell en las consolas de la principal.
await P.ev(`document.getElementById('btn-cons').click()`);
await P.hasta(`!!document.querySelector('[data-cons-nueva="shell"]')`);
await P.ev(`document.querySelector('[data-cons-nueva="shell"]').click()`);
comprobar(await P.hasta(`Object.keys(TERMS).length === 1`), 'la shell se abre en la principal');
const idCons = await P.ev(`Number(Object.keys(TERMS)[0])`);

// A cualquier ancho, el texto de los botones cabe en su botón, y el botón en la ventana y sin pisar a otro.
const MAL = `(() => { const bs = [...document.querySelectorAll('.top .b, .franja-fila .b, .cons-acc .b')].filter(b => b.getClientRects().length && getComputedStyle(b).visibility !== 'hidden');
  const mal = []; const cajas = bs.map(b => b.getBoundingClientRect());
  bs.forEach((b, i) => { const c = cajas[i], g = document.createRange(); g.selectNodeContents(b); const t = g.getBoundingClientRect(), n = b.textContent.trim();
    if (t.left < c.left - 1 || t.right > c.right + 1 || t.top < c.top - 1 || t.bottom > c.bottom + 1) mal.push(n + ': texto fuera');
    if (c.left < -1 || c.right > innerWidth + 1) mal.push(n + ': fuera de la ventana');
    cajas.forEach((d, j) => { if (j > i && c.left < d.right - 1 && d.left < c.right - 1 && c.top < d.bottom - 1 && d.top < c.bottom - 1) mal.push(n + ' pisa ' + bs[j].textContent.trim()); }); });
  return bs.length ? mal.join('; ') : 'sin botones'; })()`;
for (const ancho of [360, 480, 601, 700, 780, 900, 1024, 1200, 1600]) {
  await P.cdp('Emulation.setDeviceMetricsOverride', {width: ancho, height: 900, deviceScaleFactor: 1, mobile: false}); await espera(250);
  const mal = await P.ev(MAL);
  comprobar(mal === '', `a ${ancho} px los botones caben`, mal);
  if (process.env.CAPTURAS) fs.writeFileSync(`${process.env.CAPTURAS}/ancho-${ancho}.png`, Buffer.from((await P.cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
}
await P.cdp('Emulation.clearDeviceMetricsOverride');

// 1. Sacar.
await P.ev(`document.getElementById('btn-sacar').click()`);
let s = await buscarSuelta();
comprobar(!!s, '«⧉ Sacar» abre la ventana suelta');
let Sx = s && await abrir(s);
// Chrome sin ventana no siempre hace caso del tamaño que pide la página: se le pone el que tiene de verdad al sacarla.
if (Sx) await Sx.cdp('Emulation.setDeviceMetricsOverride', {width: 1400, height: 760, deviceScaleFactor: 1, mobile: false});
comprobar(await P.hasta(TIRA), 'la principal enseña la tira');
comprobar((await P.ev(`document.getElementById('franja-tira')?.textContent || ''`)).includes('otra ventana'), 'la tira dice dónde está');
comprobar(await P.hasta(`Object.keys(TERMS).length === 0`), 'la principal suelta sus consolas');
comprobar(Sx && await Sx.hasta(`document.body.classList.contains('vista-franja') && !document.getElementById('cons').hidden && !!TERMS[${idCons}]`, 15000), 'la suelta enseña las consolas, con la shell conectada');
comprobar(Sx && await Sx.hasta(`!!document.querySelector('#cons-area .xterm') && document.getElementById('cons-area').getBoundingClientRect().height > 300`), 'en la suelta las consolas son altas');
const SOLO = (si, no) => `!document.getElementById('${si}').hidden && document.getElementById('${no}').hidden && document.getElementById('btn-${si}').getAttribute('aria-expanded') === 'true' && document.getElementById('btn-${no}').getAttribute('aria-expanded') === 'false'`;
const clic = id => Sx.ev(`document.getElementById('${id}').click()`);
await clic('btn-cons');
comprobar(await Sx.ev(SOLO('cons', 'pets')), 'en la suelta, «Consolas» no la deja vacía');
await clic('btn-pets');
comprobar(await Sx.ev(SOLO('pets', 'cons')), '«Peticiones» ocupa el sitio de las consolas');
comprobar(await Sx.ev(`(() => { const r = document.getElementById('txt-pet').getBoundingClientRect(); return r.height > 0 && r.top >= 0 && r.bottom <= innerHeight && document.getElementById('franja').scrollTop === 0; })()`), 'el cuadro para pedir se ve entero');
await clic('btn-pets');
comprobar(await Sx.ev(SOLO('cons', 'pets')), 'otro clic en «Peticiones» vuelve a las consolas');
await clic('btn-pets'); await clic('btn-cons');
comprobar(await Sx.ev(SOLO('cons', 'pets')), '«Consolas» cierra las peticiones');
comprobar(await Sx.hasta(`document.querySelector('#cons-area .xterm')?.getBoundingClientRect().height > 300`), 'y la consola recupera su tamaño');
const viva = async () => (await (await fetch(U + '/api/terminales')).json()).some(t => t.id === idCons && t.viva);
comprobar(await viva(), 'la shell sigue viva');

// 2. Cambiar de proyecto en la principal mueve la suelta; y la columna de la suelta mueve la principal.
await P.ev(`location.hash = '#uno'`);
comprobar(await Sx.hasta(`S.sis === 'uno' && !S.inicio && !!document.querySelector('[data-cons-grupo="uno"]')`), 'ir a Uno en la principal lleva allí la suelta');
await Sx.ev(`document.querySelector('[data-cons-grupo=""]').click()`);
comprobar(await P.hasta(`S.inicio`), 'un clic en Inicio en la columna de la suelta lleva allí la principal');
await P.ev(`location.hash = '#uno'`); await P.hasta(`S.sis === 'uno' && !S.inicio`);

// A cualquier tamaño, la suelta no se desplaza: las pestañas quedan a la vista y la consola llega hasta abajo. Con muchos
// proyectos en la columna y los botones en varias líneas, también.
await Sx.ev(`(() => { const n = document.getElementById('cons-proys'), b = n.firstElementChild; for (let i = 0; i < 25; i++) { const c = b.cloneNode(true); c.dataset.prueba = 1; n.append(c); } })()`);
const ENCAJA = `(() => { scrollTo(0, 500); document.getElementById('franja').scrollTop = 500; const r = id => document.getElementById(id).getBoundingClientRect(), a = r('cons-area'), t = r('cons-tabs'), f = document.querySelector('.franja-fila').getBoundingClientRect(), mal = [];
  if (scrollY || document.getElementById('franja').scrollTop) mal.push('se desplaza');
  if (t.top < f.bottom - 1) mal.push('las pestañas quedan debajo de la fila de arriba');
  if (a.bottom > innerHeight + 1 || a.bottom < innerHeight - 14) mal.push('la consola acaba en ' + a.bottom + ' de ' + innerHeight);
  if (a.height < 60) mal.push('la consola mide ' + a.height);
  return mal.join('; '); })()`;
for (const [w, h] of [[1920, 1035], [1400, 760], [1000, 700], [700, 700], [600, 480]]) {
  await Sx.cdp('Emulation.setDeviceMetricsOverride', {width: w, height: h, deviceScaleFactor: 1, mobile: false});
  await espera(200);
  const mal = await Sx.ev(ENCAJA);
  comprobar(mal === '', `la suelta encaja a ${w}×${h}`, mal);
  if (process.env.CAPTURA_SUELTA && w === 1000) fs.writeFileSync(process.env.CAPTURA_SUELTA, Buffer.from((await Sx.cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
}
await Sx.cdp('Emulation.clearDeviceMetricsOverride');
await Sx.ev(`document.querySelectorAll('[data-prueba]').forEach(x => x.remove())`);

// 2b. Con las consolas sacadas, abrir un proyecto nuevo lleva allí las dos ventanas, y en la suelta se le abre una consola.
const nuevo = path.join(enCasa, 'recien'); fs.mkdirSync(nuevo); fs.writeFileSync(path.join(nuevo, 'package.json'), '{"name": "recien"}');
await P.ev(`abrirRuta(${JSON.stringify(nuevo)})`);
comprobar(await P.hasta(`S.sis === 'recien' && !S.inicio`), 'abrir un proyecto nuevo lleva allí la principal');
comprobar(await Sx.hasta(`S.sis === 'recien' && consSis() === 'recien' && !!document.querySelector('[data-cons-nueva="shell"]')`), 'y la suelta, lista para abrirle una consola', await Sx.ev(`S.sis + ' / ' + consSis()`));
await Sx.ev(`document.querySelector('[data-cons-nueva="shell"]').click()`);
comprobar(await Sx.hasta(`S.cons.some(t => t.sis === 'recien' && t.viva && TERMS[t.id])`), 'la consola del proyecto nuevo se abre en la suelta', await Sx.ev(`JSON.stringify(S.cons.map(t => [t.id, t.sis, t.viva, t.cwd])) + ' · ' + Object.keys(TERMS) + ' · ' + (document.querySelector('#toast-txt')?.textContent || '')`));
comprobar((await (await fetch(U + '/api/terminales')).json()).some(t => t.sis === 'recien' && t.cwd === fs.realpathSync(nuevo)), 'en la carpeta del proyecto');
await espera(1000);
comprobar(await P.ev(`S.sis === 'recien' && !S.inicio`) && await Sx.ev(`S.sis === 'recien'`), 'y ninguna de las dos ventanas vuelve atrás');
await P.ev(`cambiarSistema('uno')`);
comprobar(await Sx.hasta(`S.sis === 'uno'`), 'cambiar de proyecto sin enlace también lleva la suelta');
await P.ev(`abrirRuta(${JSON.stringify(nuevo)})`);
comprobar(await Sx.hasta(`S.sis === 'recien' && consSis() === 'recien'`), 'abrir otra vez uno ya abierto, también');
await P.ev(`location.hash = '#uno'`); await P.hasta(`S.sis === 'uno' && !S.inicio`); await Sx.hasta(`S.sis === 'uno'`);

// 3. Recargar la principal con la suelta viva no abre otra.
await P.cdp('Page.reload');
await espera(4000);
comprobar((await paginas()).filter(p => p.url.includes('vista=franja')).length === 1, 'recargar la principal no abre otra suelta');
comprobar(await P.hasta(TIRA), 'tras recargar, la principal sigue con la tira');

// 4. Devolver desde la principal.
await P.ev(`document.querySelector('#franja-tira [data-devolver]').click()`);
comprobar(await P.hasta(FRANJA_AQUI), '«Devolver» trae la franja abajo');
let cerrada = false;
for (let i = 0; i < 30 && !cerrada; i++) { cerrada = !(await paginas()).some(p => p.url.includes('vista=franja')); if (!cerrada) await espera(100); }
comprobar(cerrada, '«Devolver» cierra la suelta');
await P.ev(`location.hash = '#inicio'`);
await P.ev(`if (document.getElementById('cons').hidden) document.getElementById('btn-cons').click()`);
comprobar(await P.hasta(`!!TERMS[${idCons}]`), 'la shell se vuelve a conectar en la principal');
comprobar(await viva(), 'y sigue viva');

// 5. Cerrar la suelta la devuelve.
await P.ev(`document.getElementById('btn-sacar').click()`);
s = await buscarSuelta();
await cerrarPag(s.id);
comprobar(await P.hasta(FRANJA_AQUI, 10000), 'al cerrar la suelta, la franja vuelve');

// 6. Si la suelta deja de latir, la principal la recupera.
await P.ev(`document.getElementById('btn-sacar').click()`);
s = await buscarSuelta(); Sx = await abrir(s);
await P.hasta(TIRA);
await Sx.cdp('Page.setWebLifecycleState', {state: 'frozen'});
comprobar(await P.hasta(FRANJA_AQUI, 12000), 'si la suelta se cuelga, la principal recupera la franja');
await cerrarPag(s.id);

// 6b. «↙ Devolver» en la suelta; aunque la ventana no se cerrara, deja de latir y no se vuelve a quedar la franja.
await P.ev(`document.getElementById('btn-sacar').click()`);
s = await buscarSuelta(); Sx = await abrir(s);
await P.hasta(TIRA);
await Sx.ev(`window.close = () => {}; document.getElementById('btn-sacar').click()`);
comprobar(await P.hasta(FRANJA_AQUI), '«↙ Devolver» en la suelta trae la franja abajo');
await espera(5000);
comprobar(await P.ev(FRANJA_AQUI), 'una suelta que no se cierra no vuelve a quedarse la franja');
await cerrarPag(s.id);

// 7. Nueva ventana.
await P.ev(`location.hash = '#uno'`); await P.hasta(`S.sis === 'uno' && !S.inicio`);
const antes = (await paginas()).length;
await P.ev(`document.getElementById('btn-ventana').click()`);
let nueva = null;
for (let i = 0; i < 40 && !nueva; i++) { const l = await paginas(); if (l.length > antes) nueva = l.find(p => p.id !== P.id && p.url.startsWith(U) && !p.url.includes('vista=franja')); await espera(150); }
const hashP = await P.ev(`location.hash`);
comprobar(!!nueva && hashP.startsWith('#uno') && nueva.url.endsWith(hashP), '«Nueva ventana» abre otra PactoCode en el mismo proyecto', `${nueva?.url} frente a ${hashP}`);

// 8. Al arrancar con la franja sacada, si no la dejan abrirse sola, vuelve abajo y el aviso no dice que falte actualizar.
await P.cdp('Page.addScriptToEvaluateOnNewDocument', {source: `localStorage.setItem('pactocode.franja', 'fuera'); window.open = () => null;`});
await P.cdp('Page.reload'); await espera(1000);
comprobar(await P.hasta(`document.body.innerText.includes('no se ha podido abrir sola')`), 'si no se abre sola al arrancar, lo dice');
comprobar(await P.ev(FRANJA_AQUI), 'y la franja vuelve abajo');

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nLas ventanas pasan');
cerrar(fallos ? 1 : 0);
