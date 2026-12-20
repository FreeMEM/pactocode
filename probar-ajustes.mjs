// Prueba la página de Ajustes de PactoCode en Chrome sin ventana: el botón de la barra, sus apartados (Apariencia,
// Cuentas, Agentes, Móvil, Correo, Editor, Desatendido y Acerca de), que cada ajuste se guarda desde allí, que ya no
// está repetido donde estaba (Inicio, el diálogo de Correo, el panel de Ficheros) y que en el móvil solo salen
// Apariencia y Acerca de. Arranca su propio PactoCode con una carpeta personal (HOME) y de datos temporales.
// Uso: node pactocode/probar-ajustes.mjs   (antes: cargo build en app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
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

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'pactocode-ajustes-'));
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), casa = path.join(tmp, 'casa');
for (const d of [datos, bin, path.join(datos, 'modelos'), path.join(casa, '.claude')]) fs.mkdirSync(d, {recursive: true});
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba'},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}, null, 1));
// Un Claude Code de mentira (para que el agente esté instalado) y un gh que no sabe nada.
fs.writeFileSync(path.join(bin, 'claude'), '#!/bin/bash\nexec sleep 600\n', {mode: 0o755});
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
const ir = async h => { await ev(`location.hash = ${JSON.stringify(h)}`); await espera(300); };
const texto = sel => ev(`document.querySelector(${JSON.stringify(sel)})?.innerText || ''`);

await cdp('Page.navigate', {url: U + '/#inicio'});
await hasta(`!!document.querySelector('.ini-tablero')`, 10000);

// 1. La barra: el botón Ajustes; el tema ya no está en ella.
comprobar(await ev(`!!document.querySelector('header.top #btn-ajustes')`), 'la barra de arriba tiene el botón Ajustes');
comprobar(await ev(`!document.querySelector('header.top #tema')`), 'el tema ya no está en la barra de arriba');

// 2. La página y sus apartados.
await ev(`document.querySelector('#btn-ajustes').click()`);
const nav = await hasta(`document.querySelector('#aj-nav')?.innerText`, 5000);
comprobar(['Apariencia', 'Cuentas', 'Agentes', 'Móvil', 'Correo', 'Editor', 'Desatendido', 'Acerca de'].every(x => (nav || '').includes(x)), 'Ajustes tiene sus ocho apartados', nav);
comprobar(await ev(`location.hash`) === '#ajustes/apariencia', 'el botón lleva a #ajustes/apariencia', await ev('location.hash'));
comprobar(await ev(`document.body.classList.contains('en-ajustes') && !document.querySelector('.ini-tablero')`), 'Ajustes es una página propia, sin el tablero de Inicio');

// 3. Apariencia: el tema.
await ev(`(s => { s.value = 'verde'; s.dispatchEvent(new Event('change', {bubbles: true})); })(document.querySelector('#aj-cuerpo select[data-aj-tema]'))`);
comprobar(await ev(`document.documentElement.dataset.tema`) === 'verde', 'Apariencia cambia el tema');

// 4. Acerca de: versión, commit y fecha de compilación, y que es una copia de trabajo.
const ver = await (await fetch(U + '/api/version')).json();
comprobar(/^\d+\.\d+\.\d+$/.test(ver.version) && /^[0-9a-f]{7,40}$/.test(ver.commit || '') && ver.compilado > 1.7e9 && ver.instalado === false && ver.ruta === DIR,
  '/api/version da versión, commit, fecha y la ruta de la copia', JSON.stringify(ver));
await ir('#ajustes/acerca');
const acerca = await hasta(`(t => /compilado/.test(t) && t)(document.querySelector('#aj-cuerpo')?.innerText || '')`, 5000);
comprobar(acerca && acerca.includes(`PactoCode ${ver.version}`) && acerca.includes(ver.commit.slice(0, 7)) && /copia de trabajo/.test(acerca) && acerca.includes(DIR), 'Acerca de dice versión, commit, fecha y que es una copia de trabajo', (acerca || '').slice(0, 300));
comprobar(await ev(`!!document.querySelector('#aj-cuerpo a[href*="github.com/FreeMEM/pactocode/releases"]')`), 'Acerca de enlaza las releases de GitHub');

// 5. Desatendido: sus ajustes se guardan desde aquí.
await ir('#ajustes/desatendido');
await hasta(`!!document.querySelector('#aj-cuerpo form#form-desat')`, 5000);
await ev(`(f => { f.minutos.value = 20; f.tope.value = 70; f.horario.value = 'L-V 22:00-07:00'; f.querySelector('[value=guardar]').click(); })(document.querySelector('#form-desat'))`);
const des = await (async () => { for (let i = 0; i < 30; i++) { const d = await (await fetch(U + '/api/desatendido')).json(); if (d.ajustes.minutos === 20) return d; await espera(100); } })();
comprobar(des?.ajustes.tope === 70 && des.ajustes.horario[0]?.desde === '22:00' && des.ajustes.horario[0].dias.length === 5, 'Desatendido guarda minutos, tope y horario', JSON.stringify(des?.ajustes));
comprobar(/lista blanca/.test(await texto('#aj-cuerpo')), 'Desatendido explica la lista blanca de permisos');
comprobar(await ev(`!document.querySelector('#dlg-desat')`), 'ya no hay diálogo aparte para los ajustes del modo');

// 6. Agentes: cada agente instalado con sus cuentas y su Conectar.
await ir('#ajustes/agentes');
const ag = await hasta(`(t => /Claude Code/.test(t) && t)(document.querySelector('#aj-cuerpo')?.innerText || '')`, 5000);
comprobar(ag && /sin conectar/.test(ag), 'Agentes lista Claude Code y dice que falta conectarlo', (ag || '').slice(0, 200));
await ev(`document.querySelector('#aj-cuerpo [data-aj-conectar]').click()`);
comprobar(await hasta(`!!document.querySelector('#dlg-conectar[open]')`, 5000), 'Conectar… enseña antes qué cambia');
await ev(`document.querySelector('#dlg-conectar [data-ok]').click()`);
comprobar(await hasta(`/conectado/.test(document.querySelector('#aj-cuerpo')?.innerText || '') && !/sin conectar/.test(document.querySelector('#aj-cuerpo').innerText)`, 5000), 'tras conectar, sale conectado');

// 7. Cuentas, Móvil y Editor.
await ir('#ajustes/cuentas');
comprobar(await hasta(`/Cuenta de Claude Code por proyecto/.test(document.querySelector('#aj-cuerpo')?.innerText || '')`, 5000), 'Cuentas tiene las reglas de cuenta por proyecto');
await ir('#ajustes/movil');
comprobar(/puerta del móvil está cerrada/i.test(await texto('#aj-cuerpo')), 'Móvil dice cómo vincular un móvil');
await ir('#ajustes/editor');
comprobar(await hasta(`!!document.querySelector('#aj-cuerpo select[data-editor]')`, 5000), 'Editor deja elegir el editor');

// 8. Correo: añadir una cuenta y sus llaves.
await ir('#ajustes/correo');
comprobar(/Importar de Thunderbird/.test(await texto('#aj-cuerpo')), 'Correo deja importar de Thunderbird');
await ev(`document.querySelector('#aj-cuerpo #co-nueva').click()`);
await hasta(`!!document.querySelector('#aj-cuerpo #co-fcuenta')`, 3000);
await ev(`(f => { f.correo.value = 'yo@ejemplo.es'; f.servidor.value = 'mail.ejemplo.es'; f.querySelector('button').click(); })(document.querySelector('#co-fcuenta'))`);
comprobar(await hasta(`!!document.querySelector('#aj-cuerpo [data-co-llave="leer"]')`, 5000), 'la cuenta nueva enseña sus llaves en Ajustes');
await ev(`(c => { c.checked = !c.checked; c.dispatchEvent(new Event('change', {bubbles: true})); })(document.querySelector('#aj-cuerpo [data-co-llave="leer"]'))`);
const cus = await (async () => { for (let i = 0; i < 30; i++) { const l = await (await fetch(U + '/api/correo/cuentas')).json(); if (l[0] && l[0].llaves?.leer === false) return l; await espera(100); } })();
comprobar(!!cus, 'cambiar una llave se guarda');

// 9. Lo que se mudó ya no está donde estaba.
await ir('#inicio');
await hasta(`!!document.querySelector('.ini-tablero')`, 5000);
comprobar(await ev(`!document.querySelector('#ajustes-cuentas') && !/Vincular un móvil/.test(document.querySelector('#inicio').innerText)`), 'Inicio ya no tiene los ajustes de cuentas ni la tarjeta del móvil');
comprobar(await ev(`!!document.querySelector('#inicio a[href="#ajustes/cuentas"]')`), 'Inicio enlaza las cuentas en Ajustes');
await ir('#prueba/ficheros/m');
comprobar(await hasta(`!!document.querySelector('#panel a[href="#ajustes/editor"]') && !document.querySelector('#panel select[data-editor]')`, 5000), 'el panel de Ficheros dice el editor y enlaza Ajustes → Editor, sin su selector');
await ir('#inicio');
await ev(`abrirCorreo()`);
await espera(500);
comprobar(await ev(`!document.querySelector('#dlg-correo #co-importar') && !document.querySelector('#dlg-correo [data-co-llave]') && !!document.querySelector('#dlg-correo a[href="#ajustes/correo"]')`), 'el diálogo de Correo ya no tiene ajustes: enlaza Ajustes → Correo');
await ev(`document.querySelector('#dlg-correo').close()`);

// 10. En el móvil, solo Apariencia y Acerca de.
await ev(`S.puerta = 'aparato'; location.hash = '#ajustes/cuentas'`);
await espera(400);
const navm = await texto('#aj-nav');
comprobar(/Apariencia/.test(navm) && /Acerca de/.test(navm) && !/Cuentas|Agentes|Correo|Desatendido/.test(navm) && /Apariencia/.test(await texto('#aj-cuerpo h3')), 'en el móvil solo salen Apariencia y Acerca de', navm);

comprobar(!errores.length, 'sin errores en la página', errores.join(' | '));
console.log(fallos ? `${fallos} comprobaciones fallan` : 'Ajustes pasa');
cerrar(fallos ? 1 : 0);
