// Prueba en Chrome sin ventana el modo desatendido (desatendido.rs): el botón de la barra lo enciende y lo apaga, Inicio
// dice por qué está encendido y, al volver, qué pasó mientras no estabas; el móvil lo enciende pero no cambia los
// ajustes ni cuenta como estar delante; el horario lo enciende solo, y apagarlo a mano dentro de la franja aguanta.
// Arranca su propio PactoCode (app/target/debug/pactocode) en un puerto libre, con una carpeta de datos temporal y sin
// GitHub. Al acabar, lo cierra todo. Tarda un minuto: el servidor mira el horario cada 20 s.
// Uso: node pactocode/probar-desatendido.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pactocode-desatendido-'));
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin');
for (const d of [datos, bin, path.join(datos, 'modelos')]) fs.mkdirSync(d, {recursive: true});
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba'},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}, null, 1));
// Un codex de mentira que enseña lo que le escriben (sin eco del terminal) y lo apunta.
const oido = path.join(tmp, 'oido');
fs.writeFileSync(path.join(bin, 'codex'), `#!/bin/bash
stty -echo
echo "codex de prueba"
while IFS= read -r l; do printf '%s\\n' "$l" >> "${oido}"; done
`, {mode: 0o755});
// Sin GitHub: un gh que no sabe nada.
fs.writeFileSync(path.join(bin, 'gh'), '#!/bin/bash\necho "gh de prueba" >&2; exit 1\n', {mode: 0o755});
// Una sesión gráfica sin bloquear: si no, el resultado dependería de si la pantalla de verdad está bloqueada.
fs.writeFileSync(path.join(bin, 'loginctl'), '#!/bin/bash\nif [ "$1" = list-sessions ]; then echo "1 1000 $USER seat0"; else printf "Type=wayland\\nRemote=no\\nLockedHint=no\\n"; fi\n', {mode: 0o755});
const libre = () => new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const PUERTO = await libre(), U = `http://127.0.0.1:${PUERTO}`;
const entorno = {...process.env, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR};
const srv = spawn(EXE, ['--servidor'], {env: entorno, stdio: 'ignore'});
const perfil = path.join(tmp, 'chrome');
const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${perfil}`, '--no-first-run', '--no-default-browser-check', 'about:blank'], {stdio: 'ignore'});
const cerrar = code => {
  try { chrome.kill(); } catch {}
  try { srv.kill(); } catch {}
  for (const p of fs.readdirSync('/proc').filter(p => /^\d+$/.test(p))) {
    try { if (+p !== process.pid && fs.readFileSync(`/proc/${p}/environ`, 'latin1').split('\0').includes('PACTOCODE_DATOS=' + datos)) process.kill(+p, 'SIGKILL'); } catch {}
  }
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

// 1. Apagado al empezar; el botón lo dice.
let d = await estado();
comprobar(d.activo === false && d.ajustes?.solo === false && d.ajustes?.minutos === 15 && d.ajustes?.tope === 80, 'empieza apagado, sin encenderse solo, con 15 minutos y tope del 80 %', JSON.stringify(d.ajustes));
await cdp('Page.navigate', {url: U + '/#inicio'});
const txt = await hasta(`(() => { const b = document.querySelector('#btn-desat'); return b && !b.hidden && b.textContent; })()`, 15000);
comprobar(txt === 'Desatendido: no', 'el botón de la barra dice "Desatendido: no"', txt);

// 2. Encenderlo con el botón: Inicio dice desde cuándo y por qué.
await ev(`document.querySelector('#btn-desat').click()`);
const tarjeta = await hasta(`document.querySelector('.tarjeta.desat')?.textContent`, 5000);
comprobar(/encendido/.test(tarjeta || '') && /lo encendiste tú/.test(tarjeta || ''), 'encendido a mano: Inicio lo dice', (tarjeta || '').slice(0, 120));
comprobar(!!await ev(`document.querySelector('#btn-desat').classList.contains('on')`), 'el botón queda marcado');
d = await estado();
comprobar(d.activo && d.motivo === 'manual', 'el servidor lo tiene encendido a mano', d.motivo);

// 3. Mientras, un agente cierra una petición.
const p = await api('/api/peticion', {sis: 'prueba', tipo: 'estudiar', texto: 'Estudia algo de prueba'});
await espera(1100);
await api('/api/resolver', {id: p.id, respuesta: 'Hecho: lo he estudiado.'});

// 4. Volver: "Ya estoy aquí" lo apaga y aparece "Mientras no estabas" con la petición cerrada.
await espera(1100);
await ev(`document.querySelector('[data-des-apagar]').click()`);
const resumen = await hasta(`(() => { const t = document.querySelector('.tarjeta.desat')?.textContent || ''; return /Mientras no estabas/.test(t) && t; })()`, 5000);
comprobar(!!resumen && resumen.includes('Estudia algo de prueba') && resumen.includes('lo he estudiado'), 'al volver, "Mientras no estabas" trae lo que cerraron los agentes', (resumen || '').slice(0, 160));
comprobar(!!await hasta(`document.querySelector('#toast')?.classList.contains('ver') && document.querySelector('#toast-txt').textContent.includes('Mientras') || document.querySelector('#toast-txt')?.textContent.includes('lo que pasó')`, 3000), 'un aviso dice que se ha apagado');
await ev(`document.querySelector('[data-des-visto]').click()`);
comprobar(!await ev(`!!document.querySelector('.tarjeta.desat')`), '"Visto" quita el resumen');

// 5. El móvil lo enciende (con su nombre), pero no cambia los ajustes ni cuenta como estar delante.
let r = await fetch(U + '/api/desatendido', {method: 'POST', headers: MOVIL, body: JSON.stringify({activo: true})}).then(x => x.json());
comprobar(r.activo && /^móvil/.test(r.motivo || ''), 'desde el móvil se enciende', r.motivo);
r = await fetch(U + '/api/desatendido', {method: 'POST', headers: MOVIL, body: JSON.stringify({ajustes: {tope: 10}})});
comprobar(r.status === 403, 'desde el móvil no se cambian los ajustes', String(r.status));
const act0 = (await estado()).actividad;
await espera(1100);
await fetch(U + '/api/actividad', {method: 'POST', headers: MOVIL, body: '{}'});
comprobar((await estado()).actividad === act0, 'tocar el móvil no cuenta como estar delante');
await api('/api/desatendido', {activo: false});

// 6. Ajustes → Desatendido (el botón Ajustes de la tarjeta lleva allí): un horario que cubre todo el día lo enciende solo
// (el servidor mira la hora cada 20 s).
await ev(`document.querySelector('[data-des-ajustes]')?.click() ?? abrirAjustesDes()`);
comprobar(!!await hasta(`location.hash === '#ajustes/desatendido' && !!document.querySelector('#form-desat')`, 3000), 'los ajustes del modo están en Ajustes → Desatendido');
await cdp('Page.reload'); await espera(500);
comprobar(await hasta(`location.hash === '#ajustes/desatendido' && !!document.querySelector('#form-desat')`, 8000), 'y se abren también por su dirección, al cargar la página');
await ev(`(() => { const f = document.querySelector('#form-desat'); f.horario.value = 'L-D 00:00-24:00'; f.tope.value = '70'; f.solo.checked = true; f.querySelector('[value=guardar]').click(); })()`);
d = await (async () => { for (let i = 0; i < 30; i++) { const x = await estado(); if (x.ajustes.tope === 70) return x; await espera(100); } return estado(); })();
comprobar(d.ajustes.tope === 70 && d.ajustes.solo === true && d.ajustes.horario.length === 1 && d.ajustes.horario[0].dias.length === 7, 'los ajustes se guardan (encenderse solo, tope 70 y un horario de todos los días)', JSON.stringify(d.ajustes));
const malo = await ev(`(async () => { const f = document.querySelector('#form-desat'); f.horario.value = 'cuando sea'; f.querySelector('[value=guardar]').click(); await new Promise(r => setTimeout(r, 300)); return document.querySelector('#msg-desat').textContent; })()`);
comprobar(/No entiendo/.test(malo || ''), 'un horario que no se entiende no se guarda', malo);
await ev(`location.hash = '#inicio'`);
const porHorario = await hasta(`fetch('/api/desatendido').then(r => r.json()).then(d => d.activo && d.motivo)`, 30000, 1000);
comprobar(porHorario === 'horario', 'dentro de la franja se enciende solo', porHorario);
// Apagado a mano dentro de la franja: aguanta la siguiente vuelta del servidor.
await api('/api/desatendido', {activo: false});
await espera(22000);
d = await estado();
comprobar(!d.activo, 'apagado a mano dentro de la franja, sigue apagado', d.motivo);

// 7. "Esto espera tu sí": lo que se niega dice por qué, se ve encima de las consolas y se puede aprobar al volver.
await ev(`document.getElementById('btn-cons').click()`);
await hasta(`document.querySelector('[data-cons-agente]')`, 10000);
await ev(`(() => { const s = document.querySelector('[data-cons-agente]'); s.value = 'codex'; s.dispatchEvent(new Event('change', {bubbles: true})); })()`);
await hasta(`document.querySelector('[data-cons-nueva]')?.textContent === '+ Codex CLI'`, 5000);
await ev(`document.querySelector('[data-cons-nueva]').click()`);
const cons = await hasta(`fetch('/api/terminales').then(r => r.json()).then(l => l[0])`, 10000);
comprobar(!!cons, 'se abre una consola de prueba');
const barra = fs.readlinkSync(path.join(datos, 'barras', `c${cons.id}.json`));
const permiso = orden => api('/api/permiso', {barra, evento: 'antes', agente: 'codex', entrada: {session_id: 'x', tool_name: 'Bash', tool_input: {command: orden}}});
comprobar((await permiso('rm -rf target')).salida === null, 'con el modo apagado no se niega nada');
comprobar(await ev(`document.getElementById('des-banda').hidden`), 'y no hay banda');
await api('/api/desatendido', {activo: true});
comprobar(!!await hasta(`!document.getElementById('des-banda').hidden && /desde las .*lo encendiste tú/.test(document.getElementById('des-banda').textContent)`, 5000), 'encendido, la banda de encima de las consolas dice desde cuándo y por qué');
const no1 = JSON.stringify(await permiso('gh pr merge 7 --merge')), no2 = JSON.stringify(await permiso('rm -rf target'));
comprobar(/Fusionar un PR/.test(no1) && /encendido desde las/.test(no1) && /Ya estoy aquí/.test(no1), 'al negar, al agente se le dice por qué y cómo se apaga');
comprobar(/Borrar ficheros/.test(no2), 'borrar en el proyecto se niega');
comprobar(/No pares por esto/.test(no2) && !/termina tu turno/.test(no2), 'y se le pide que siga con lo demás');
const deClaude = (evento, modo) => api('/api/permiso', {barra, evento, agente: 'claude', entrada: {session_id: 'x', permission_mode: modo, tool_name: 'Bash', tool_input: {command: 'gh pr merge 8 --merge'}}});
const antesDe = (await estado()).esperan.length;
comprobar((await deClaude('antes', 'auto')).salida === null && (await estado()).esperan.length === antesDe, 'Claude Code en modo auto decide solo: no se le niega ni se apunta nada');
await permiso('rm -rf target');
await ev(`location.hash = '#inicio'`);
comprobar(await hasta(`document.querySelectorAll('.espera-si li').length === 2`, 5000), 'Inicio enseña las dos cosas que esperan, sin repetir');
if (process.env.CAPTURA) fs.writeFileSync(process.env.CAPTURA, Buffer.from((await cdp('Page.captureScreenshot', {format: 'png'})).result.data, 'base64'));
r = await fetch(U + '/api/desatendido', {method: 'POST', headers: MOVIL, body: JSON.stringify({espera: 1, si: true})});
comprobar(r.status === 403, 'desde el móvil no se aprueba', String(r.status));
await ev(`document.querySelector('#des-banda [data-des-apagar]').click()`);
comprobar(await hasta(`document.getElementById('des-banda').hidden && !S.des.activo`, 5000), '"Ya estoy aquí" en la banda lo apaga');
await ev(`[...document.querySelectorAll('.espera-si li')].find(l => l.textContent.includes('rm -rf target')).querySelector('[data-espera-no]').click()`);
comprobar(await hasta(`document.querySelectorAll('.espera-si li').length === 1`, 5000), '"No" la quita');
await ev(`document.querySelector('[data-espera-si]').click()`);
comprobar(await hasta(`/Aprobado/.test(document.querySelector('.espera-si')?.textContent || '')`, 5000) && !fs.existsSync(oido), 'aprobada con el agente ocupado: espera, y no se le escribe');
await api('/api/aviso', {barra, evento: 'termina', mensaje: '', sesion: ''});
const necesita = `[...document.querySelectorAll('#inicio .tarjeta')].find(t => /Te necesita/.test(t.querySelector('h3')?.textContent || ''))?.textContent || ''`;
const hayAviso = await hasta(`/ha terminado/.test(${necesita})`, 5000), txtAviso = await ev(necesita);
comprobar(hayAviso && !/UTC/.test(txtAviso) && txtAviso.includes(await ev(`cuandoT(Date.now() / 1000).slice(0, 3)`)), 'Te necesita da la hora de aquí, no la UTC', txtAviso.slice(0, 160));
comprobar(await hasta(`!document.querySelector('.espera-si')`, 25000, 500), 'cuando el agente espera, se le dice y sale de la lista');
const dicho = fs.existsSync(oido) ? fs.readFileSync(oido, 'utf8') : '';
comprobar(/Apruebo esto/.test(dicho) && dicho.includes('gh pr merge 7 --merge') && !dicho.includes('rm -rf target'), 'al agente le llega solo lo aprobado', JSON.stringify(dicho.slice(0, 80)));

comprobar(!errores.length, 'sin errores en la página', errores.join(' | ').slice(0, 300));
console.log(fallos ? `\n${fallos} fallos` : '\nEl modo desatendido pasa');
cerrar(fallos ? 1 : 0);
