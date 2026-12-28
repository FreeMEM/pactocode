// Prueba que PactoCode no decide ningún permiso de los agentes: el gancho de verdad (pactocode-aviso.sh), con lo que
// dejó puesto el modo desatendido en las configuraciones ("permiso claude", "antes AGENTE") y con su marca de encendido
// aún en la carpeta de datos, no dice nada; el permiso de Codex sí avisa a Te necesita; el servidor ya no tiene las
// rutas del modo, y al arrancar pone al día el gancho de la carpeta de datos.
// Arranca su propio PactoCode con carpetas temporales. Uso: node pactocode/probar-ganchos.mjs   (antes: cargo build en
// app/). Sale con 0 si pasa, 1 si falla, 2 si no puede.
import {spawn, execFileSync} from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import net from 'node:net';
import {alCortar, carpetaTemporal} from './probar-temporal.mjs';

const DIR = path.dirname(new URL(import.meta.url).pathname);
const EXE = path.join(DIR, 'app/target/debug/pactocode');
const espera = ms => new Promise(r => setTimeout(r, ms));
if (!fs.existsSync(EXE)) { console.log('sin probar: falta app/target/debug/pactocode (cargo build en app/)'); process.exit(2); }

const tmp = carpetaTemporal('ganchos');
const datos = path.join(tmp, 'datos'), bin = path.join(tmp, 'bin'), casa = path.join(tmp, 'casa'), repo = path.join(casa, 'repo');
for (const d of [path.join(datos, 'modelos'), bin, repo]) fs.mkdirSync(d, {recursive: true});
execFileSync('git', ['init', '-q', '-b', 'trabajo', repo]);
fs.writeFileSync(path.join(bin, 'claude'), '#!/bin/bash\nexec sleep 600\n', {mode: 0o755});
fs.writeFileSync(path.join(bin, 'gh'), '#!/bin/bash\nexit 1\n', {mode: 0o755});
fs.writeFileSync(path.join(datos, 'modelos', 'prueba.json'), JSON.stringify({
  sistema: {id: 'prueba', nombre: 'Prueba', descripcion: 'Proyecto de prueba', fuente: {ruta: repo}},
  capas: [{id: 'c', nombre: 'Capa'}], piezas: [{id: 'p', nombre: 'Pieza', capa: 'c', tipo: 'servicio', que: 'Hace algo'}],
  conexiones: [], datos: [], recorridos: [], promesas: [], roles: [], hallazgos: [], cambios: [],
}));
// Lo que deja una versión con el modo encendido: su marca, su estado y su gancho.
fs.writeFileSync(path.join(datos, 'desatendido.encendido'), '');
fs.writeFileSync(path.join(datos, 'desatendido.json'), JSON.stringify({manual: [true, 'ordenador'], activo: {motivo: 'manual', desde: 1}}));
const SCRIPT = path.join(datos, 'pactocode-aviso.sh');
fs.writeFileSync(SCRIPT, '#!/bin/bash\necho viejo\n', {mode: 0o755});

const PUERTO = await new Promise(r => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => r(p)); }); });
const U = `http://127.0.0.1:${PUERTO}`;
const srv = spawn(EXE, ['--servidor'], {env: {...process.env, HOME: casa, PATH: `${bin}:${process.env.PATH}`, PACTOCODE_DATOS: datos, PACTOCODE_PUERTO: String(PUERTO), PACTOCODE_DIR: DIR}, stdio: 'ignore'});
const cerrar = code => { try { srv.kill(); } catch {} setTimeout(() => { fs.rmSync(tmp, {recursive: true, force: true, maxRetries: 5}); process.exit(code); }, 500); };
process.on('uncaughtException', e => { console.log('FALLA  la prueba se rompió: ' + (e.stack || e)); cerrar(1); });
alCortar(cerrar);
const api = (r, cuerpo) => fetch(U + r, {method: 'POST', headers: {'Content-Type': 'application/json', Origin: U}, body: JSON.stringify(cuerpo)})
  .then(async x => ({status: x.status, ...(await x.json().catch(() => ({})))}));
for (let i = 0; i < 80; i++) { try { await fetch(U + '/api/terminales'); break; } catch { await espera(100); } }
let fallos = 0;
const comprobar = (bien, que, detalle = '') => { fallos += !bien; console.log((bien ? 'ok     ' : 'FALLA  ') + que + (!bien && detalle ? ` (${detalle})` : '')); };

for (let i = 0; i < 30 && /viejo/.test(fs.readFileSync(SCRIPT, 'utf8')); i++) await espera(100);
comprobar(fs.readFileSync(SCRIPT, 'utf8') === fs.readFileSync(path.join(DIR, 'app/escritorio/avisos/pactocode-aviso.sh'), 'utf8'), 'al arrancar, el gancho de la carpeta de datos se pone al día');

const c = await api('/api/terminal/abrir', {sis: 'prueba', que: 'claude'});
comprobar(c.id != null, 'se abre una consola del proyecto', c.error);
const barra = fs.readlinkSync(path.join(datos, 'barras', `c${c.id}.json`));
const gancho = (args, orden) => execFileSync('bash', [SCRIPT, ...args], {input: JSON.stringify({tool_name: 'Bash', tool_input: {command: orden}, cwd: repo}),
  env: {...process.env, PACTOCODE_BARRA: barra, PACTOCODE_PUERTO: String(PUERTO)}}).toString().trim();
const avisos = () => fetch(U + '/api/avisos').then(r => r.json());
for (const args of [['antes', 'claude'], ['permiso', 'claude'], ['antes', 'codex'], ['antes', 'gemini']])
  comprobar(['git push origin main', 'gh pr merge 8 --merge', 'rm -rf a', 'cargo test'].every(o => gancho(args, o) === ''), `"${args.join(' ')}" no permite ni niega nada`);
comprobar(!(await avisos()).length, 'y tampoco avisan', JSON.stringify(await avisos()));
comprobar(gancho(['permiso', 'codex'], 'git push origin main') === '', '"permiso codex" no decide nada');
comprobar((await avisos()).length === 1, 'pero sale en Te necesita', JSON.stringify(await avisos()));
gancho(['sigue'], '');
comprobar(!(await avisos()).length, 'y al escribirle se quita');
for (const r of ['/api/desatendido', '/api/permiso', '/api/actividad']) {
  const s = (await api(r, {activo: true})).status;
  comprobar(s === 404 || s === 405, `${r} ya no existe`, String(s));
}
await api('/api/terminal/cerrar', {id: c.id});
console.log(fallos ? `${fallos} comprobaciones fallan` : 'Los ganchos pasan');
cerrar(fallos ? 1 : 0);
