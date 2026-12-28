// Prueba en Chrome sin ventana el aviso "Tu copia local va por detrás" (cambio aviso-copia-se-refresca): sale con una
// copia que va por detrás; se va solo, en menos de un minuto y sin recargar, si la copia se pone al día fuera de la
// pantalla (git pull); vuelve si se echa atrás (git reset); y "Poner al día" lo quita aunque no traiga commits.
// Y que el repaso de las piezas que trae "Poner al día" se pide una sola vez: un botón y no dos, "Repasado" cuando su
// hallazgo está arreglado, y el servidor contesta "ya está repasado" si aun así se vuelve a pedir.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal y un
// repositorio de git de prueba (remoto desnudo y copia). Lo de GitHub lo contesta la prueba: un PR fusionado que la
// copia tiene o no según su HEAD de verdad. Tarda unos dos minutos. Necesita node 22+, git y Chrome o Chromium.
// Uso: node pactocode/probar-copia.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = carpetaTemporal('copia');
const datos = path.join(tmp, 'datos'), remoto = path.join(tmp, 'origen.git'), otra = path.join(tmp, 'otra'), copia = path.join(tmp, 'copia');
fs.mkdirSync(path.join(datos, 'modelos'), {recursive: true});
const git = (dir, ...a) => execFileSync('git', ['-C', dir, ...a], {encoding: 'utf8', env: {...process.env, GIT_AUTHOR_NAME: 'p', GIT_AUTHOR_EMAIL: 'p@p', GIT_COMMITTER_NAME: 'p', GIT_COMMITTER_EMAIL: 'p@p'}}).trim();

// El remoto, un commit A que tiene la copia y un commit B (el "PR #7") que solo está en el remoto.
execFileSync('git', ['init', '-q', '--bare', '-b', 'main', remoto]);
execFileSync('git', ['clone', '-q', remoto, otra], {stdio: 'ignore'});
fs.writeFileSync(path.join(otra, 'leeme.txt'), 'uno\n');
git(otra, 'add', '.'); git(otra, 'commit', '-qm', 'A'); git(otra, 'push', '-q', 'origin', 'HEAD:main');
execFileSync('git', ['clone', '-q', remoto, copia], {stdio: 'ignore'});
const A = git(copia, 'rev-parse', 'HEAD');
fs.writeFileSync(path.join(otra, 'leeme.txt'), 'dos\n');
git(otra, 'commit', '-qam', 'B'); git(otra, 'push', '-q', 'origin', 'HEAD:main');
const B = git(otra, 'rev-parse', 'HEAD');
git(copia, 'fetch', '-q');
const tieneB = () => { try { git(copia, 'merge-base', '--is-ancestor', B, 'HEAD'); return true; } catch { return false; } };

fs.writeFileSync(path.join(datos, 'modelos', 'copia.json'), JSON.stringify({
  version: 1, sistema: {id: 'copia', nombre: 'Copia de prueba', que: 'Un repositorio de prueba.', fuente: {ruta: copia, commit: A}},
  capas: [{id: 'c', nombre: 'Todo'}], piezas: [{id: 'p', nombre: 'Léeme', tipo: 'modulo', capa: 'c', que: 'Un fichero.', codigo: [{ruta: 'leeme.txt', linea: 1}], origen: 'lectura'}],
  conexiones: [], datos: [], promesas: [], roles: [], recorridos: [], cambios: [], hallazgos: [], alertas: [], tareas: [], mediciones: [],
}));

const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const srv = spawn(EXE, ['--servidor'], {env: {...process.env, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR}, stdio: 'ignore'});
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
let n = 0; const pend = {}; const errores = []; let pedidasGH = 0;
const cdp = (method, params = {}) => new Promise(r => { const id = ++n; pend[id] = r; ws.send(JSON.stringify({id, method, params})); });
ws.onmessage = m => {
  const v = JSON.parse(m.data);
  if (v.method === 'Runtime.exceptionThrown') errores.push(v.params.exceptionDetails.exception?.description || v.params.exceptionDetails.text);
  // GitHub de mentira: el PR #7 (el commit B) está fusionado; la copia lo tiene si B está en su HEAD de ahora.
  if (v.method === 'Fetch.requestPaused') {
    pedidasGH++;
    const cuerpo = {repo: 'prueba/copia', fusionados: [{numero: 7, titulo: 'B', cuando: new Date(Date.now() - 3600e3).toISOString(), en_copia: tieneB()}], prs: []};
    cdp('Fetch.fulfillRequest', {requestId: v.params.requestId, responseCode: 200, responseHeaders: [{name: 'Content-Type', value: 'application/json'}],
      body: Buffer.from(JSON.stringify(cuerpo)).toString('base64')});
  }
  pend[v.id]?.(v);
};
const ev = async e => (await cdp('Runtime.evaluate', {expression: e, returnByValue: true, awaitPromise: true})).result?.result?.value;
async function hasta(expr, ms, cada = 200) {
  const t0 = Date.now();
  while (Date.now() - t0 < ms) { const v = await ev(expr); if (v) return Date.now() - t0 || 1; await espera(cada); }
  return null;
}
let fallos = 0;
const comprobar = (bien, que, detalle = '') => { fallos += !bien; console.log((bien ? 'ok     ' : 'FALLA  ') + que + (detalle ? ` (${detalle})` : '')); };
await cdp('Runtime.enable'); await cdp('Page.enable');
await cdp('Fetch.enable', {patterns: [{urlPattern: '*/api/github?sis=copia*'}]});

const AVISO = `document.getElementById('que')?.textContent.includes('Tu copia local va por detrás')`;
await cdp('Page.navigate', {url: U + '/#copia/recorridos/1'});
comprobar(!!await hasta(AVISO, 15000), 'con la copia por detrás sale el aviso');

// 1. git pull fuera de la pantalla: el aviso se va solo, sin recargar, en menos de un minuto.
git(copia, 'merge', '--ff-only', '-q', 'origin/main');
let t = await hasta(`!${AVISO}`, 60000, 500);
comprobar(!!t, 'tras un git pull hecho fuera, el aviso se va solo', t ? `${Math.round(t / 1000)} s` : 'sigue al cabo de 60 s');

// 2. git reset fuera: el aviso vuelve.
git(copia, 'reset', '-q', '--hard', A);
t = await hasta(AVISO, 60000, 500);
comprobar(!!t, 'tras un git reset hecho fuera, el aviso vuelve', t ? `${Math.round(t / 1000)} s` : 'no vuelve al cabo de 60 s');

// 3. La copia se pone al día fuera y, antes de que la página lo note, se pulsa "Poner al día": no trae commits
// (ya estaba al día), y aun así el aviso se va.
git(copia, 'merge', '--ff-only', '-q', 'origin/main');
const antes = pedidasGH;
await ev(`document.querySelector('[data-act="copia-al-dia"]').click()`);
t = await hasta(`!${AVISO} && document.getElementById('que')?.textContent.includes('Al día.')`, 15000);
comprobar(!!t, '"Poner al día" sin commits nuevos también quita el aviso', t ? '' : await ev(`document.getElementById('que')?.textContent.slice(0, 300)`));
comprobar(pedidasGH > antes, '"Poner al día" vuelve a pedir lo de GitHub aunque no traiga commits');

// 4. "Poner al día" trae el commit B, que cambia un fichero citado: hay que repasar su pieza, y se pide una sola vez.
const modelo = path.join(datos, 'modelos', 'copia.json');
const boton = a => `!!document.querySelector('#que [data-act="${a}"]')`;
const texto = () => ev(`document.getElementById('que')?.textContent.slice(0, 700)`);
git(copia, 'reset', '-q', '--hard', A);
comprobar(!!await hasta(boton('copia-al-dia'), 60000, 500), 'de nuevo por detrás, vuelve "Poner al día"');
await ev(`document.querySelector('[data-act="copia-al-dia"]').click()`);
comprobar(!!await hasta(boton('al-dia-repasar'), 15000), 'con un commit traído, ofrece repasar la pieza', await texto());
comprobar(!!await hasta(`document.getElementById('que').textContent.includes('El mapa puede estar viejo')`, 15000), 'sale también el aviso del mapa viejo');
comprobar(!await ev(boton('poner-al-dia')), 'el aviso del mapa viejo no ofrece un segundo botón para lo mismo');
await ev(`document.querySelector('[data-act="al-dia-repasar"]').click()`);
comprobar(!!await hasta(`S.peticiones?.some(p => p.ref?.startsWith('al-dia-repasar:') && p.estado === 'pendiente')`, 5000), 'el primer repaso sí se manda al agente');
const pedida = await ev(`(() => { const p = S.peticiones.find(p => p.ref?.startsWith('al-dia-repasar:')); return {sis: p.sis, tipo: p.tipo, ref: p.ref, texto: p.texto}; })()`);
// El agente lo repasa: marca el hallazgo y pone el commit de ahora.
const m = JSON.parse(fs.readFileSync(modelo, 'utf8'));
const h = m.hallazgos.find(x => x.frase.includes('Hay que repasarla'));
comprobar(!!h, 'el hallazgo del repaso está en el modelo');
if (h) h.estado = 'arreglado';
m.sistema.fuente.commit = B;
fs.writeFileSync(modelo, JSON.stringify(m));
comprobar(!!await hasta(`document.getElementById('que').textContent.includes('Repasado:') && !${boton('al-dia-repasar')}`, 60000, 500), 'ya repasado, lo dice y quita el botón', await texto());
const otra2 = await (await fetch(U + '/api/peticion', {method: 'POST', headers: {'Content-Type': 'application/json', Origin: U}, body: JSON.stringify(pedida)})).json().catch(e => ({error: String(e)}));
comprobar(!!otra2.ya?.includes('Ya está repasado'), 'si se vuelve a pedir, el servidor contesta sin gastar agente', JSON.stringify(otra2));

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nEl aviso de la copia pasa');
ws.close();
cerrar(fallos ? 1 : 0);
