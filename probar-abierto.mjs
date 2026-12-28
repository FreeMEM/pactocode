// Prueba en Chrome sin ventana la tarjeta "Abierto" de Inicio: por proyecto, una fila por trabajo con cómo está; cerrar lo
// terminado quita su rama y su carpeta (y nada más), se puede recuperar, y lo que perdería algo no se cierra sin decirlo.
// Arranca su propio PactoCode en un puerto libre, con datos temporales, un repositorio de git inventado y un gh de
// mentira: nunca llama a GitHub ni toca tus proyectos. Al acabar, lo cierra todo.
// Uso: node pactocode/probar-abierto.mjs [captura.png]   (antes: cargo build en app/). Sale con 0, 1 (falla) o 2 (no puede).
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

const tmp = carpetaTemporal('abierto');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), repo = path.join(tmp, 'repo');
for (const d of [datos, bin, repo, path.join(datos, 'modelos')]) fs.mkdirSync(d, {recursive: true});
// El proyecto: main y siete trabajos, cada uno en su carpeta, con fechas de hace meses.
const VIEJO = '2026-01-05T10:00:00Z', RIO = path.join(tmp, 'remoto.git');
const g = (dir, ...a) => execFileSync('git', ['-C', dir, '-c', 'user.name=p', '-c', 'user.email=p@p', ...a], {encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], env: {...process.env, GIT_AUTHOR_DATE: VIEJO, GIT_COMMITTER_DATE: VIEJO}}).trim();
execFileSync('git', ['init', '-q', '--bare', '-b', 'main', RIO]);
g(repo, 'init', '-q', '-b', 'main');
fs.writeFileSync(path.join(repo, '.gitignore'), '.env\n'); g(repo, 'add', '.'); g(repo, 'commit', '-q', '-m', 'uno');
g(repo, 'remote', 'add', 'origin', RIO); g(repo, 'push', '-q', '-u', 'origin', 'main'); g(repo, 'remote', 'set-head', 'origin', 'main');
const carpeta = r => path.join(tmp, 'wt-' + r), sha = {};
for (const r of ['hecho-uno', 'hecho-dos', 'con-secreto', 'aplastado', 'por-fusionar', 'olvidada', 'sin-futuro']) {
  g(repo, 'worktree', 'add', '-q', '-b', r, carpeta(r));
  fs.writeFileSync(path.join(carpeta(r), r + '.txt'), r); g(carpeta(r), 'add', '.'); g(carpeta(r), 'commit', '-q', '-m', 'Trabajo ' + r);
  sha[r] = g(repo, 'rev-parse', r);
}
for (const r of ['hecho-uno', 'hecho-dos', 'con-secreto']) g(repo, 'merge', '-q', '--no-ff', '-m', 'fusion', r);
g(repo, 'push', '-q', 'origin', 'main');
fs.writeFileSync(path.join(carpeta('con-secreto'), '.env'), 'CLAVE=1');
// Para PactoCode, origin es Prueba/repo en GitHub; ya no se vuelve a subir nada.
g(repo, 'remote', 'set-url', 'origin', 'git@github.com:Prueba/repo.git');
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba', fuente: {ruta: repo}},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}, null, 1));
const pr = (n, rama, estado, cabeza, mas = {}) => ({number: n, title: 'PR de ' + rama, author: {login: 'yo'}, headRefName: rama, headRefOid: cabeza, baseRefName: 'main', state: estado,
  isDraft: false, isCrossRepository: false, url: 'https://github.com/Prueba/repo/pull/' + n, reviewDecision: '', ...mas});
const PRS = [pr(1, 'aplastado', 'MERGED', sha.aplastado), pr(2, 'por-fusionar', 'OPEN', sha['por-fusionar']), pr(3, 'de-otra', 'OPEN', 'b'.repeat(40), {author: {login: 'otra'}})];
fs.writeFileSync(path.join(tmp, 'prs.json'), JSON.stringify(PRS));
fs.writeFileSync(path.join(bin, 'gh'), `#!${process.execPath}
const a = process.argv.slice(2), s = a.join(' ');
if (s.startsWith('auth status')) console.log('{"hosts":{"github.com":[{"state":"success","active":true,"login":"yo"}]}}');
else if (s.startsWith('pr list') && s.includes('--state all') && a[a.indexOf('-R') + 1] === 'Prueba/repo') console.log(JSON.stringify(JSON.parse(require('fs').readFileSync(${JSON.stringify(path.join(tmp, 'prs.json'))})).slice(0, +a[a.indexOf('--limit') + 1])));
else if (/^(pr|issue|run) list/.test(s)) console.log('[]');
else { console.error('gh de prueba: no sé ' + s); process.exit(1); }
`, {mode: 0o755});

// Un Claude Code de mentira que solo deja escrito dónde se abrió y con qué encargo.
fs.writeFileSync(path.join(bin, 'claude'), `#!${process.execPath}\nrequire('fs').writeFileSync(${JSON.stringify(path.join(tmp, 'abierto-en.json'))}, JSON.stringify([process.cwd(), process.argv.slice(2).join(' ')])); setInterval(() => {}, 1000);\n`, {mode: 0o755});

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

const T = `document.querySelector('#inicio .abierto')`;
// PactoCode sale también como proyecto (su código está en esta máquina): todo se mira y se pulsa solo en el inventado.
const MIO = `S.abierto?.proyectos.find(p => p.raiz === ${JSON.stringify(repo)})`, P = `[data-ab-det="${repo}"]`, PT = `document.querySelector('#inicio .ab-p${P}')`;
const estados = `Object.fromEntries((${MIO}?.filas || []).map(f => [f.clave, f.estado]))`;
const existe = r => fs.existsSync(carpeta(r)), rama = r => { try { return g(repo, 'rev-parse', '--verify', '-q', 'refs/heads/' + r); } catch { return null; } };
const pulsa = sel => ev(`(() => { const b = document.querySelector(${JSON.stringify(sel)}); if (!b) return false; b.click(); return true; })()`);
const boton = (ab, clave) => `[data-ab="${ab}"][data-raiz="${repo}"][data-clave="${clave}"]`, TODO = `[data-ab="cerrar-todo"][data-raiz="${repo}"]`;

await cdp('Emulation.setDeviceMetricsOverride', {width: 1280, height: 1500, deviceScaleFactor: 1, mobile: false});
await cdp('Page.navigate', {url: U + '/#abierto'});
// Lo aplastado solo se sabe terminado cuando llega GitHub, que se lee detrás.
const e1 = await hasta(`${MIO}?.filas.some(f => f.clave === 'aplastado' && f.estado === 'terminado') && ${estados}`, 20000);
comprobar(JSON.stringify(e1 && [e1['hecho-uno'], e1.aplastado, e1['por-fusionar'], e1.olvidada, e1['pr:3']]) === JSON.stringify(['terminado', 'terminado', 'te_espera', 'olvidado', 'te_espera']), 'cada trabajo sale como está', JSON.stringify(e1));
comprobar(await hasta(`/^Pruebarepo2 te esperan2 olvidados4 terminados/.test(${PT}?.querySelector('summary')?.textContent.replace(/\\s*\\n\\s*/g, ' '))`, 3000), 'el proyecto separa lo vivo de lo terminado', await ev(`${PT}?.querySelector('summary')?.textContent`));
comprobar(await ev(`${PT}.open`) === false, 'los proyectos salen plegados');
await ev(`${PT}.querySelector('summary .sis-chip').click()`);
comprobar(await hasta(`!!${PT}.querySelector('.ab-l')`, 3000), 'al desplegarlo se ven sus trabajos');
await ev(`${PT}.querySelector('[data-ab-det$="|terminado"] > summary').click()`);
comprobar(await hasta(`/se perdería algo que git ignora: \\.env/.test(${T}.textContent)`, 3000), 'lo que perdería un .env dice por qué no se cierra');
if (process.argv[2]) fs.writeFileSync(process.argv[2], Buffer.from((await cdp('Page.captureScreenshot', {format: 'png', captureBeyondViewport: true})).result.data, 'base64'));

// Apuntar a quién espera.
await pulsa(boton('apuntar', 'por-fusionar'));
comprobar(await ev(`$('#dlg-ab').open && getComputedStyle($('#ab-quien')).display === 'none'`), 'Apuntar abre su ventana, sin preguntar a quién hasta que haga falta');
await ev(`(() => { const f = $('#form-ab'); f.querySelector('[value=espera]').click(); f.quien.value = 'Ana'; f.motivo.value = 'que lo pruebe'; f.querySelector('[value=guardar]').click(); })()`);
comprobar(await hasta(`!$('#dlg-ab').open && /espera a Ana · que lo pruebe/.test(${T}.textContent)`, 5000), 'lo apuntado sale en su fila');
// Dar por terminado no borra nada.
await pulsa(boton('apuntar', 'sin-futuro'));
await ev(`(() => { const f = $('#form-ab'); f.querySelector('[value=descartado]').click(); f.querySelector('[value=guardar]').click(); })()`);
comprobar(await hasta(`${estados}['sin-futuro'] === 'terminado'`, 5000) && existe('sin-futuro') && rama('sin-futuro') === sha['sin-futuro'], 'dar por terminado lo pasa a Terminado sin borrar nada');

// Cerrar todo lo terminado: pregunta antes, y Cancelar no toca nada.
await pulsa(TODO);
const txt = await ev(`$('#dlg-abc').open && $('#abc-que').textContent`);
comprobar(/4 ramas y 4 carpetas/.test(txt) && /por terminado/.test(txt) && !/con-secreto/.test(txt), 'antes de cerrar dice cuántas y cuáles', JSON.stringify(txt?.slice(0, 160)));
if (process.argv[3]) fs.writeFileSync(process.argv[3], Buffer.from((await cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
await ev(`$('#form-abc .cerrar').click()`); await espera(200);
comprobar(existe('hecho-uno') && rama('hecho-uno') === sha['hecho-uno'], 'cancelar no toca nada');
await pulsa(TODO); await ev(`$('#ok-abc').click()`);
comprobar(await hasta(`!$('#dlg-abc').open`, 10000) !== null, 'al aceptar, cierra');
const idas = ['hecho-uno', 'hecho-dos', 'aplastado', 'sin-futuro'], siguen = ['con-secreto', 'por-fusionar', 'olvidada'];
comprobar(idas.every(r => !existe(r) && !rama(r)), 'lo terminado ya no está', idas.filter(r => existe(r) || rama(r)).join(', '));
comprobar(siguen.every(r => existe(r) && rama(r) === sha[r]) && g(repo, 'status', '--porcelain') === '', 'lo demás sigue igual');

// Recuperar, y cerrar aceptando la pérdida.
await ev(`${T}.querySelector('[data-ab-det="cerradas"] > summary').click()`);
await hasta(`!!document.querySelector('[data-ab="recuperar"][data-rama="sin-futuro"]')`, 3000);
await pulsa('[data-ab="recuperar"][data-rama="sin-futuro"]');
for (let i = 0; i < 50 && !rama('sin-futuro'); i++) await espera(100);
comprobar(rama('sin-futuro') === sha['sin-futuro'], 'lo cerrado se recupera en su commit, aunque no estuviera en main');
await pulsa(boton('cerrar', 'con-secreto'));
comprobar(/no se puede recuperar/.test(await ev(`$('#abc-que').textContent`)) && /\.env/.test(await ev(`$('#abc-que').textContent`)), 'cerrar igualmente avisa de lo que se pierde');
await ev(`$('#ok-abc').click()`); await hasta(`!$('#dlg-abc').open`, 10000);
comprobar(!existe('con-secreto') && !rama('con-secreto'), 'y, aceptado, lo cierra');

// Retomar abre el agente en la carpeta de ese trabajo, con el encargo de contar qué le falta.
await pulsa(boton('retomar', 'olvidada'));
let donde; for (let i = 0; i < 80 && !donde; i++) { await espera(100); try { donde = JSON.parse(fs.readFileSync(path.join(tmp, 'abierto-en.json'), 'utf8')); } catch {} }
comprobar(donde?.[0] === fs.realpathSync(carpeta('olvidada')) && /Retoma este trabajo: la rama olvidada/.test(donde[1]), 'Retomar abre el agente en su carpeta, con su encargo', donde ? donde[0] : 'no se abrió');
await ev(`location.hash = '#abierto'`); await espera(300);

// La orden de fuera no se salta nada: una rama viva o una carpeta que PactoCode no conoce.
const post = (que, c) => ev(`fetch('/api/abierto/${que}', {method: 'POST', headers: {'Content-Type': 'application/json'}, body: ${JSON.stringify(JSON.stringify(c))}}).then(async r => [r.status, await r.json()])`);
const r1 = await post('cerrar', {raiz: repo, claves: [{clave: 'olvidada', sha: sha.olvidada}]}), r2 = await post('cerrar', {raiz: '/', claves: [{clave: 'x', sha: 'y'}]});
comprobar(r1[1].cerradas?.length === 0 && r2[0] === 400 && existe('olvidada'), 'el servidor se niega a cerrar lo que no ha terminado o no conoce', JSON.stringify([r1[1].no, r2]));
comprobar(await ev(`document.querySelector('[data-ab-auto]').checked`) === false, 'cerrar solo viene apagado');
// Al abrir otra tarea, avisa de lo que hay a medias.
await ev(`pedirTarea('prueba')`);
comprobar(await ev(`!$('#tarea-abiertos').hidden && /ya tiene \\d+ trabajos? sin terminar/.test($('#tarea-abiertos').textContent)`), 'al abrir una tarea, dice lo que ya hay a medias', await ev(`$('#tarea-abiertos').textContent.slice(0, 70)`));

// Se encuentra desde cualquier sitio: el botón de arriba y la línea del mapa de cada proyecto, que abren el suyo desplegado.
await ev(`document.querySelectorAll('dialog[open]').forEach(d => d.close())`);
await ev(`location.hash = '#inicio'`);
comprobar(await hasta(`/sin terminar/.test(document.querySelector('#inicio .ab-res')?.textContent) && !${T}`, 3000), 'Inicio lo resume arriba, con su enlace');
await ev(`S.abOpen = {}; location.hash = '#prueba/recorridos/m'`);
comprobar(await hasta(`$('#btn-abierto').offsetHeight > 0 && +$('#btn-abierto .n')?.textContent > 0 && /trabajos? sin terminar/.test($('#que-ab')?.textContent)`, 3000), 'desde el mapa de un proyecto se ve cuánto hay abierto', await ev(`$('#btn-abierto').textContent + ' / ' + $('#que-ab')?.textContent`));
await ev(`$('#que-ab a').click()`);
comprobar(await hasta(`location.hash === '#abierto' && $('#btn-abierto').getAttribute('aria-current') === 'page' && document.querySelector('#inicio .ab-p')?.dataset.abDet === ${JSON.stringify(repo)} && ${PT}.open`, 3000), 'y lleva a su proyecto, el primero y desplegado');

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nAbierto pasa');
ws.close();
cerrar(fallos ? 1 : 0);
