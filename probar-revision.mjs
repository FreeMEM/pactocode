// Prueba en Chrome sin ventana "Que lo revise la IA", en Abierto: una cadena de PR es un trabajo; el botón abre un agente
// con su encargo; lo que el agente apunta (herramienta revision_abierto) sale en tres grupos, y solo al aprobarlos se
// fusionan los listos, de abajo arriba y en la rama principal, o se cierran los que sobran.
// Arranca su propio PactoCode en un puerto libre, con datos temporales, un repositorio de git inventado y un gh y un
// Claude Code de mentira: nunca llama a GitHub ni toca tus proyectos. Al acabar, lo cierra todo.
// Uso: node pactocode/probar-revision.mjs [captura.png]   (antes: cargo build en app/). Sale con 0, 1 (falla) o 2 (no puede).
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

const tmp = carpetaTemporal('revision');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), repo = path.join(tmp, 'repo');
for (const d of [datos, bin, repo, path.join(datos, 'modelos')]) fs.mkdirSync(d, {recursive: true});
const VIEJO = '2026-01-05T10:00:00Z', sha = {};
const g = (...a) => execFileSync('git', ['-C', repo, '-c', 'user.name=p', '-c', 'user.email=p@p', ...a], {encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], env: {...process.env, GIT_AUTHOR_DATE: VIEJO, GIT_COMMITTER_DATE: VIEJO}}).trim();
g('init', '-q', '-b', 'main'); g('commit', '-q', '--allow-empty', '-m', 'uno');
// Una cadena de cuatro (a, b encima, c encima, y d encima de b), uno suelto que sobra, otro de otra persona y una rama olvidada sin PR.
const rama = (r, desde) => { g('checkout', '-q', '-b', r, desde); g('commit', '-q', '--allow-empty', '-m', 'Trabajo ' + r); sha[r] = g('rev-parse', r); };
rama('a', 'main'); rama('b', 'a'); rama('c', 'b'); rama('d', 'b'); rama('repetido', 'main'); rama('vieja', 'main');
g('checkout', '-q', 'main'); g('remote', 'add', 'origin', 'git@github.com:Prueba/repo.git');
for (const r of Object.keys(sha)) g('update-ref', 'refs/remotes/origin/' + r, sha[r]);
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba', fuente: {ruta: repo}},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}));
const pr = (n, r, base, mas = {}) => ({number: n, title: 'PR de ' + r, author: {login: 'yo'}, headRefName: r, headRefOid: sha[r] || 'b'.repeat(40), baseRefName: base, state: 'OPEN',
  isDraft: false, isCrossRepository: false, url: 'https://github.com/Prueba/repo/pull/' + n, reviewDecision: '', mergeable: 'MERGEABLE', statusCheckRollup: [], ...mas});
const F = path.join(tmp, 'prs.json'), HECHO = path.join(tmp, 'hecho.txt');
fs.writeFileSync(F, JSON.stringify([pr(1, 'a', 'main'), pr(2, 'b', 'a'), pr(3, 'c', 'b'), pr(4, 'd', 'b'), pr(5, 'repetido', 'main'), pr(6, 'de-otra', 'main', {author: {login: 'otra'}})]));
fs.writeFileSync(HECHO, '');
// Un gh con memoria: fusionar exige que el PR vaya a main, como haría falta de verdad, y tras cambiar la base tarda en decir si se puede.
fs.writeFileSync(path.join(bin, 'gh'), `#!${process.execPath}
const fs = require('fs'), a = process.argv.slice(2), s = a.join(' '), F = ${JSON.stringify(F)}, l = JSON.parse(fs.readFileSync(F)), p = l.find(x => String(x.number) === a[2]);
const guarda = que => { fs.writeFileSync(F, JSON.stringify(l)); fs.appendFileSync(${JSON.stringify(HECHO)}, que + '\\n'); }, mal = m => { console.error(m); process.exit(1); };
if (s.startsWith('auth status')) console.log('{"hosts":{"github.com":[{"state":"success","active":true,"login":"yo"}]}}');
else if (s.startsWith('pr list') && s.includes('--state all')) console.log(JSON.stringify(l));
else if (/^(pr|issue|run) list/.test(s)) console.log('[]');
else if (s.startsWith('pr view')) { const o = {...p, mergeCommit: {oid: 'f'.repeat(40)}}; if (p.calcula && s.includes('mergeable')) { o.mergeable = 'UNKNOWN'; p.calcula = false; fs.writeFileSync(F, JSON.stringify(l)); } console.log(JSON.stringify(o)); }
else if (s.startsWith('pr edit')) { p.baseRefName = a[a.indexOf('--base') + 1]; p.calcula = p.number === 2; guarda('base ' + p.number + ' ' + p.baseRefName); }
else if (s.startsWith('pr merge')) { if (p.baseRefName !== 'main') mal('va a ' + p.baseRefName); if (a[a.indexOf('--match-head-commit') + 1] !== p.headRefOid) mal('otro commit');
  if (p.number === 3) mal('GraphQL: una regla de la rama lo impide'); p.state = 'MERGED'; guarda('fusiona ' + p.number); }
else if (s.startsWith('pr close')) { p.state = 'CLOSED'; guarda('cierra ' + p.number); }
else mal('gh de prueba: no sé ' + s);
`, {mode: 0o755});
// Un Claude Code de mentira que solo deja escrito dónde se abrió y con qué encargo.
fs.writeFileSync(path.join(bin, 'claude'), `#!${process.execPath}\nrequire('fs').writeFileSync(${JSON.stringify(path.join(tmp, 'encargo.json'))}, JSON.stringify([process.cwd(), process.argv.slice(2).join(' ')])); setInterval(() => {}, 1e6);\n`, {mode: 0o755});

const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
// HOME es la carpeta temporal: PactoCode solo abre consolas dentro de la carpeta personal.
const entorno = {...process.env, HOME: tmp, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
const srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});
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

const MIO = `S.abierto?.proyectos.find(p => p.raiz === ${JSON.stringify(repo)})`, PT = `document.querySelector('#inicio .ab-p[data-ab-det="${repo}"]')`;
const pulsa = ab => ev(`(() => { const b = document.querySelector('[data-ab="${ab}"][data-raiz="${repo}"]'); if (!b) return false; b.click(); return true; })()`);
const texto = sel => ev(`${PT}?.querySelector(${JSON.stringify(sel)})?.textContent.replace(/\\s+/g, ' ').trim()`);
const hecho = () => fs.readFileSync(HECHO, 'utf8').trim().split('\n').join(', ');
const post = (que, c) => ev(`fetch('/api/abierto/${que}', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: ${JSON.stringify(JSON.stringify(c))}}).then(async r => [r.status, await r.json()])`);
const foto = async () => { if (process.argv[2]) fs.writeFileSync(process.argv[2], Buffer.from((await cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64')); };
// Habla con la herramienta como lo hace el agente, por el MCP.
function herramienta(args) {
  const o = execFileSync(EXE, ['--mcp'], {env: entorno, encoding: 'utf8', stdio: ['pipe', 'pipe', 'ignore'], timeout: 20000, input: [
    {jsonrpc: '2.0', id: 1, method: 'initialize', params: {protocolVersion: '2024-11-05', capabilities: {}, clientInfo: {name: 'p', version: '1'}}}, {jsonrpc: '2.0', method: 'notifications/initialized'},
    {jsonrpc: '2.0', id: 2, method: 'tools/call', params: {name: 'revision_abierto', arguments: args}}].map(x => JSON.stringify(x)).join('\n') + '\n'});
  const r = o.trim().split('\n').map(l => JSON.parse(l)).find(x => x.id === 2).result; return [!r.isError, r.content[0].text];
}

await cdp('Emulation.setDeviceMetricsOverride', {width: 1280, height: 1300, deviceScaleFactor: 1, mobile: false});
await cdp('Page.navigate', {url: U + '/#abierto'});
await hasta(`${MIO}?.filas.some(f => f.cadena)`, 20000);
comprobar(await ev(`JSON.stringify(${MIO}.cuenta)`) === '{"olvidado":1,"te_espera":3}', 'la cadena cuenta como un trabajo', await ev(`JSON.stringify(${MIO}.cuenta)`));
await ev(`${PT}.querySelector('summary .sis-chip').click()`); await hasta(`!!${PT}.querySelector('.ab-l')`, 3000);
comprobar(/4 PR encadenados: PR de a….*Del #1 al #4.*en main/.test(await texto('.ab-l')), 'y sale en una fila', (await texto('.ab-l'))?.slice(0, 120));
await ev(`${PT}.querySelector('[data-ab-det*="cadena"] > summary').click()`);
comprobar(await hasta(`${PT}.querySelectorAll('.ab-l .ab-l > li').length === 4`, 3000), 'que se despliega en sus piezas');

// Pedirlo: un agente en la carpeta del proyecto, con el encargo.
await pulsa('revisar');
let enc; for (let i = 0; i < 80 && !enc; i++) { await espera(100); try { enc = JSON.parse(fs.readFileSync(path.join(tmp, 'encargo.json'), 'utf8')); } catch {} }
comprobar(enc?.[0] === fs.realpathSync(repo) && /no fusiones, cierres/.test(enc[1]) && /revision_abierto/.test(enc[1]), 'el botón abre un agente con su encargo, y le dice que no decida');
comprobar(await hasta(`/La IA lo está revisando/.test(${PT}?.querySelector('.ab-rev')?.textContent)`, 5000), 'la página dice que está en ello', await texto('.ab-rev'));
comprobar((await post('revisar', {raiz: repo}))[1].ya === true, 'pedirlo dos veces no abre dos agentes');

// Lo que apunta el agente.
let [bien, t] = herramienta({sistema: 'prueba', grupos: [{grupo: 'listo', motivo: 'Van bien', ramas: ['c', 'd', 'vieja']}]});
comprobar(!bien && /c: va encima del PR #2/.test(t) && /vieja: sin un PR/.test(t), 'si no cuadra, el agente sabe por qué y no se apunta nada', t.replace(/\n/g, ' '));
[bien, t] = herramienta({sistema: 'prueba', resumen: 'He pasado las pruebas con la cadena entera.', grupos: [{grupo: 'listo', motivo: 'Las pruebas pasan con todos juntos', ramas: ['a', 'b', 'c', 'd']}]});
comprobar(bien && /Faltan 3/.test(t), 'puede apuntarlo por partes', t);
[bien, t] = herramienta({sistema: 'prueba', grupos: [{grupo: 'duda', motivo: 'Es de otra persona: ¿lo esperas?', ramas: ['pr:6']}, {grupo: 'sobra', motivo: 'Lo mismo ya va en el PR #1', ramas: ['repetido', 'vieja']}]});
comprobar(bien && /4 para fusionar, 1 con dudas y 2 que sobran/.test(t), 'y al acabar se cuenta', t);
comprobar(await hasta(`/Lo que dice la IA/.test(${PT}.querySelector('.ab-rev')?.textContent) && ${PT}.querySelectorAll('.ab-rev .gr').length === 3`, 5000), 'la página lo enseña en tres grupos', await texto('.ab-rev'));
await foto();
comprobar(hecho() === '', 'sin que se haya tocado nada en GitHub');

// Fusionar los listos: pregunta antes, y Cancelar no toca nada.
await pulsa('fusionar');
const dlg = await ev(`$('#dlg-abc').open && $('#abc-que').textContent`);
comprobar(/en main/.test(dlg) && /no tiene vuelta atrás/.test(dlg) && dlg.indexOf('#1') < dlg.indexOf('#2') && dlg.indexOf('#2') < dlg.indexOf('#3'), 'antes de fusionar dice dónde, qué riesgo tiene y en qué orden');
await ev(`$('#form-abc .cerrar').click()`); await espera(300);
comprobar(hecho() === '', 'cancelar no toca nada');
await pulsa('fusionar'); await ev(`$('#ok-abc').click()`);
comprobar(await hasta(`/Fusionando: \\d de 4/.test(${PT}.querySelector('.ab-rev')?.textContent)`, 5000), 'mientras fusiona dice cómo va', await texto('.ab-rev'));
comprobar(await hasta(`${MIO}?.fusion?.viva === false`, 25000) && hecho() === 'fusiona 1, base 2 main, fusiona 2, base 3 main, base 4 main, fusiona 4', 'los fusiona de abajo arriba, cada uno en main; el que falla no para a los que no dependen de él', hecho());
comprobar(await hasta(`/Fusionados 3 de 4.*#3.*una regla de la rama lo impide/.test(${PT}.querySelector('.ab-rev')?.textContent)`, 5000), 'y dice cuál no y por qué', await texto('.ab-rev'));
comprobar(await hasta(`['a', 'b', 'd'].every(k => ${MIO}.filas.find(f => f.clave === k)?.estado === 'terminado')`, 5000), 'lo fusionado pasa a Terminado');

// Cerrar los que sobran.
await pulsa('sobran'); await ev(`$('#ok-abc').click()`);
comprobar(await hasta(`!$('#dlg-abc').open && ['repetido', 'vieja'].every(k => ${MIO}.filas.find(f => f.clave === k)?.estado === 'terminado')`, 8000) && hecho().endsWith('cierra 5') && g('rev-parse', 'vieja') === sha.vieja, 'lo que sobra se cierra sin borrar su rama', hecho());

// Ni la IA ni nadie fusiona algo que no está entre los listos tal como se vio.
const r1 = await post('fusionar', {raiz: repo, claves: [{clave: 'pr:6', commit: 'b'.repeat(40)}]}), r2 = await post('fusionar', {raiz: repo, claves: [{clave: 'c', commit: 'otro'}]}), r3 = await post('fusionar', {raiz: '/', claves: []});
comprobar(r1[0] === 400 && r2[0] === 400 && r3[0] === 400 && hecho().endsWith('cierra 5'), 'el servidor se niega a fusionar lo que no está listo o ha cambiado', JSON.stringify([r1[1], r2[1]]));

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nLa revisión pasa');
ws.close();
cerrar(fallos ? 1 : 0);
