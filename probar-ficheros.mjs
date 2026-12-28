// Prueba en Chrome sin ventana el modo Ficheros (docs/superpowers/specs/2026-12-19-ficheros-design.md): el árbol, el
// visor con los secretos tapados, los .md formateados sin dejar pasar HTML ni enlaces javascript:, imágenes y binarios,
// el filtro, las piezas que citan el fichero, "Abrir en el editor" (con un code de mentira) y "Abrir entero" desde una
// cita. Arranca su propio PactoCode en un puerto libre con un proyecto de prueba; al acabar, lo cierra todo.
// Uso: node pactocode/probar-ficheros.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
// (Basada en probar-agentes.mjs.)
// Prueba en Chrome sin ventana los agentes intercambiables de las consolas (UX.md, "Agentes intercambiables"):
// elegir Codex CLI en vez de Claude Code, abrir su consola, la barra sin datos, "Conectar…" (solo la vista previa:
// nunca escribe la configuración de verdad), un aviso de su gancho en "Te necesita" y el estado que se deduce de él,
// y reabrir la consola tras un "apagón" con la sesión que dijo su gancho.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal y
// unos codex y gemini de mentira delante en el PATH; al acabar, lo cierra todo. Necesita node 22+ y Chrome o Chromium.
// Uso: node pactocode/probar-agentes.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = carpetaTemporal('ficheros');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin');
fs.mkdirSync(datos); fs.mkdirSync(bin);
// Un code de mentira: apunta sus argumentos, uno por línea.
const argsCode = path.join(tmp, 'code.args');
fs.writeFileSync(path.join(bin, 'code'), `#!/bin/bash\nprintf '%s\\n' "$@" > '${argsCode}'\n`, {mode: 0o755});
// El proyecto de prueba y su modelo.
const proy = path.join(tmp, 'proyecto');
const escribir = (r, t) => { fs.mkdirSync(path.dirname(path.join(proy, r)), {recursive: true}); fs.writeFileSync(path.join(proy, r), t); };
escribir('docs/guia.md', ['# Guía', '', 'Texto con **negrita** y `código`.', '', '- uno', '- dos', '', '| a | b |', '|---|---|', '| 1 | 2 |', '',
  '```', 'let x = 1;', '```', '', '[otro](../src/a.py) y [fuera](https://example.com) y [malo](javascript:window.__x=3)', '',
  '<script>window.__x=1</script>', '<img src=x onerror="window.__x=2">', '', '![logo](../logo.png)', ''].join('\n'));
escribir('src/a.py', 'def a():\n    pass\n\ndef b():\n    return 1\n');
escribir('docs/sangria.md', '# Sangría\n\n  - sangrado uno\n  - sangrado dos\n');
escribir('config.py', "API_KEY = 'aB3dE5fG7hJ9kL1mN'\n");
escribir('.env', 'DB_PASS=hunter2hunter2\n');
fs.writeFileSync(path.join(proy, 'logo.png'), Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64'));
fs.writeFileSync(path.join(proy, 'datos.bin'), Buffer.from([1, 0, 2, 3]));
fs.mkdirSync(path.join(datos, 'modelos'), {recursive: true});
const SIS = 'prueba-fich';
fs.writeFileSync(path.join(datos, 'modelos', SIS + '.json'), JSON.stringify({version: 0,
  sistema: {id: SIS, nombre: 'Prueba de ficheros', que: 'Un proyecto pequeño para probar Ficheros.', fuente: {ruta: proy}},
  capas: [{id: 'app', nombre: 'App'}],
  piezas: [{id: 'pa', nombre: 'Pieza A', tipo: 'modulo', capa: 'app', que: 'La función b.', codigo: [{ruta: 'src/a.py', linea: 4}], origen: 'lectura'},
           {id: 'pb', nombre: 'Pieza B', tipo: 'modulo', capa: 'app', que: 'Otra.', origen: 'lectura', codigo: [{ruta: 'config.py', linea: 1}]}],
  conexiones: [{de: 'pa', a: 'pb', efecto: 'usa', origen: 'lectura', codigo: [{ruta: 'src/a.py', linea: 5}]}],
  datos: [], promesas: [], roles: [], recorridos: [], cambios: [], hallazgos: []}));
const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
let srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});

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


// 1. La pestaña Ficheros: el árbol en el lienzo y el mapa escondido.
await cdp('Page.navigate', {url: `${U}/#${SIS}/recorridos/medio`});
await hasta(`!!document.querySelector('#lentes [data-modo="ficheros"], #lentes [data-lente="ficheros"]')`, 15000);
await ev(`document.querySelector('#lentes [data-modo="ficheros"], #lentes [data-lente="ficheros"]').click()`);
comprobar(!!await hasta(`document.querySelectorAll('#fich-arbol [data-fich]').length >= 5`, 10000), 'el modo Ficheros enseña el árbol', await ev(`document.querySelectorAll('#fich-arbol [data-fich]').length`));
comprobar(await ev(`getComputedStyle(document.querySelector('.mapa-caja')).display === 'none'`), 'y esconde el mapa');

// 2. Un .md formateado, sin dejar pasar HTML ni enlaces javascript:.
const abrir = async r => { await ev(`abrirFichero(${JSON.stringify(SIS)}, ${JSON.stringify(r)})`); return hasta(`document.querySelector('#fich-ver')?.dataset.ruta === ${JSON.stringify(r)} && !document.querySelector('#fich-ver .cargando')`, 8000); };
await abrir('docs/guia.md');
comprobar(await ev(`(() => { const v = document.getElementById('fich-ver'); return !!(v.querySelector('h1') && v.querySelector('ul li') && v.querySelector('table td') && v.querySelector('pre') && v.querySelector('strong') && v.querySelector('code')); })()`), 'el .md sale formateado (título, lista, tabla, código, negrita)');
comprobar(await ev(`!document.querySelector('#fich-ver script') && !document.querySelector('#fich-ver img[onerror]') && document.getElementById('fich-ver').textContent.includes('<script>')`), 'el HTML del .md se ve como texto, sin ejecutarse');
await ev(`[...document.querySelectorAll('#fich-ver a')].find(a => a.textContent === 'malo')?.click()`);
comprobar(await ev(`window.__x === undefined && ![...document.querySelectorAll('#fich-ver a')].some(a => a.textContent === 'malo')`), 'un enlace javascript: no es un enlace ni hace nada');
comprobar(await ev(`(() => { const a = [...document.querySelectorAll('#fich-ver a')].find(a => a.textContent === 'fuera'); return a?.target === '_blank' && /noopener/.test(a.rel); })()`), 'un enlace de fuera se abre aparte');
comprobar(await ev(`[...document.querySelectorAll('#fich-ver img')].some(i => i.getAttribute('src').startsWith('/api/ficheros/crudo'))`), 'la imagen del .md sale del propio proyecto');
await ev(`[...document.querySelectorAll('#fich-ver a')].find(a => a.textContent === 'otro').click()`);
comprobar(!!await hasta(`document.querySelector('#fich-ver')?.dataset.ruta === 'src/a.py'`, 5000), 'un enlace relativo abre su fichero en el explorador');

// 3. «Texto» enseña el .md en bruto con números de línea.
await abrir('docs/guia.md');
await ev(`document.querySelector('[data-act="fich-texto"]').click()`);
comprobar(!!await hasta(`document.querySelectorAll('#fich-ver .lineas i').length > 10 && document.getElementById('fich-ver').textContent.includes('# Guía')`, 3000), '«Texto» lo enseña en bruto, con números de línea');
await ev(`document.querySelector('[data-act="fich-texto"]').click()`);

// 4. Secretos tapados, imagen y binario.
await abrir('config.py');
comprobar(await ev(`document.getElementById('fich-ver').textContent.includes('API_KEY = •••') && !document.getElementById('fich-ver').textContent.includes('aB3dE5')`), 'config.py sale con la clave tapada');
await abrir('.env');
comprobar(await ev(`document.getElementById('fich-ver').textContent.includes('DB_PASS=•••') && !document.getElementById('fich-ver').textContent.includes('hunter2')`), '.env sale con el valor tapado');
await abrir('logo.png');
comprobar(!!await hasta(`document.querySelector('#fich-ver img')?.naturalWidth === 1`, 5000), 'una imagen se ve');
await abrir('datos.bin');
comprobar(await ev(`/no es de texto/i.test(document.getElementById('fich-ver').textContent) && /4 B/.test(document.getElementById('fich-ver').textContent)`), 'un binario dice qué es y cuánto ocupa');

// 5. El filtro.
await ev(`(() => { const i = document.getElementById('fich-filtro'); i.value = 'guia'; i.dispatchEvent(new Event('input', {bubbles: true})); })()`);
comprobar(!!await hasta(`(() => { const v = [...document.querySelectorAll('#fich-arbol [data-fich]')].filter(x => x.offsetParent); return v.length === 1 && v[0].dataset.fich === 'docs/guia.md'; })()`, 3000), 'el filtro deja solo lo que encaja');
await ev(`(() => { const i = document.getElementById('fich-filtro'); i.value = ''; i.dispatchEvent(new Event('input', {bubbles: true})); })()`);

// 6. Las piezas que citan el fichero, y de ahí al mapa.
await abrir('src/a.py');
comprobar(!!await hasta(`[...document.querySelectorAll('#panel [data-ir-pieza]')].some(b => b.dataset.irPieza === 'pa')`, 3000), 'el panel dice qué piezas citan el fichero');
comprobar(await ev(`/l[ií]nea 4/.test(document.getElementById('panel').textContent)`), 'y en qué línea');

// 7. Abrir en el editor (el code de mentira).
await ev(`abrirFichero(${JSON.stringify(SIS)}, 'src/a.py', 4)`); await espera(300);
await ev(`document.querySelector('[data-act="fich-editor"]').click()`);
let args = null;
for (let i = 0; i < 50 && !args; i++) { await espera(100); try { args = fs.readFileSync(argsCode, 'utf8').trim().split('\n'); } catch {} }
const real = fs.realpathSync(proy);
comprobar(JSON.stringify(args) === JSON.stringify([real, '-g', `${real}/src/a.py:4`]), 'Abrir en el editor lanza code con la carpeta, el fichero y la línea', JSON.stringify(args));

// 8. Ir de la pieza al mapa.
await ev(`[...document.querySelectorAll('#panel [data-ir-pieza]')].find(b => b.dataset.irPieza === 'pa').click()`);
comprobar(!!await hasta(`S.lente !== 'ficheros' && S.sel === 'pa' && getComputedStyle(document.querySelector('.mapa-caja')).display !== 'none'`, 3000), 'una pieza del panel lleva al mapa con ella elegida');

// 9. Recargar en Ficheros deja el fichero abierto.
await ev(`abrirFichero(${JSON.stringify(SIS)}, 'src/a.py', 4)`); await espera(500);
await cdp('Page.reload'); await espera(500);
comprobar(!!await hasta(`document.querySelector('#fich-ver')?.dataset.ruta === 'src/a.py'`, 10000), 'al recargar, sigue el fichero que estaba abierto');

// 9b. Lo que dijo la revisión: listas con sangría, .md citado en una línea, releer y carpetas que siguen abiertas.
await abrir('docs/sangria.md');
comprobar(await ev(`document.getElementById('fich-ver').textContent.includes('sangrado uno') && document.getElementById('fich-ver').textContent.includes('sangrado dos')`), 'una lista con sangría no desaparece del .md formateado');
await ev(`abrirFichero(${JSON.stringify(SIS)}, 'docs/guia.md', 3)`);
comprobar(!!await hasta(`document.querySelector('#fich-ver')?.dataset.ruta === 'docs/guia.md' && document.querySelector('#fich-ver .aqui i')?.textContent === '3'`, 5000), 'un .md abierto en una línea sale en texto con la línea marcada');
await abrir('src/a.py');
escribir('src/a.py', 'def a():\n    return "NUEVO"\n');
await ev(`document.querySelector('#fich-arbol [data-fich="src/a.py"]').click()`);
comprobar(!!await hasta(`document.getElementById('fich-ver').textContent.includes('NUEVO')`, 5000), 'volver a pulsar un fichero lo relee del disco');
escribir('src/nuevo.py', 'x = 1\n');
await ev(`(() => { S.lente = 'recorridos'; pintar(); })()`); await espera(300);
await ev(`document.querySelector('#lentes [data-modo="ficheros"]').click()`);
comprobar(!!await hasta(`!!document.querySelector('#fich-arbol [data-fich="src/nuevo.py"]')`, 5000), 'al volver al modo, el árbol trae los ficheros nuevos');
await ev(`(() => { for (const d of document.querySelectorAll('#fich-arbol details')) if (['docs', 'src'].includes(d.querySelector('summary').textContent)) d.open = true; })()`); await espera(200);
await ev(`document.querySelector('#fich-arbol [data-fich="docs/guia.md"]').click()`);
await hasta(`document.querySelector('#fich-ver')?.dataset.ruta === 'docs/guia.md'`, 5000);
comprobar(await ev(`[...document.querySelectorAll('#fich-arbol details')].find(d => d.querySelector('summary').textContent === 'src')?.open === true`), 'una carpeta abierta a mano sigue abierta al elegir otro fichero');
escribir('src/a.py', 'def a():\n    pass\n\ndef b():\n    return 1\n');

// 10. «Abrir entero» desde una cita del mapa.
await cdp('Page.navigate', {url: `${U}/#${SIS}/recorridos/avanzado`}); await espera(800);
await ev(`(() => { S.sel = 'pa'; pintar(); })()`);
await hasta(`!!document.querySelector('[data-frag="src/a.py|4"]')`, 5000);
await ev(`document.querySelector('[data-frag="src/a.py|4"]').click()`);
await hasta(`!!document.querySelector('.frag-ver [data-act="fich-entero"]')`, 5000);
await ev(`document.querySelector('.frag-ver [data-act="fich-entero"]').click()`);
comprobar(!!await hasta(`S.lente === 'ficheros' && document.querySelector('#fich-ver')?.dataset.ruta === 'src/a.py' && document.querySelector('#fich-ver .aqui i')?.textContent === '4'`, 5000), '«Abrir entero» lleva al fichero con la línea marcada');

comprobar(errores.length === 0, 'sin errores de JavaScript', errores.join(' | '));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nFicheros pasa');
cerrar(fallos ? 1 : 0);
