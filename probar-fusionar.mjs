// Prueba en Chrome sin ventana fusionar un PR con un botón (cambio fusionar-con-boton): en Revisar, un cambio que es un
// PR sin pruebas automáticas ofrece "Aprobar y fusionar el PR #99"; tras escribir el número, PactoCode lo fusiona con
// `gh pr merge --merge --match-head-commit`, el cambio pasa a Aplicado, su problema a arreglado y queda en
// fusiones.jsonl. Un PR que cambió desde que se vio no se fusiona, y el servidor exige el número escrito. La cuenta activa
// de gh ve el repositorio y no puede fusionar en él: se fusiona con la otra, que sí puede.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal, un
// proyecto de prueba y un gh de mentira delante en el PATH: nunca llama a GitHub. Al acabar, lo cierra todo.
// Uso: node pactocode/probar-fusionar.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = carpetaTemporal('fusionar');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), repo = path.join(tmp, 'repo');
for (const d of [datos, bin, repo, path.join(datos, 'modelos')]) fs.mkdirSync(d, {recursive: true});
// El proyecto: un repo de git cuyo origin es Prueba/repo, y su modelo con un cambio que es el PR #99.
execFileSync('git', ['-C', repo, 'init', '-q']);
execFileSync('git', ['-C', repo, 'remote', 'add', 'origin', 'git@github.com:Prueba/repo.git']);
const A = 'a'.repeat(40), B = 'b'.repeat(40), C = 'c'.repeat(40), F = 'f'.repeat(40);
const PROBLEMA = 'Algo que el PR #99 arregla';
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba', fuente: {ruta: repo}},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [],
  hallazgos: [{frase: PROBLEMA, gravedad: 'baja', tipo: 'flujo', piezas: ['p'], estado: 'abierto'}],
  cambios: [{id: 'pr99', titulo: 'El PR 99', estado: 'propuesto', pr: 'Prueba/repo#99', ref: 'rama99 · aaaaaaa', resumen: 'Un PR de prueba.', hallazgos: [PROBLEMA]},
    // Revisado en un commit anterior al que tiene ahora (#98 está en B): debe decir que hay commits nuevos.
    {id: 'pr98', titulo: 'El PR 98', estado: 'propuesto', pr: 'Prueba/repo#98', ref: 'rama98 · ddddddd', resumen: 'Otro PR de prueba.'}],
}, null, 1));
// gh de mentira: dos PR abiertos sin pruebas (#99 en A, #98 en B, pero GitHub dice que #98 ya está en C) y apunta cada
// fusión en merges.txt. De las dos cuentas, la activa ("otra") no puede fusionar, y a la que puede GitHub no le deja con
// #97, por otra cosa.
const PRS = JSON.stringify([99, 98].map(n => ({number: n, title: 'PR ' + n, author: {login: 'yo'}, headRefName: 'rama' + n, headRefOid: n === 99 ? A : B,
  baseRefName: 'main', createdAt: '2026-12-19T10:00:00Z', updatedAt: '2026-12-19T10:00:00Z', isDraft: false, url: 'https://github.com/Prueba/repo/pull/' + n,
  reviewDecision: '', files: [{path: 'a.txt'}], statusCheckRollup: []})));
const vista = (n, cabeza) => JSON.stringify({state: 'OPEN', isDraft: false, mergeable: 'MERGEABLE', headRefOid: cabeza, statusCheckRollup: [], baseRefName: 'main', title: 'PR ' + n});
fs.writeFileSync(path.join(bin, 'gh'), `#!/bin/bash
a="$*"
case "$a" in
  "auth status"*) echo '{"hosts":{"github.com":[{"state":"success","active":true,"login":"otra"},{"state":"success","active":false,"login":"yo"}]}}' ;;
  "auth token -u yo") echo llave-de-yo ;;
  "pr list"*"--state open"*) echo '${PRS}' ;;
  "pr list"*|"issue list"*|"run list"*) echo '[]' ;;
  "pr view 99"*mergeCommit*) echo '{"state":"MERGED","mergeCommit":{"oid":"${F}"}}' ;;
  "pr view 99"*) echo '${vista(99, A)}' ;;
  "pr view 98"*) echo '${vista(98, C)}' ;;
  "pr view 97"*) echo '${vista(97, A)}' ;;
  "pr merge"*)
    if [ "$GH_TOKEN" != llave-de-yo ]; then echo 'GraphQL: otra does not have the correct permissions to execute \`MergePullRequest\` (mergePullRequest)' >&2; exit 1; fi
    if [ "$3" = 97 ]; then echo 'GraphQL: Base branch was modified. Review and try the merge again. (mergePullRequest)' >&2; exit 1; fi
    echo "$a" >> "${path.join(tmp, 'merges.txt')}" ;;
  "pr diff"*) echo '' ;;
  *) echo "gh de prueba: no sé $a" >&2; exit 1 ;;
esac
`, {mode: 0o755});
const merges = () => { try { return fs.readFileSync(path.join(tmp, 'merges.txt'), 'utf8').trim().split('\n').filter(Boolean); } catch { return []; } };

const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, GH_TOKEN: '', PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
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

// 1. El servidor no fusiona sin el número escrito, ni un PR que cambió desde que se vio.
let r = await api('/api/fusionar', {sis: 'prueba', repo: 'Prueba/repo', numero: 99, cabeza: A, confirma: '9'});
comprobar(r.status === 400 && merges().length === 0, 'sin escribir 99, el servidor no fusiona', `${r.status} ${r.error || ''}`);
r = await api('/api/fusionar', {sis: 'prueba', repo: 'Prueba/repo', numero: 98, cabeza: B, confirma: '98'});
comprobar(r.status === 409 && /ha cambiado/.test(r.error || '') && merges().length === 0, 'el PR #98 cambió desde que se vio: no se fusiona', r.error);

r = await api('/api/fusionar', {sis: 'prueba', repo: 'Prueba/repo', numero: 97, cabeza: A, confirma: '97'});
comprobar(r.status === 409 && /Base branch was modified/.test(r.error || '') && merges().length === 0, 'si la cuenta que puede no lo consigue, dice por qué', r.error);

r = await fetch(U + '/api/fusionar', {method: 'POST', headers: {'Content-Type': 'application/json', Origin: U, 'x-pactocode-aparato': 'movil'},
  body: JSON.stringify({sis: 'prueba', repo: 'Prueba/repo', numero: 99, cabeza: A, confirma: '99'})});
comprobar(r.status === 403 && merges().length === 0, 'desde un aparato vinculado (el móvil) no se fusiona', String(r.status));

// 2. GitHub: un PR ya revisado lleva a su revisión; uno con commits nuevos desde ella ofrece revisarlo de nuevo.
await cdp('Page.navigate', {url: U + '/#prueba/github/m'});
await hasta(`!!document.querySelector('[data-gh="Prueba/repo#99"]')`, 15000);
await ev(`document.querySelector('[data-gh="Prueba/repo#99"]').click()`);
const b99 = await hasta(`(() => { const l = [...document.querySelectorAll('.botones .b')].map(b => (b.classList.contains('prim') ? '*' : '') + b.textContent.trim()); return l.includes('*Ver la revisión') && l; })()`, 5000);
comprobar(!!b99 && b99.includes('Revisarlo de nuevo') && !b99.some(t => t.includes('Pedir al agente que lo revise')), '#99 revisado: "Ver la revisión" principal, sin pedir otra igual', JSON.stringify(b99));
comprobar(!!await ev(`document.body.textContent.includes('Ya lo ha revisado el agente')`), '#99 dice que ya lo ha revisado el agente');
await ev(`document.querySelector('[data-gh="Prueba/repo#98"]').click()`);
const b98 = await hasta(`(() => { const l = [...document.querySelectorAll('.botones .b')].map(b => (b.classList.contains('prim') ? '*' : '') + b.textContent.trim()); return l.includes('*Revisarlo de nuevo') && l; })()`, 5000);
comprobar(!!b98, '#98 con commits nuevos: "Revisarlo de nuevo" principal', JSON.stringify(b98));
comprobar(!!await ev(`document.body.textContent.includes('ddddddd → bbbbbbb')`), '#98 dice de qué commit a cuál ha cambiado');

// 3. Revisar: el cambio que es el PR #99 ofrece fusionarlo, aunque no tenga pruebas automáticas.
await cdp('Page.navigate', {url: U + '/#prueba/cambios/m'});
const boton = await hasta(`[...document.querySelectorAll('[data-act="gh-aprobar"]')].map(b => b.textContent).find(t => t.includes('#99'))`, 15000);
comprobar(boton === 'Aprobar y fusionar el PR #99', 'Revisar ofrece "Aprobar y fusionar el PR #99"', boton);
comprobar(!!await ev(`document.body.textContent.includes('no tiene pruebas automáticas')`), 'dice que el repo no tiene pruebas automáticas, sin bloquear');
comprobar(!await ev(`!!document.querySelector('[data-act="voto"][data-id="aprobar"]')`), 'no ofrece a la vez "Aprobar y que el agente lo aplique"');

// 4. Pulsar, escribir el número y fusionar.
await ev(`document.querySelector('[data-act="gh-aprobar"]').click()`);
await hasta(`!!document.querySelector('#form-aprobar input')`, 5000);
comprobar(!!await ev(`document.querySelector('#form-aprobar [type=submit]').disabled`), 'sin escribir el número, "Fusionar" está apagado');
await ev(`(() => { const i = document.querySelector('#form-aprobar input'); i.value = '99'; i.dispatchEvent(new Event('input', {bubbles: true})); })()`);
comprobar(!await ev(`document.querySelector('#form-aprobar [type=submit]').disabled`), 'con 99 escrito, "Fusionar" se enciende');
await ev(`document.querySelector('#form-aprobar [type=submit]').click()`);
for (let i = 0; i < 50 && !merges().length; i++) await espera(100);
comprobar(merges().length === 1 && merges()[0] === `pr merge 99 -R Prueba/repo --merge --match-head-commit ${A}`, 'la cuenta activa no puede y fusiona la otra: gh pr merge con commit de fusión y el commit que se vio', merges().join(' | '));
const aplicado = await hasta(`(() => { const m = MOD.prueba; return m?.cambios.find(c => c.id === 'pr99')?.estado === 'aplicado'; })()`, 10000);
const mo = modelo();
comprobar(!!aplicado && mo.cambios[0].estado === 'aplicado', 'el cambio queda Aplicado en el modelo y en la pantalla');
comprobar(mo.hallazgos[0].estado === 'arreglado', 'su problema queda arreglado');
let reg = []; try { reg = fs.readFileSync(path.join(datos, 'fusiones.jsonl'), 'utf8').trim().split('\n').map(l => JSON.parse(l)); } catch {}
comprobar(reg.length === 1 && reg[0].pr === 'Prueba/repo#99' && reg[0].commit === F && reg[0].cabeza === A, 'queda en fusiones.jsonl con su commit', JSON.stringify(reg));
comprobar(!!await hasta(`document.querySelector('.toast, #toast')?.textContent.includes('Fusionado #99')`, 3000), 'avisa "Fusionado #99"');

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nFusionar pasa');
ws.close();
cerrar(fallos ? 1 : 0);
