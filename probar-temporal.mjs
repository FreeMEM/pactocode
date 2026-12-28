// La carpeta temporal de una prueba (probar-*.mjs), para que no queden restos en /tmp. Se borra en el cerrar() de cada
// prueba; alCortar hace que también pase por ahí si la paran (SIGTERM, Ctrl+C), y si muere de golpe (SIGKILL), la borra la
// siguiente vez que se lance esa prueba: el nombre lleva el proceso que la hizo y cuándo arrancó.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

// Cuándo arrancó un proceso, en Linux (campo 22 de stat): su número se puede repetir, los dos juntos no.
const arranque = pid => { try { return fs.readFileSync(`/proc/${pid}/stat`, 'latin1').split(') ').pop().split(' ')[19]; } catch { return '0'; } };
const vive = (pid, hora) => {
  try { process.kill(+pid, 0); } catch (e) { if (e.code === 'ESRCH') return false; }
  return process.platform !== 'linux' || arranque(pid) === hora;
};

export function carpetaTemporal(nombre) {
  for (const d of fs.readdirSync(os.tmpdir())) {
    const m = d.match(/^pactocode-(.+)-(\d+)-(\d+)-[A-Za-z0-9]{6}$/);
    if (m && m[1] === nombre && !vive(m[2], m[3])) try { fs.rmSync(path.join(os.tmpdir(), d), {recursive: true, force: true, maxRetries: 5}); } catch {}
  }
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), `pactocode-${nombre}-${process.pid}-${arranque(process.pid)}-`));
  process.env.TMPDIR = tmp;   // lo que lance la prueba, también: Chrome deja sus .com.google.Chrome.* si lo matan
  return tmp;
}

export const alCortar = cerrar => { for (const s of ['SIGTERM', 'SIGINT', 'SIGHUP']) process.on(s, () => cerrar(130)); };
