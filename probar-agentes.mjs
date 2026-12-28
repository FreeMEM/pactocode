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

const tmp = carpetaTemporal('agentes');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin');
fs.mkdirSync(datos); fs.mkdirSync(bin);
// Agentes de mentira: apuntan con qué los lanzaron y se quedan esperando, como uno de verdad.
for (const [n, v] of [['codex', 'CODEX_HOME'], ['gemini', 'GEMINI_CLI_HOME']])
  fs.writeFileSync(path.join(bin, n), `#!/bin/bash\nprintf '%s\\n' "$@" > "$PACTOCODE_BARRA.args"\necho "${v}=$${v}" >> "$PACTOCODE_BARRA.args"\necho "${n} de prueba"\nexec sleep 600\n`, {mode: 0o755});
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

// 1. Las consolas de Inicio, con el selector de agente.
await cdp('Page.navigate', {url: U + '/#inicio'});
await hasta(`document.getElementById('btn-cons') && !document.getElementById('btn-cons').hidden`, 15000);
await ev(`document.getElementById('btn-cons').click()`);
const ops = await hasta(`(() => { const s = document.querySelector('[data-cons-agente]'); return s && [...s.options].map(o => o.textContent + (o.disabled ? ' (apagado)' : '')); })()`, 10000);
comprobar(Array.isArray(ops) && ops.length === 3, 'el selector ofrece tres agentes', JSON.stringify(ops));
comprobar(!!ops && ops.some(o => o.startsWith('Codex CLI') && !o.includes('apagado')), 'Codex CLI está disponible (el de mentira está en el PATH)');
comprobar(/^\+ Claude Code( · |$)/.test(await ev(`document.querySelector('[data-cons-nueva]')?.textContent`) || ''), 'sin elegir nada, el botón abre Claude Code (con su cuenta detrás)');

// 2. Elegir Codex: el botón cambia y abre "Codex 1".
await ev(`(() => { const s = document.querySelector('[data-cons-agente]'); s.value = 'codex'; s.dispatchEvent(new Event('change', {bubbles: true})); })()`);
comprobar(!!await hasta(`/^\\+ Codex CLI( · |$)/.test(document.querySelector('[data-cons-nueva]')?.textContent || '')`, 5000), 'elegido Codex, el botón dice "+ Codex CLI"');
comprobar(!!await ev(`!!document.querySelector('[data-cons-conectar]')`), 'aparece "Conectar…" para Codex');
await ev(`document.querySelector('[data-cons-nueva]').click()`);
const tab = await hasta(`[...document.querySelectorAll('.cons-tab')].map(t => t.textContent).find(t => t.startsWith('Codex 1'))`, 15000);
comprobar(!!tab, 'se abre la consola "Codex 1"', tab || 'sin pestaña: ' + await ev(`[...document.querySelectorAll('.toast, #toast')].map(t => t.textContent).join(' | ')`));
const lista = await api('/api/terminales');
const cx = lista.find(t => t.orden === 'codex');
const args = cx ? await hasta(`true`, 1) && (() => { for (const f of fs.readdirSync(path.join(datos, 'barras'))) if (f.endsWith('.args')) return fs.readFileSync(path.join(datos, 'barras', f), 'utf8'); return ''; })() : '';
comprobar(args.includes('mcp_servers.pactocode.command='), 'Codex se lanza con el MCP de PactoCode', args.split('\n').slice(0, 2).join(' '));
comprobar(!!await hasta(`document.getElementById('cons-barra')?.textContent.includes('sin datos')`, 5000), 'la barra de la consola dice "sin datos" (Codex no da cuota)');

// 3. Conectar…: solo la vista previa.
await ev(`document.querySelector('[data-cons-conectar]').click()`);
const pre = await hasta(`document.querySelector('#dlg-conectar[open] pre')?.textContent`, 5000);
comprobar(!!pre && pre.includes('PermissionRequest') && pre.includes('pactocode-aviso.sh'), 'Conectar enseña antes los ganchos que añadiría', pre ? '' : 'sin diálogo');
await ev(`document.querySelector('#dlg-conectar [data-no]').click()`);
comprobar(await ev(`!document.querySelector('#dlg-conectar[open]')`), 'Cancelar cierra sin escribir nada');

// 4. Su gancho avisa: Te necesita y el estado "esperando".
const barra = fs.readlinkSync(path.join(datos, 'barras', `c${cx.id}.json`));
const sesion = '0199aa11-2222-4333-8444-555566667777';
await api('/api/aviso', {barra, evento: 'termina', mensaje: '', sesion});
comprobar(!!await hasta(`document.body.textContent.includes('Codex 1') && document.querySelector('.necesita')?.textContent.includes('ha terminado su turno')`, 6000), 'el aviso de Codex sale en Te necesita');
comprobar(!!await hasta(`fetch('/api/terminales').then(r => r.json()).then(l => l.find(t => t.orden === 'codex')?.estado === 'esperando')`, 6000, 300), 'su estado se deduce del aviso: esperando');
comprobar((await api('/api/aviso', {barra, evento: 'borra-todo'})).error === 'Evento desconocido.', 'un evento desconocido se rechaza');

// 5. Apagón: se cae todo y, al arrancar, la consola vuelve con su sesión guardada.
await hasta(`true`, 1);
let guardadas = [];
for (let i = 0; i < 30 && !guardadas.some(c => c.sesion === sesion); i++) { await espera(200); try { guardadas = JSON.parse(fs.readFileSync(path.join(datos, 'consolas.json'), 'utf8')); } catch {} }
comprobar(guardadas.some(c => c.orden === 'codex' && c.sesion === sesion), 'consolas.json guarda la consola de Codex con la sesión que dijo su gancho');
srv.kill('SIGKILL'); matar(); await espera(500);
srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});
let vuelta;
for (let i = 0; i < 60 && !vuelta; i++) { await espera(200); try { vuelta = (await api('/api/terminales')).find(t => t.orden === 'codex' && t.titulo === 'Codex 1'); } catch {} }
comprobar(!!vuelta, 'tras el apagón, "Codex 1" se reabre sola');

comprobar(!errores.length, 'sin errores de JavaScript', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} comprobaciones fallan` : '\nLos agentes pasan');
ws.close();
cerrar(fallos ? 1 : 0);
