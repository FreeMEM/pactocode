// Prueba en Chrome sin ventana el tamaño de las consolas: una pestaña oculta no se queda en 80×24 (el tamaño con que
// nace xterm.js) sino en el de su PTY de verdad, la que se ve manda su tamaño a su PTY, y al conectar lo que corre
// dentro recibe dos SIGWINCH para volver a pintarse entero. Sin esto, Claude Code dibuja para un ancho y xterm.js lo
// pinta en otro, y la pantalla se llena de trozos (plantilla.html, aTamReal y repintarCons).
// Arranca su propio PactoCode en un puerto libre, con una carpeta de datos temporal y un codex de mentira que apunta
// cada tamaño que le da el PTY. Necesita node 22+ y Chrome o Chromium.
// Uso: node pactocode/probar-consolas.mjs   (antes: cargo build en app/; PACTOCODE_EXE para usar otro binario).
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

const tmp = carpetaTemporal('consolas');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), tams = path.join(tmp, 'tams');
fs.mkdirSync(datos); fs.mkdirSync(bin); fs.mkdirSync(tams);
// Un codex de mentira: apunta "filas columnas" al arrancar y con cada SIGWINCH, en un fichero por proceso.
fs.writeFileSync(path.join(bin, 'codex'), `#!/bin/bash
f="${tams}/$$"
apunta() { stty size < /dev/tty >> "$f"; }
trap apunta WINCH
apunta
echo "codex de prueba"
echo "antes: ${tmp}/vieja.png"
while :; do if [ -f "${tmp}/decir-$$" ]; then cat "${tmp}/decir-$$"; rm "${tmp}/decir-$$"; fi; if [ -f "${tmp}/decir" ]; then cat "${tmp}/decir"; rm "${tmp}/decir"; fi; sleep 0.1; done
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
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', '--enable-unsafe-swiftshader', '--window-size=1600,1000', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  matar();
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
const antes = tamanos().map(l => l.length);
await cdp('Page.reload');
await hasta(`document.getElementById('btn-cons') && !document.getElementById('btn-cons').hidden`, 15000);
await ev(`document.getElementById('btn-cons').click()`);
await hasta(`document.querySelectorAll('[data-term]').length === 2`, 10000);
await espera(1500);
// El tamaño de cada xterm, [filas, columnas], y su id: la que se ve y la oculta.
const medir = () => ev(`(() => { const [v, o] = [...document.querySelectorAll('[data-term]')].sort((a, b) => a.hidden - b.hidden).map(e => ({id: e.dataset.term, t: TERMS[e.dataset.term].term})); return {visible: [v.t.rows, v.t.cols], oculta: [o.t.rows, o.t.cols], idOculta: o.id}; })()`);
// Los procesos van en orden de arranque: Codex 1 (la oculta) y Codex 2 (la que se ve).
const vista = await medir();
let t = tamanos();
comprobar(vista?.visible[1] > 100, 'la consola que se ve ocupa su ancho', JSON.stringify(vista?.visible));
comprobar(t.length === 2 && JSON.stringify(ultimo(t[1])) === JSON.stringify(vista?.visible), 'su PTY tiene ese tamaño', JSON.stringify(t.map(ultimo)));
comprobar(t.length === 2 && JSON.stringify(vista?.oculta) === JSON.stringify(ultimo(t[0])) && vista.oculta[1] !== 80, 'la oculta tiene el tamaño de su PTY, no 80×24', `oculta ${JSON.stringify(vista?.oculta)}`);
const repinto = (l, desde, cols) => l.slice(desde).some(([, c]) => c === cols - 1) && ultimo(l)[1] === cols;
comprobar(t.length === 2 && repinto(t[1], antes[1], vista.visible[1]), 'al conectar, la que se ve recibe los SIGWINCH que la hacen repintarse', JSON.stringify(t[1].slice(antes[1])));
comprobar(t.length === 2 && t[0].length === antes[0], 'la oculta no recibe nada mientras no se ve', JSON.stringify(t[0].slice(antes[0])));

// 3. Se enseña la oculta: se repinta entonces.
await ev(`document.querySelector('[data-cons="${vista.idOculta}"]')?.click()`);
await espera(1200);
t = tamanos();
const visto = await ev(`(() => { const e = document.querySelector('[data-term="${vista.idOculta}"]'); return !e.hidden; })()`);
comprobar(visto, 'la pestaña oculta pasa a verse');
comprobar(repinto(t[0], antes[0], vista.visible[1]), 'y al verse recibe los SIGWINCH que la repintan', JSON.stringify(t[0].slice(antes[0])));

// 4. Cambia el ancho de la ventana: la que se ve y su PTY lo siguen; la oculta conserva el tamaño de su PTY.
await cdp('Emulation.setDeviceMetricsOverride', {width: 1200, height: 900, deviceScaleFactor: 1, mobile: false});
await espera(1000);
const otra = await medir();
t = tamanos();
comprobar(otra?.visible[1] < vista?.visible[1], 'la que se ve se estrecha con la ventana', JSON.stringify(otra?.visible));
comprobar(JSON.stringify(ultimo(t[0])) === JSON.stringify(otra?.visible), 'y su PTY también', JSON.stringify(t.map(ultimo)));
comprobar(JSON.stringify(otra?.oculta) === JSON.stringify(ultimo(t[1])), 'la oculta sigue con el tamaño de su PTY', `oculta ${JSON.stringify(otra?.oculta)}, PTY ${JSON.stringify(ultimo(t[1]))}`);

// 4 bis. La que no se ve guarda lo que le llega y lo interpreta entero, y en orden, al enseñarla.
const pids = fs.readdirSync(tams).sort((a, b) => a - b), idVista = vista.idOculta; // ahora se ve Codex 1
const idOtra = await ev(`Object.keys(TERMS).find(i => i !== ${JSON.stringify(idVista)})`);
const decirA = (pid, t) => { fs.writeFileSync(path.join(tmp, 'aparte'), t); fs.renameSync(path.join(tmp, 'aparte'), path.join(tmp, 'decir-' + pid)); };
const texto = id => `(() => { const b = TERMS[${JSON.stringify(id)}].term.buffer.active; return [...Array(b.length).keys()].map(y => b.getLine(y).translateToString(true)).join('\\n'); })()`;
const enCola = `new TextDecoder().decode(new Uint8Array(TERMS[${JSON.stringify(idOtra)}].cola.flatMap(b => [...b])))`;
decirA(pids[1], 'oculta-uno ñ\n');
comprobar(!!await hasta(`${enCola}.includes('oculta-uno ñ')`, 3000), 'lo que escribe la oculta se guarda');
decirA(pids[1], 'oculta-dos\n');
await hasta(`${enCola}.includes('oculta-dos')`, 3000);
comprobar(!(await ev(texto(idOtra))).includes('oculta-'), 'sin interpretarlo mientras no se ve');
decirA(pids[0], 'a la vista\n');
comprobar(!!await hasta(`${texto(idVista)}.includes('a la vista') && !TERMS[${JSON.stringify(idVista)}].cola.length`, 3000), 'la que se ve no guarda nada');
await ev(`document.querySelector('[data-cons="${idOtra}"]').click()`);
comprobar(!!await hasta(`/oculta-uno ñ\\n+oculta-dos/.test(${texto(idOtra)}) && !TERMS[${JSON.stringify(idOtra)}].cola.length`, 3000), 'al enseñarla sale todo, en orden');
await espera(500);
await ev(`document.querySelector('[data-cons="${idVista}"]').click()`);
await espera(500);
decirA(pids[1], 'oculta-tres\n');
await hasta(`${enCola}.includes('oculta-tres')`, 3000);
decirA(pids[1], 'pregunta\x1b[6n\n');
comprobar(!!await hasta(`document.querySelector('[data-term="${idOtra}"]').hidden && /oculta-tres\\n+pregunta/.test(${texto(idOtra)})`, 3000), 'si pregunta algo a la terminal, se interpreta aunque no se vea');
// Directo a la página: pasando por la consola, se llevaría por delante lo que miran las pruebas de abajo.
comprobar(await ev(`(() => { const x = TERMS[${JSON.stringify(idOtra)}]; for (let i = 0; i < 70; i++) escribirCons(x, new Uint8Array(16384).fill(120)); return x.pesa > 0 && x.pesa <= 1 << 20; })()`), 'y lo guardado no crece sin límite');

// 5. Imágenes: la ruta de una captura que escribe el agente sale en miniatura a la derecha de su línea.
// CAPTURA=fichero.png guarda cómo se ve, con esa misma imagen de muestra (MUESTRA=imagen.png).
const PNG = process.env.MUESTRA ? fs.readFileSync(process.env.MUESTRA) : Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==', 'base64');
const larga = path.join(tmp, 'captura-' + 'x'.repeat(150) + '.png'), corta = path.join(tmp, 'nueva.png'), falsa = path.join(tmp, 'falsa.png');
for (const f of ['vieja.png', 'nueva.png']) fs.writeFileSync(path.join(tmp, f), PNG);
fs.writeFileSync(larga, PNG); fs.writeFileSync(falsa, 'esto no es una imagen');
const decir = t => { fs.writeFileSync(path.join(tmp, 'decir_'), t); fs.renameSync(path.join(tmp, 'decir_'), path.join(tmp, 'decir')); };
// Los dos codex miran el mismo fichero: se repite hasta que lo dice el de la consola que se ve.
const minis = `[...document.querySelectorAll('[data-term]:not([hidden]) .cons-mini')].map(f => f.dataset.ruta)`;
const decirHasta = async (t, expr) => { for (let i = 0; i < 12; i++) { decir(t); if (await hasta(expr, 1500)) return true; } return false; };
await cdp('Page.reload');
await hasta(`document.getElementById('btn-cons') && !document.getElementById('btn-cons').hidden`, 15000);
await ev(`document.getElementById('btn-cons').click()`);
await hasta(`document.querySelectorAll('[data-term]').length === 2`, 10000);
await espera(3500);
comprobar(await decirHasta(`Captura: ${corta}\nY ${falsa}\n`, `${minis}.includes(${JSON.stringify(corta)})`), 'la captura que nombra el agente sale en miniatura');
comprobar(await hasta(`[...document.querySelectorAll('.cons-mini img')].every(i => i.complete && i.naturalWidth > 0)`, 3000), 'y se carga');
const m1 = await ev(minis);
comprobar(m1.some(r => /vieja/.test(r)) && !m1.some(r => /falsa/.test(r)), 'lo que ya estaba también sale; lo que no es una imagen, no', JSON.stringify(m1));
// En su línea: ninguna miniatura tapa texto de la consola, y todas caben en ella.
const TAPA = `(() => { const e = document.querySelector('[data-term]:not([hidden])'), t = TERMS[e.dataset.term].term, q = e.querySelector('.xterm-screen').getBoundingClientRect(), ch = q.height / t.rows, cw = q.width / t.cols, b = t.buffer.active, mal = [];
  for (const m of e.querySelectorAll('.cons-mini')) { const r = m.getBoundingClientRect(); if (r.right > q.right + 1) mal.push('se sale: ' + m.dataset.ruta); if (r.height < 8) mal.push('sin alto');
    for (let y = Math.max(0, Math.floor((r.top - q.top + 1) / ch)); y <= Math.min(t.rows - 1, Math.floor((r.bottom - q.top - 1) / ch)); y++) if (q.left + b.getLine(b.viewportY + y).translateToString(true).trimEnd().length * cw > r.left + 1) mal.push('tapa: ' + b.getLine(b.viewportY + y).translateToString(true)); }
  return mal.join('; '); })()`;
const junto = await ev(`(() => { const e = document.querySelector('[data-term]:not([hidden])'), t = TERMS[e.dataset.term].term, q = e.querySelector('.xterm-screen').getBoundingClientRect(), ch = q.height / t.rows, m = [...e.querySelectorAll('.cons-mini')].find(m => m.dataset.ruta === ${JSON.stringify(corta)}).closest('.cons-tira').getBoundingClientRect(), y = rutasImagen(t, 0, 9999).filter(r => r.ruta === ${JSON.stringify(corta)}).at(-1).range.start.y - 1 - t.buffer.active.viewportY, c = q.top + (y + .5) * ch; return m.top <= c && m.bottom >= c; })()`);
comprobar(junto, 'la miniatura está a la altura de su ruta');
comprobar(await ev(TAPA) === '', 'las miniaturas no tapan texto', await ev(TAPA));
await ev(`(() => { const m = document.querySelector('[data-term]:not([hidden]) .cons-mini'); m.style.width = '60px'; m.dispatchEvent(new MouseEvent('mouseover', {bubbles: true})); m.style.width = ''; })()`);
comprobar(await ev(`(() => { const p = document.querySelector('[data-term]:not([hidden]) .cons-previa'); return !p.hidden && p.offsetHeight > 0; })()`), 'al pasar el ratón se ve más grande');
await ev(`document.querySelector('[data-term]:not([hidden]) .cons-mini').dispatchEvent(new MouseEvent('mouseout', {bubbles: true}))`);
// Partida como lo hace Claude Code: salto de línea y sangría.
const cols = await ev(`TERMS[document.querySelector('[data-term]:not([hidden])').dataset.term].term.cols`);
const frase = '  ' + larga, corte = cols - 2;
comprobar(await decirHasta(`${frase.slice(0, corte)}\n  ${frase.slice(corte)}\n`, `${minis}.includes(${JSON.stringify(larga)})`), 'una ruta partida en dos líneas también', `${cols} columnas`);
await ev(`[...document.querySelectorAll('[data-term]:not([hidden]) .cons-mini')].find(m => m.dataset.ruta === ${JSON.stringify(larga)}).click()`);
comprobar(await hasta(`document.getElementById('dlg-imagen').open && document.getElementById('img-grande').naturalWidth > 0 && document.getElementById('img-ruta').textContent === ${JSON.stringify(larga)}`, 3000), 'al pulsarla se ve en grande, con su ruta');
// Varias: en grande se pasa de una a otra.
const enGrande = ruta => hasta(`document.getElementById('img-ruta').textContent === ${JSON.stringify(ruta)} && document.getElementById('img-grande').complete && document.getElementById('img-grande').naturalWidth > 0`, 3000);
const cuenta = () => ev(`document.getElementById('img-nav').hidden ? '' : document.getElementById('img-cuenta').textContent`);
const tecla = async key => { for (const type of ['keyDown', 'keyUp']) await cdp('Input.dispatchKeyEvent', {type, key, code: key, windowsVirtualKeyCode: key === 'ArrowLeft' ? 37 : 39}); };
const total = await ev(`CAPTURAS[document.querySelector('[data-term]:not([hidden])').dataset.term].length`);
comprobar(total >= 2, 'todas quedan en la lista', String(total));
comprobar(await cuenta() === `${total} de ${total}`, 'en grande, la última dice su puesto', await cuenta());
if (process.env.CAPTURA2) fs.writeFileSync(process.env.CAPTURA2, Buffer.from((await cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
await tecla('ArrowLeft');
comprobar(await enGrande(corta) && await cuenta() === `${total - 1} de ${total}`, 'la flecha izquierda enseña la anterior', await cuenta());
await ev(`document.getElementById('img-sig').click()`);
comprobar(await enGrande(larga), 'el botón › vuelve a la siguiente');
await tecla('ArrowRight');
comprobar(await cuenta() === `1 de ${total}`, 'tras la última vuelve la primera', await cuenta());
await ev(`document.getElementById('img-cerrar').click()`);
// Rehecha con el mismo nombre: no se repite, pasa a ser la última.
await espera(5000); fs.utimesSync(corta, new Date(), new Date(Date.now() + 5000));
comprobar(await decirHasta(`Otra vez: ${corta}\n`, `(() => { const l = CAPTURAS[document.querySelector('[data-term]:not([hidden])').dataset.term]; return l.length === ${total} && l.at(-1) === ${JSON.stringify(corta)}; })()`), 'una captura rehecha pasa a ser la última, sin repetirse');
const enlace = await ev(`(() => { const t = TERMS[document.querySelector('[data-term]:not([hidden])').dataset.term].term, b = t.buffer.active; return rutasImagen(t, 0, b.baseY + t.rows - 1).some(r => r.ruta === ${JSON.stringify(corta)} && b.getLine(r.range.start.y - 1).translateToString().slice(r.range.start.x - 1, r.range.end.x) === r.ruta); })()`);
comprobar(enlace, 'la ruta escrita se puede pulsar en su sitio');
// Tres seguidas, separadas por una línea vacía, comparten tira.
const tres = [1, 2, 3].map(i => path.join(tmp, `tres-${i}.png`)); for (const f of tres) fs.writeFileSync(f, PNG);
const TRES = `[...document.querySelectorAll('[data-term]:not([hidden]) .cons-tira')].some(t => t.children.length === 3 && [...t.children].every(m => m.dataset.ruta.includes('/tres-') && m.querySelector('img').naturalWidth > 0))`;
comprobar(await decirHasta(`Aquí van las tres:\n\n${tres.join('\n\n')}\n\nY sigue el texto.\n`, TRES), 'tres rutas seguidas salen juntas en una tira');
comprobar(await ev(TAPA) === '', 'y no tapan texto', await ev(TAPA));
if (process.env.CAPTURA) fs.writeFileSync(process.env.CAPTURA, Buffer.from((await cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
comprobar(await ev(`[...document.querySelectorAll('[data-term]:not([hidden]) .cons-tira')].find(t => t.children.length === 3).children[0].offsetHeight`) >= 60, 'y salen grandes');
comprobar(await ev(`[...document.querySelectorAll('[data-term]:not([hidden]) .cons-mini')].every(m => m.offsetWidth <= 260 && getComputedStyle(m.querySelector('img')).objectFit === 'contain')`), 'pero no demasiado, y enteras, sin recortar');
// Las que pega la persona: el servidor dice qué fichero es cada número (aquí, uno de mentira: el codex no tiene registro).
const pegada = [21, 22, 23, 24, 25].map(i => path.join(tmp, `pegada-${i}.png`)); for (const f of pegada) fs.writeFileSync(f, PNG);
await ev(`(() => { const f = window.fetch; window.fetch = (u, o) => String(u).startsWith('/api/terminal/pegadas') ? Promise.resolve(new Response(${JSON.stringify(JSON.stringify(Object.fromEntries(pegada.map((f, i) => [21 + i, f]))))})) : f(u, o); })()`);
const PEGADAS = n => `[...document.querySelectorAll('[data-term]:not([hidden]) .cons-tira')].some(t => t.children.length === ${n} && [...t.children].every(m => m.dataset.ruta.includes('/pegada-') && m.querySelector('img').naturalWidth > 0))`;
await decirHasta(`● Cito [Image #21] de antes, que no es un mensaje.\n\n`, `false`.replace('false', `[...Array(TERMS[document.querySelector('[data-term]:not([hidden])').dataset.term].term.buffer.active.length).keys()].some(y => TERMS[document.querySelector('[data-term]:not([hidden])').dataset.term].term.buffer.active.getLine(y).translateToString().includes('Cito'))`));
await espera(1500);
comprobar(!await ev(`[...document.querySelectorAll('.cons-mini')].some(m => m.dataset.ruta.includes('/pegada-'))`), 'un número citado en otro texto no saca la imagen');
comprobar(await decirHasta(`${'\n'.repeat(8)}❯ [Image #21] [Image #22] mira cómo salen estas [Image #23]\n  y también [Image #24] [Image\n  #25]\n\n● Vale.\n`, PEGADAS(5)), 'las cinco pegadas en un mensaje salen juntas');
comprobar(await ev(TAPA) === '', 'y no tapan texto', await ev(TAPA));
if (process.env.CAPTURA3) fs.writeFileSync(process.env.CAPTURA3, Buffer.from((await cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
comprobar(await fetch(U + '/api/terminal/pegadas?id=1').then(async r => r.status === 200 && JSON.stringify(await r.json()) === '{}') && await fetch(U + '/api/terminal/pegadas?id=1', {headers: {'Sec-Fetch-Site': 'cross-site'}}).then(r => r.status) === 403, 'el servidor contesta, y a otra web no');
// Se mueven con el texto: al llegar mucho más se van, y al subir vuelven.
const relleno = 'relleno\n'.repeat(90);
comprobar(await decirHasta(relleno, `!document.querySelector('[data-term]:not([hidden]) .cons-tira')`), 'al subir el texto, las miniaturas se van con él');
await ev(`TERMS[document.querySelector('[data-term]:not([hidden])').dataset.term].term.scrollToTop()`);
comprobar(await hasta(`document.querySelectorAll('[data-term]:not([hidden]) .cons-mini').length > 0`, 4000) && await ev(TAPA) === '', 'al volver arriba salen otra vez');
const pide = (h = {}) => fetch(`${U}/api/terminal/imagen?id=1&ruta=${encodeURIComponent(corta)}`, {headers: h}).then(r => r.status);
comprobar(await pide() === 200 && await pide({Origin: 'http://otra.example'}) === 403 && await pide({'Sec-Fetch-Site': 'cross-site'}) === 403, 'otra web no puede pedir la imagen');

// 6. Con la tarjeta gráfica. Este Chrome dibuja WebGL por programa: la página lo nota y no lo usa; luego se le dice que
// hay tarjeta, primero para una sola consola y al final para las que la tienen de fábrica.
const GPU = `Object.entries(TERMS).map(([id, x]) => [id, !!x.gpu, x.el.hidden])`;
comprobar((await ev(GPU)).every(([, g]) => !g), 'con WebGL hecho por programa, las consolas se pintan con la página');
if (!await ev(`!!window.WebglAddon`)) console.log('sin probar: en esta máquina no hay tarjeta gráfica y el servidor no da el complemento');
else {
  const visible = `TERMS[document.querySelector('[data-term]:not([hidden])').dataset.term]`, sola = l => l.every(([, g, oculta]) => g === !oculta);
  const otraPestana = () => ev(`(() => { const e = document.querySelector('[data-term][hidden]').dataset.term; document.querySelector('[data-cons="' + e + '"]').click(); return e; })()`);
  const cols0 = await ev(`${visible}.term.cols`);
  await ev(`gpuHay = true, CON_GPU = 1, pintarCons()`);
  comprobar(!!await hasta(`${visible}.gpu && ${visible}.el.querySelectorAll('canvas').length > 0`, 3000) && sola(await ev(GPU)), 'con tarjeta, la consola que se ve se dibuja con ella, y si es para una, solo esa');
  const c1 = await ev(`({cols: ${visible}.term.cols, letra: ${visible}.el.querySelector('.xterm-screen').getBoundingClientRect().width / ${visible}.term.cols})`);
  comprobar(Math.abs(c1.cols - cols0) <= cols0 * .04 && c1.letra >= 7.5, 'las letras no salen apretadas', `${cols0} columnas con la página, ${c1.cols} con la tarjeta`);
  comprobar(await ev(TAPA) === '', 'las miniaturas siguen sin tapar texto', await ev(TAPA));
  // Más vueltas que los contextos WebGL que deja un navegador por página (unos 16).
  let vueltas = 0;
  for (let i = 0; i < 40; i++) { const id = await otraPestana(); vueltas += !!await hasta(`!TERMS[${JSON.stringify(id)}].el.hidden && !!TERMS[${JSON.stringify(id)}].gpu`, 2000, 20); }
  comprobar(vueltas === 40 && sola(await ev(GPU)) && await ev(`gpuFallos`) === 0, 'tras cambiar 40 veces de pestaña, la tarjeta no se ha perdido', `${await ev('gpuFallos')} pérdidas`);
  await ev(`CON_GPU = 4`); await otraPestana(); await espera(300); await otraPestana(); await espera(300);
  comprobar((await ev(GPU)).every(([, g]) => g), 'y de fábrica la conservan las últimas vistas');
  const perder = `(() => { const c = [...${visible}.el.querySelectorAll('canvas')].map(c => c.getContext('webgl2')).find(Boolean); c.getExtension('WEBGL_lose_context').loseContext(); })()`;
  await ev(perder);
  comprobar(!!await hasta(`!${visible}.gpu && ${visible}.el.querySelectorAll('.xterm-rows > div').length === ${visible}.term.rows`, 6000), 'si la tarjeta se pierde, la consola se pinta con la página');
  comprobar(await ev(`${visible}.term.cols`) === cols0, 'y vuelve a su ancho', `${await ev(`${visible}.term.cols`)} columnas`);
  await otraPestana(); await espera(300); await otraPestana();
  comprobar(!!await hasta(`!!${visible}.gpu`, 2000), 'al volver a enseñarla, lo intenta otra vez');
  for (let i = 0; i < 2; i++) { await ev(perder); await hasta(`!${visible}.gpu`, 6000); await ev(`pintarCons()`); await espera(300); }
  comprobar(await ev(`!${visible}.gpu && gpuFallos === TOPE_GPU`), 'a la tercera pérdida lo deja');
}

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nEl tamaño de las consolas pasa');
ws.close();
cerrar(fallos ? 1 : 0);
