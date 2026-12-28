// Prueba en Chrome sin ventana la tarjeta "PR por fusionar" de Inicio con muchos PR: se leen todos (no solo los 30 más
// nuevos), el número cuenta los que no son borradores, y los borradores van aparte en un desplegable que sigue abierto
// al repintar. Arranca su propio PactoCode en un puerto libre, con datos temporales y un gh de mentira que respeta
// --limit: nunca llama a GitHub. Al acabar, lo cierra todo.
// Uso: node pactocode/probar-prs.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = carpetaTemporal('prs');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), repo = path.join(tmp, 'repo');
for (const d of [datos, bin, repo, path.join(datos, 'modelos')]) fs.mkdirSync(d, {recursive: true});
// El proyecto: un repo de git cuyo origin es Prueba/repo. Tiene 45 PR abiertos: los 3 más viejos (#1 a #3) esperan a la
// persona y los 42 más nuevos son borradores, como los deja un trabajo en bucle.
execFileSync('git', ['-C', repo, 'init', '-q']);
execFileSync('git', ['-C', repo, 'remote', 'add', 'origin', 'git@github.com:Prueba/repo.git']);
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba', fuente: {ruta: repo}},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}, null, 1));
const PRS = Array.from({length: 45}, (_, i) => 45 - i).map(n => ({number: n, title: 'PR ' + n, author: {login: 'yo'}, headRefName: 'rama' + n, headRefOid: 'a'.repeat(40),
  baseRefName: 'main', createdAt: new Date(Date.UTC(2026, 11, 1, n)).toISOString(), updatedAt: '2026-12-19T10:00:00Z', isDraft: n > 3, url: 'https://github.com/Prueba/repo/pull/' + n,
  reviewDecision: '', files: [{path: `f${n}.txt`}], statusCheckRollup: []}));
fs.writeFileSync(path.join(tmp, 'prs.json'), JSON.stringify(PRS));
fs.writeFileSync(path.join(bin, 'gh'), `#!${process.execPath}
const a = process.argv.slice(2), s = a.join(' ');
if (s.startsWith('auth status')) console.log('{"hosts":{"github.com":[{"state":"success","active":true,"login":"yo"}]}}');
else if (s.startsWith('pr list') && s.includes('--state open') && a[a.indexOf('-R') + 1] === 'Prueba/repo') console.log(JSON.stringify(JSON.parse(require('fs').readFileSync(${JSON.stringify(path.join(tmp, 'prs.json'))})).slice(0, +a[a.indexOf('--limit') + 1])));
else if (/^(pr|issue|run) list/.test(s)) console.log('[]');
else { console.error('gh de prueba: no sé ' + s); process.exit(1); }
`, {mode: 0o755});

const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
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

const TARJETA = `[...document.querySelectorAll('#inicio .tarjeta')].find(t => t.querySelector('h3')?.textContent.startsWith('PR por fusionar'))`;
const numeros = donde => `[...(${donde}).querySelectorAll('[data-ir-gh]')].map(b => +b.dataset.irGh.split('#')[1])`;

await cdp('Page.navigate', {url: U + '/'});
const cab = await hasta(`(() => { const h = ${TARJETA}?.querySelector('h3')?.textContent.trim(); return /borrador/.test(h || '') && h; })()`, 20000);
comprobar(cab === 'PR por fusionar 3 · 42 borradores', 'el título cuenta los que esperan y, aparte, los borradores', JSON.stringify(cab));
const fuera = await ev(`[...${TARJETA}.querySelectorAll(':scope > .ini-prs [data-ir-gh]')].map(b => +b.dataset.irGh.split('#')[1])`);
comprobar(JSON.stringify(fuera) === '[1,2,3]', 'los 3 que esperan se ven, aunque sean los más viejos de 45', JSON.stringify(fuera));
comprobar(await ev(`document.querySelector('#prs-borradores')?.open`) === false, 'los borradores salen plegados');
const dentro = await ev(numeros(`document.querySelector('#prs-borradores')`));
comprobar(dentro?.length === 42 && dentro.every(n => n > 3), 'dentro están los 42 borradores y ninguno más', String(dentro?.length));
comprobar(await ev(`document.querySelector('#prs-borradores summary').textContent.trim()`) === 'Ver los 42 borradores (repo 42)', 'el desplegable dice cuántos y de qué repositorio');
await ev(`document.querySelector('#prs-borradores summary').click()`); await espera(200);
await ev(`(() => { document.querySelector('#prs-borradores').dataset.viejo = 1; pintarInicio(); })()`);
comprobar(await hasta(`(() => { const d = document.querySelector('#prs-borradores'); return d && !d.dataset.viejo && d.open; })()`, 3000) === true, 'abierto, sigue abierto al repintar Inicio');

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nPR por fusionar pasa');
ws.close();
cerrar(fallos ? 1 : 0);
