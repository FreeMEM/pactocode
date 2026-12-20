// Prueba la lista blanca del modo desatendido (permisos.rs) de punta a punta: una consola de verdad (un Claude Code de
// mentira), el gancho de verdad (pactocode-aviso.sh permiso|antes) y lo que enseña Inicio en Chrome sin ventana: con el
// modo apagado no decide nada; encendido, permite editar el repositorio y pasar las pruebas, niega subir a la rama
// principal y borrar, y deja parado lo demás; "Conectar…" desde la tarjeta pone los ganchos, y al volver el resumen
// cuenta lo negado y lo parado. Arranca su propio PactoCode con una carpeta personal (HOME) y de datos temporales.
// Uso: node pactocode/probar-permisos.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
import {spawn, execFileSync} from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import net from 'node:net';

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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pactocode-permisos-'));
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), casa = path.join(tmp, 'casa'), repo = path.join(casa, 'repo');
for (const d of [datos, bin, path.join(datos, 'modelos'), repo]) fs.mkdirSync(d, {recursive: true});
// El repositorio de la consola, en una rama de trabajo y sin commits.
execFileSync('git', ['init', '-q', '-b', 'tarea/x', repo]);
fs.writeFileSync(path.join(repo, 'a.rs'), 'fn main() {}\n');
// Un Claude Code de mentira: la consola se abre con él y se queda esperando.
fs.writeFileSync(path.join(bin, 'claude'), '#!/bin/bash\nexec sleep 600\n', {mode: 0o755});
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba', fuente: {ruta: repo}},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}, null, 1));
// Sin GitHub: un gh que no sabe nada.
fs.writeFileSync(path.join(bin, 'gh'), '#!/bin/bash\necho "gh de prueba" >&2; exit 1\n', {mode: 0o755});
const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, HOME: casa, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
const srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});
const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  setTimeout(() => { fs.rmSync(tmp, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500);
};
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });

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
const estado = () => fetch(U + '/api/desatendido').then(r => r.json());
const MOVIL = {'Content-Type': 'application/json', Origin: U, 'x-pactocode-aparato': 'movil'};


const SCRIPT = path.join(DIR, 'app/escritorio/avisos/pactocode-aviso.sh');
const gancho = (barra, args, entrada) => execFileSync('bash', [SCRIPT, ...args], {input: JSON.stringify(entrada),
  env: {...process.env, PACTOCODE_BARRA: barra, PACTOCODE_PUERTO: String(PUERTO)}}).toString().trim();
const json = t => { try { return JSON.parse(t); } catch { return null; } };

// Una consola de Claude Code (de mentira) en el repositorio.
const c = await api('/api/terminal/abrir', {sis: 'prueba', que: 'claude'});
comprobar(c.id != null, 'se abre una consola del proyecto', c.error || '');
const barra = fs.readlinkSync(path.join(datos, 'barras', `c${c.id}.json`));
const editar = {tool_name: 'Edit', tool_input: {file_path: path.join(repo, 'a.rs')}, cwd: repo};

// 1. Apagado: el gancho no decide nada, ni pregunta a PactoCode (no hay marca de encendido en la carpeta de datos).
comprobar(gancho(barra, ['permiso', 'claude'], editar) === '', 'apagado, el gancho no decide nada');
comprobar(!fs.existsSync(path.join(datos, 'desatendido.encendido')), 'apagado, no hay marca de encendido');
const avisos = () => fetch(U + '/api/avisos').then(r => r.json());
// Codex: su único gancho de permiso avisa a "Te necesita" cuando nadie decide.
gancho(barra, ['permiso', 'codex'], {tool_name: 'Bash', tool_input: {command: 'curl https://ejemplo.org'}, cwd: repo});
comprobar((await avisos()).some(a => a.id === c.id || a.consola === c.id), 'Codex, apagado: el permiso sale en Te necesita', JSON.stringify(await avisos()));
gancho(barra, ['sigue'], {});

// 2. Encendido: permite, niega o deja parado.
await api('/api/desatendido', {activo: true});
const p1 = json(gancho(barra, ['permiso', 'claude'], editar));
comprobar(p1?.hookSpecificOutput?.decision?.behavior === 'allow', 'editar un fichero del repositorio: permitido', JSON.stringify(p1));
const p2 = json(gancho(barra, ['antes', 'claude'], {tool_name: 'Bash', tool_input: {command: 'git push origin main'}, cwd: repo}));
comprobar(p2?.hookSpecificOutput?.permissionDecision === 'deny', 'subir a la rama principal: negado', JSON.stringify(p2));
comprobar(gancho(barra, ['antes', 'claude'], {tool_name: 'Bash', tool_input: {command: 'cargo test'}, cwd: repo}) === '', 'antes de una orden permitida, PreToolUse no dice nada');
comprobar(gancho(barra, ['permiso', 'claude'], {tool_name: 'Bash', tool_input: {command: 'curl https://ejemplo.org'}, cwd: repo}) === '', 'lo que no está en la lista: se queda parado');
comprobar(fs.existsSync(path.join(datos, 'desatendido.encendido')), 'encendido, está la marca en la carpeta de datos');
const p3 = json(gancho(barra, ['permiso', 'codex'], {tool_name: 'Bash', tool_input: {command: ['bash', '-lc', 'cargo test 2>&1 | tail -5']}, cwd: repo}));
comprobar(p3?.hookSpecificOutput?.decision?.behavior === 'allow', 'Codex: pasar las pruebas, permitido', JSON.stringify(p3));
comprobar(!(await avisos()).length, 'Codex: lo que decide la lista blanca no sale en Te necesita', JSON.stringify(await avisos()));
const p4 = json(gancho(barra, ['antes', 'gemini'], {tool_name: 'run_shell_command', tool_input: {command: 'rm -rf a.rs'}, cwd: repo}));
comprobar(p4?.decision === 'deny' && /Borrar/.test(p4.reason), 'Gemini: borrar, negado', JSON.stringify(p4));
comprobar(gancho(path.join(tmp, 'otra.json'), ['permiso', 'claude'], editar) === '', 'una consola que no es de PactoCode: nada');
const est = await estado();
comprobar(est.permisos?.permitidos === 2 && est.permisos.negados.length === 2 && est.permisos.parados.length === 1, 'se apunta lo decidido', JSON.stringify(est.permisos));

// 3. Inicio: lo decidido, y la consola sin lista blanca con su "Conectar…".
await cdp('Page.navigate', {url: U + '/'});
const tarjeta = await hasta(`document.querySelector('.tarjeta.desat')?.innerText`, 8000);
comprobar(/dio 2 permisos/.test(tarjeta || '') && /git push origin main/.test(tarjeta || '') && /curl/.test(tarjeta || ''), 'Inicio cuenta lo permitido, lo negado y lo parado', (tarjeta || '').slice(0, 200));
if (process.env.CAPTURA) { await ev(`document.querySelector('.tarjeta.desat').scrollIntoView()`); fs.writeFileSync(process.env.CAPTURA, Buffer.from((await cdp('Page.captureScreenshot')).result.data, 'base64')); }
comprobar(est.sin_lista?.length === 1 && est.sin_lista[0].agente === 'claude', 'la consola de Claude sin ganchos sale en "sin lista blanca"', JSON.stringify(est.sin_lista));
await ev(`document.querySelector('[data-des-conectar]')?.click()`);
const dlg = await hasta(`document.querySelector('#dlg-conectar[open]')?.innerText`, 5000);
comprobar(/lista blanca/.test(dlg || '') && /permiso claude/.test(dlg || ''), 'Conectar enseña los ganchos antes de escribirlos');
await ev(`document.querySelector('#dlg-conectar [data-ok]').click()`);
const ajustes = await (async () => { for (let i = 0; i < 50; i++) { try { return JSON.parse(fs.readFileSync(path.join(casa, '.claude', 'settings.json'), 'utf8')); } catch { await espera(100); } } })();
comprobar(['PermissionRequest', 'PreToolUse', 'Notification', 'Stop', 'UserPromptSubmit'].every(k => ajustes?.hooks?.[k]?.length === 1), 'Conectar escribe los cinco ganchos de Claude Code');
comprobar(await hasta(`!document.querySelector('[data-des-conectar]')`, 5000), 'tras conectar, la tarjeta ya no lo pide');

// 4. Al volver: el resumen trae lo negado y lo parado; con el modo apagado no se apunta nada más.
await api('/api/desatendido', {activo: false});
gancho(barra, ['permiso', 'claude'], editar);
const fin = await estado();
comprobar(fin.ultima?.permisos?.permitidos === 2, 'el resumen guarda los permisos de la sesión', JSON.stringify(fin.ultima?.permisos));
const resumen = await hasta(`(t => /Mientras no estabas/.test(t) && t)(document.querySelector('.tarjeta.desat')?.innerText || '')`, 8000);
comprobar(/esperando tu permiso/.test(resumen || '') && /nunca se hacen sin ti/.test(resumen || ''), '"Mientras no estabas" cuenta lo negado y lo parado');
comprobar(!errores.length, 'sin errores en la página', errores.join(' | '));

await api('/api/terminal/cerrar', {id: c.id});
console.log(fallos ? `${fallos} comprobaciones fallan` : 'todo bien');
cerrar(fallos ? 1 : 0);
