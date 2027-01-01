//! Consolas dentro de PactoCode: una terminal de verdad (pty) por pestaña, con Claude Code o con la shell, en la
//! carpeta de un proyecto. La página las pinta con xterm.js y habla con ellas por WebSocket.
//!
//! Las terminales no viven en el servidor sino en un proceso aparte, `pactocode --consolas`, que el servidor arranca
//! la primera vez y con el que habla por un socket de Unix (`consolas.sock` en la carpeta de datos, solo para quien
//! lo creó). Así reiniciar el servidor para cargar código nuevo no cierra las consolas: el servidor nuevo se vuelve a
//! enganchar. Ese proceso se va solo tras 15 minutos sin ninguna consola.
//!
//! Una consola ejecuta cualquier cosa en esta máquina, así que: solo desde el ordenador (la puerta del móvil la
//! cierra el filtro de aparatos), solo desde la propia página (Host y Origin de PactoCode, Origin obligatorio en el
//! WebSocket), solo en carpetas dentro de la carpeta personal y solo un agente (Claude Code, Codex CLI, Gemini CLI; ver `agente/`) o "shell".

use crate::servidor::Estado;
use axum::extract::ws::{Message, WebSocket};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MEMORIA: usize = 400_000;

/// Si las consolas se pueden dibujar con la tarjeta gráfica. Sin una de verdad, WebGL se hace por programa y gasta más que
/// pintarlas con la página, y la página no siempre puede saberlo: WebKit esconde el nombre de la tarjeta.
pub fn hay_tarjeta() -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    let por_programa = std::env::var("LIBGL_ALWAYS_SOFTWARE").is_ok_and(|v| v == "1" || v == "true");
    !por_programa && tarjeta_en(Path::new("/sys/class/drm"), Path::new("/dev/dri"))
}

/// Alguna tarjeta que se pueda abrir y que no sea la de una máquina virtual, que suele dibujar por programa.
fn tarjeta_en(drm: &Path, dev: &Path) -> bool {
    const VIRTUALES: [&str; 10] = ["virtio_gpu", "virtio-pci", "vmwgfx", "vboxvideo", "hyperv_drm", "qxl", "bochs-drm", "cirrus", "vgem", "vkms"];
    std::fs::read_dir(drm).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("renderD")).any(|e| {
        let quien = std::fs::read_link(e.path().join("device/driver")).ok().and_then(|r| Some(r.file_name()?.to_string_lossy().into_owned()));
        quien.is_some_and(|q| !VIRTUALES.contains(&q.as_str()))
            && std::fs::File::options().read(true).write(true).open(dev.join(e.file_name())).is_ok()
    })
}

#[cfg(test)]
mod pruebas {
    use super::{colocar, etiqueta, nombrar};
    use serde_json::{json, Value};

    #[test]
    fn la_ruta_propia_tras_actualizar() {
        let r = |t: &str| super::sin_borrado(std::path::PathBuf::from(t));
        assert_eq!(r("/no/hay/pactocode (deleted)"), std::path::PathBuf::from("/no/hay/pactocode"));
        assert_eq!(r("/no/hay/pactocode"), std::path::PathBuf::from("/no/hay/pactocode"));
    }

    #[test]
    fn solo_cuenta_una_tarjeta_de_verdad_que_se_pueda_abrir() {
        let d = std::env::temp_dir().join(format!("pactocode-tarjeta-{}", std::process::id()));
        let (drm, dev) = (d.join("drm"), d.join("dri"));
        std::fs::create_dir_all(&dev).unwrap();
        let hay = || super::tarjeta_en(&drm, &dev);
        let poner = |n: &str, quien: &str| {
            std::fs::create_dir_all(drm.join(n).join("device")).unwrap();
            std::os::unix::fs::symlink(format!("/sys/bus/pci/drivers/{quien}"), drm.join(n).join("device/driver")).unwrap();
        };
        assert!(!hay(), "sin nada");
        poner("card0", "i915");
        poner("renderD128", "virtio_gpu");
        std::fs::write(dev.join("renderD128"), "").unwrap();
        std::fs::write(dev.join("card0"), "").unwrap();
        assert!(!hay(), "la de una máquina virtual no cuenta");
        poner("renderD129", "amdgpu");
        assert!(!hay(), "una que no se puede abrir, tampoco");
        std::fs::write(dev.join("renderD129"), "").unwrap();
        assert!(hay());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn las_pestanas_van_donde_las_puso_la_persona() {
        let t = |id: u64, pid: u64, sis: &str| json!({"id": id, "pid": pid, "sis": sis});
        let mut l = json!([t(1, 11, ""), t(2, 12, ""), t(3, 13, "x"), t(4, 14, "")]);
        // La 2 lleva otro proceso: es de antes de apagar, y lo apuntado no es suyo.
        colocar(&[t(4, 14, ""), t(2, 99, "x"), t(1, 11, "x")], &mut l);
        assert_eq!(l, json!([t(4, 14, ""), t(1, 11, "x"), t(2, 12, ""), t(3, 13, "x")]));
    }

    #[test]
    fn las_pestanas_se_llaman_como_su_sesion() {
        let t = |id: u64, sis: &str, orden: &str, titulo: &str| json!({"id": id, "sis": sis, "orden": orden, "titulo": titulo});
        let mut l = json!([t(1, "", "claude", "Claude 1"), t(2, "", "claude", "Claude 3"), t(3, "", "claude", "Claude 4"), t(4, "x", "claude", "Claude 1"),
            t(5, "", "claude", "hangar-lento"), t(6, "x", "claude", "Tarea pulir"), t(7, "x", "shell", "Shell 1"), t(8, "x", "codex", "Codex 1"),
            t(9, "y", "claude", "jefe"), t(10, "y", "claude", "Claude 2")]);
        let n = [(1, "chipnotik"), (2, "PactoCode"), (3, "PactoCode"), (4, "PactoCode (desde PactoCode)"), (5, "chipnotik-general"), (6, "Tarea pulir de X"), (9, "jefe"), (10, "jefe")];
        nombrar(&mut l, &n.iter().map(|(i, n)| (*i, n.to_string())).collect());
        let v: Vec<String> = l.as_array().unwrap().iter().map(etiqueta).collect();
        assert_eq!(v, ["chipnotik", "PactoCode 3", "PactoCode 4", "PactoCode", "chipnotik-general", "Tarea pulir", "Shell 1", "Codex 1", "jefe 9", "jefe 10"]);
    }

    #[test]
    fn solo_se_ensenan_imagenes_de_verdad() {
        let d = std::env::temp_dir().join(format!("pactocode-imagen-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (png, falsa) = (d.join("a.png"), d.join("b.png"));
        std::fs::write(&png, b"\x89PNG\r\n\x1a\n1234resto").unwrap();
        std::fs::write(&falsa, "un secreto con nombre de imagen").unwrap();
        let (b, tipo, _) = super::imagen_de(png.to_str().unwrap()).unwrap();
        assert_eq!((tipo, &b[..]), ("image/png", &b"\x89PNG\r\n\x1a\n1234resto"[..]));
        assert!(super::imagen_de(falsa.to_str().unwrap()).is_none());
        assert!(super::imagen_de(d.to_str().unwrap()).is_none() && super::imagen_de("a.png").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reconoce_utf8() {
        for l in ["es_ES.UTF-8", "C.utf8", "en_US.UTF-8@euro"] {
            assert!(super::utf8(l), "{l}");
        }
        for l in ["", "C", "POSIX", "es_ES", "es_ES.ISO-8859-1"] {
            assert!(!super::utf8(l), "{l}");
        }
    }
}

fn casa() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// El ejecutable para relanzarse: en una AppImage, la AppImage (el ejecutable de dentro desaparece al cerrarla).
pub fn ejecutable() -> std::io::Result<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(a) => Ok(PathBuf::from(a)),
        None => std::env::current_exe().map(sin_borrado),
    }
}

/// Al actualizar o recompilar PactoCode con él abierto, Linux da su ruta con " (deleted)" detrás: vale la de siempre, que
/// ya es la versión nueva. Si no, las consolas nuevas se abrirían sin el MCP.
fn sin_borrado(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|t| t.strip_suffix(" (deleted)")) {
        Some(t) if !p.exists() => PathBuf::from(t),
        _ => p,
    }
}

pub fn socket(datos: &Path) -> PathBuf {
    datos.join("consolas.sock")
}

/* ------------------------------------------------------------------------------------------------------------- */
/* El servidor: pide al proceso de las consolas.                                                                   */
/* ------------------------------------------------------------------------------------------------------------- */

/// Lo último que se supo de las consolas, para avisar a la página solo cuando cambia.
#[derive(Default)]
pub struct Terminales {
    ultima: Mutex<Value>,
}

impl Terminales {
    pub fn lista(&self) -> Value {
        let v = self.ultima.lock().unwrap().clone();
        if v.is_null() { json!([]) } else { v }
    }
}

fn hablar(datos: &Path, orden: &Value) -> Result<Value, String> {
    let mut s = UnixStream::connect(socket(datos)).map_err(|x| x.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    writeln!(s, "{orden}").map_err(|x| x.to_string())?;
    let mut linea = String::new();
    BufReader::new(s).read_line(&mut linea).map_err(|x| x.to_string())?;
    serde_json::from_str(&linea).map_err(|x| x.to_string())
}

/// Arranca el proceso de las consolas si no está, y espera a que escuche.
fn asegurar(e: &Estado) -> Result<(), String> {
    let sock = socket(&e.datos);
    if UnixStream::connect(&sock).is_ok() {
        return Ok(());
    }
    // Un intermediario lo arranca en su propia sesión y termina: así no es hijo del servidor y no muere con él.
    let exe = ejecutable().map_err(|x| x.to_string())?;
    nucleo::orden(exe)
        .arg("--consolas-fuera")
        .env("PACTOCODE_DATOS", &e.datos)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|x| format!("No puedo arrancar el proceso de las consolas: {x}"))?;
    let hasta = Instant::now() + Duration::from_secs(4);
    while Instant::now() < hasta {
        if UnixStream::connect(&sock).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    Err("El proceso de las consolas no contesta.".into())
}

/// Pregunta la lista al proceso de las consolas (sin arrancarlo) y avisa a la página si ha cambiado.
pub fn refrescar(e: &Estado) -> Value {
    let mut r = hablar(&e.datos, &json!({"op": "lista"})).ok().filter(Value::is_array);
    // Solo con respuesta: si el proceso de las consolas no está (la máquina se apagó), lo guardado se queda para reabrirlas.
    if let Some(l) = &mut r {
        colocar(&leer_pestanas(e), l);
        let nombres = guardar_abiertas(e, l);
        nombrar(l, &nombres);
        // Si su agente trabaja o espera, para la página (de cualquier agente, no solo de Claude Code).
        for t in l.as_array_mut().unwrap() {
            if t["viva"] == true {
                if let Some(es) = estado_consola(e, t) {
                    t["estado"] = json!(es);
                }
            }
        }
    }
    let v = r.unwrap_or_else(|| json!([]));
    let cambia = *e.terminales.ultima.lock().unwrap() != v;
    if cambia {
        *e.terminales.ultima.lock().unwrap() = v.clone();
        e.emitir("terminales", &v);
        // Las consolas cambiaron: fuera los avisos de las que ya no están (tras reabrirlas, los de antes llevaban a ninguna).
        if v.as_array().is_some_and(|l| !l.is_empty()) {
            e.emitir("avisos", &e.avisos());
        }
    }
    v
}

/* ---------- Las pestañas como las pone la persona ----------
   `pestanas.json` (carpeta de datos): las consolas en su orden y el proyecto en el que está cada una, que puede no ser
   el suyo de nacimiento. No lo lleva el proceso de las consolas: ese vive días y puede ser de una versión de antes.
   Mover una pestaña solo la coloca: la consola sigue en su carpeta, con su cuenta y su conversación. Cada entrada lleva
   el proceso de la consola, porque los números se repiten cuando se apaga la máquina. */

fn pestanas_fichero(e: &Estado) -> PathBuf {
    e.datos.join("pestanas.json")
}

fn leer_pestanas(e: &Estado) -> Vec<Value> {
    std::fs::read_to_string(pestanas_fichero(e)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Pone las consolas en su orden y en su proyecto. Las que no se han movido nunca van detrás, por número.
fn colocar(puestas: &[Value], lista: &mut Value) {
    let Some(l) = lista.as_array_mut() else { return };
    let sitio = |t: &Value| puestas.iter().position(|p| p["id"] == t["id"] && p["pid"] == t["pid"]);
    for t in l.iter_mut() {
        if let Some(s) = sitio(t).and_then(|i| puestas[i]["sis"].as_str()) {
            t["sis"] = json!(s);
        }
    }
    l.sort_by_key(|t| (sitio(t).unwrap_or(usize::MAX), t["id"].as_u64()));
}

/// Cambia una pestaña de sitio: delante de otra (`antes`) o al final, y, con `sis`, a otro proyecto ("" es Inicio).
/// Devuelve las consolas como quedan.
pub fn mover(e: &Estado, id: u64, sis: Option<&str>, antes: Option<u64>) -> Result<Value, String> {
    static UNA: Mutex<()> = Mutex::new(());
    let _una = UNA.lock().unwrap_or_else(|x| x.into_inner());
    // Un proyecto sin carpeta no puede tener consolas: al reabrirlas tras un apagón, esa se perdería.
    if let Some(s) = sis.filter(|s| !s.is_empty()) {
        let m = e.modelos.lock().unwrap().get(s).cloned().ok_or(format!("No conozco el proyecto {s}."))?;
        if m["sistema"]["fuente"]["ruta"].as_str().is_none() {
            return Err(format!("{} no dice dónde está su código: no puede tener consolas.", m["sistema"]["nombre"].as_str().unwrap_or(s)));
        }
    }
    let mut v = refrescar(e);
    let l = v.as_array_mut().ok_or("No hay consolas.")?;
    let i = l.iter().position(|t| t["id"].as_u64() == Some(id)).ok_or("Esa consola ya no existe.")?;
    let mut t = l.remove(i);
    if let Some(s) = sis {
        t["sis"] = json!(s);
    }
    let en = antes.and_then(|a| l.iter().position(|t| t["id"].as_u64() == Some(a))).unwrap_or(l.len());
    l.insert(en, t);
    let puestas: Vec<Value> = l.iter().map(|t| json!({"id": t["id"], "pid": t["pid"], "sis": t["sis"]})).collect();
    let tmp = pestanas_fichero(e).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&puestas).unwrap()).and_then(|_| std::fs::rename(&tmp, pestanas_fichero(e)))
        .map_err(|x| format!("No he podido guardar el orden de las pestañas: {x}"))?;
    Ok(refrescar(e))
}

/// El número de una pestaña con el nombre que le puso PactoCode ("Claude 4" → "4").
fn numero(t: &Value) -> Option<&str> {
    let base = crate::agente::de(t["orden"].as_str()?).map_or("Shell", |a| a.nombre().split(' ').next().unwrap_or(""));
    t["titulo"].as_str()?.strip_prefix(base)?.strip_prefix(' ').filter(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

/// Cómo se llama cada pestaña (`nombre`): como su sesión, que es el nombre que la persona ve dentro y cambia con
/// /rename. Sin sesión, su título; una tarea, el suyo, que es más corto ("Tarea x", y su sesión "Tarea x de Proyecto").
/// Si en un proyecto hay varias con el mismo nombre, `repe` las distingue: el número de su título o el de la consola.
fn nombrar(lista: &mut Value, sesiones: &std::collections::HashMap<u64, String>) {
    let Some(l) = lista.as_array_mut() else { return };
    for t in l.iter_mut() {
        let titulo = t["titulo"].as_str().unwrap_or("").to_string();
        let sesion = t["id"].as_u64().and_then(|i| sesiones.get(&i)).map(|n| n.trim_end_matches(" (desde PactoCode)").trim());
        let nombre = match sesion.filter(|n| !n.is_empty() && t["orden"] != "shell") {
            Some(n) if numero(t).is_some() || !n.starts_with(&format!("{titulo} de ")) => n.to_string(),
            _ => titulo,
        };
        t["nombre"] = json!(nombre);
    }
    let mut grupos: std::collections::HashMap<(String, String), Vec<usize>> = Default::default();
    for (i, t) in l.iter().enumerate() {
        grupos.entry((t["sis"].as_str().unwrap_or("").into(), t["nombre"].as_str().unwrap_or("").into())).or_default().push(i);
    }
    for g in grupos.into_values().filter(|g| g.len() > 1) {
        let ns: Vec<String> = g.iter().filter_map(|i| numero(&l[*i]).map(String::from)).collect();
        let sirven = ns.len() == g.len() && ns.iter().collect::<std::collections::HashSet<_>>().len() == g.len();
        for (k, i) in g.iter().enumerate() {
            l[*i]["repe"] = json!(if sirven { ns[k].clone() } else { l[*i]["id"].to_string() });
        }
    }
}

/// El nombre de una pestaña tal como se lee en la pantalla.
pub fn etiqueta(t: &Value) -> String {
    let n = t["nombre"].as_str().or(t["titulo"].as_str()).unwrap_or("");
    t["repe"].as_str().map_or(n.to_string(), |r| format!("{n} {r}"))
}

/* ---------- Tras un apagón: las consolas vuelven con su sesión ----------
   `consolas.json` (carpeta de datos) lleva las consolas vivas con lo necesario para reabrirlas: proyecto, programa,
   título, cuenta, carpeta y, de Claude Code, su sesión (la que deja su barra de estado). Se reescribe mientras el
   proceso de las consolas contesta; si se apaga la máquina, se queda como estaba y el siguiente arranque las reabre
   (`reabrir`), Claude Code con `--resume`. Cerrar una consola a mano la quita de la lista. */

fn abiertas_fichero(e: &Estado) -> PathBuf {
    e.datos.join("consolas.json")
}

fn leer_abiertas(e: &Estado) -> Vec<Value> {
    std::fs::read_to_string(abiertas_fichero(e)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Devuelve además el nombre de la sesión de cada consola.
fn guardar_abiertas(e: &Estado, lista: &Value) -> std::collections::HashMap<u64, String> {
    let antes = leer_abiertas(e);
    let dir = e.datos.join("barras");
    let l: Vec<Value> = lista.as_array().into_iter().flatten().filter(|t| t["viva"] == true).map(|t| {
        let id = t["id"].as_u64().unwrap_or(0);
        let barra: Value = std::fs::read_to_string(dir.join(format!("c{id}.json"))).ok().and_then(|x| serde_json::from_str(&x).ok()).unwrap_or(Value::Null);
        let previa = antes.iter().find(|x| x["id"].as_u64() == Some(id));
        // Lo que el agente dice de ese proceso (Claude Code: `sessions/<pid>.json`, con la sesión en curso, que cambia
        // con /clear o /resume). Si no, la barra de estado (o la sesión que dejaron sus avisos); y una consola recién
        // reabierta, la que ya se guardó.
        let viva = crate::agente::de(t["orden"].as_str().unwrap_or("")).zip(t["pid"].as_u64())
            .and_then(|(a, pid)| a.sesion(pid as u32, t["cuenta"].as_str().unwrap_or("desarrollo")));
        let (sv, nv) = (viva.as_ref().map(|v| json!(v.id)).unwrap_or(Value::Null), viva.as_ref().map(|v| json!(v.nombre)).unwrap_or(Value::Null));
        let sesion = [&sv, &barra["sesion"], previa.map(|p| &p["sesion"]).unwrap_or(&Value::Null)].into_iter()
            .find_map(|v| v.as_str().filter(|s| crate::agente::sesion_valida(s)).map(String::from));
        let nombre = [&nv, &barra["nombre"], previa.map(|p| &p["nombre"]).unwrap_or(&Value::Null)].into_iter()
            .find_map(|v| v.as_str().filter(|s| !s.is_empty()).map(String::from));
        // Las opciones de una sesión traída, para que siga igual (permisos, modelo) si hay que reabrirla.
        let opciones = crate::agente::de(t["orden"].as_str().unwrap_or("")).zip(t["pid"].as_u64())
            .map(|(a, pid)| a.opciones(&argumentos(pid))).unwrap_or_default();
        json!({"id": id, "sis": t["sis"], "orden": t["orden"], "titulo": t["titulo"], "cuenta": t["cuenta"], "cwd": t["cwd"], "sesion": sesion, "nombre": nombre,
            "opciones": opciones})
    }).collect();
    let nombres = l.iter().filter_map(|c| Some((c["id"].as_u64()?, c["nombre"].as_str()?.to_string()))).collect();
    if l == antes {
        return nombres;
    }
    let tmp = abiertas_fichero(e).with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(&l).unwrap()).is_ok() {
        let _ = std::fs::rename(&tmp, abiertas_fichero(e));
    }
    nombres
}

/// Al arrancar: si el proceso de las consolas no está y había consolas abiertas, las reabre como estaban. Si ya
/// está (solo se reinició el servidor), no hace nada: las consolas siguen vivas.
pub fn reabrir(e: &Arc<Estado>) {
    if UnixStream::connect(socket(&e.datos)).is_ok() {
        return;
    }
    // Las que se reabren ya van en su orden y con su proyecto (`consolas.json`): lo apuntado de las de antes no vale,
    // que los números empiezan otra vez.
    let _ = std::fs::remove_file(pestanas_fichero(e));
    let antes = leer_abiertas(e);
    if antes.is_empty() {
        return;
    }
    let mut nuevas = Vec::new();
    for c in &antes {
        let (sis, que) = (c["sis"].as_str().unwrap_or(""), c["orden"].as_str().unwrap_or("claude"));
        let carpeta = c["cwd"].as_str().map(PathBuf::from).filter(|p| p.is_dir());
        match abrir_con(e, sis, que, carpeta, None, None, Some(c)) {
            Ok(r) => {
                let mut n = c.clone();
                n["id"] = r["id"].clone();
                if let (Some(viejo), Some(nuevo)) = (c["id"].as_u64(), r["id"].as_u64()) {
                    crate::tareas::cambiar_consola(e, viejo, nuevo);
                }
                nuevas.push(n);
            }
            Err(err) => eprintln!("[pactocode] no pude reabrir la consola {}: {err}", c["titulo"].as_str().unwrap_or("")),
        }
    }
    // Con los números nuevos, para que la sesión siga guardada hasta que cada consola pinte su barra.
    let tmp = abiertas_fichero(e).with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(&nuevas).unwrap()).is_ok() {
        let _ = std::fs::rename(&tmp, abiertas_fichero(e));
    }
    refrescar(e);
}

/// Cada 2 s, por si una consola termina sola (se sale de la shell, Claude Code acaba), y para repartir peticiones.
pub fn vigilar(e: Arc<Estado>) {
    std::thread::spawn(move || loop {
        let l = refrescar(&e);
        repartir(&e, &l);
        std::thread::sleep(Duration::from_secs(2));
    });
}

/// ¿Trabaja en esta carpeta la sesión que está en `aqui`? La petición va a la sesión de la carpeta del proyecto; si
/// el proyecto no dice su carpeta (Agentes, la infraestructura), a las de la carpeta de PactoCode.
pub fn toca(carpeta: Option<&str>, aqui: &Path, pacto: Option<&Path>) -> bool {
    let aqui = aqui.canonicalize().unwrap_or_else(|_| aqui.to_path_buf());
    match carpeta.filter(|c| !c.is_empty()) {
        Some(c) => {
            let c = Path::new(c).canonicalize().unwrap_or_else(|_| c.into());
            aqui.starts_with(&c) || (aqui != casa() && c.starts_with(&aqui))
        }
        None => pacto.and_then(|b| b.canonicalize().ok()).is_some_and(|b| aqui.starts_with(b)),
    }
}

/// Las peticiones de la pantalla que nadie ha recogido se escriben en una consola de Claude Code de su proyecto que
/// esté esperando, como si la persona las tecleara (los canales de Claude Code pueden estar cerrados por la
/// organización; esto no depende de ellos). Una por consola y vuelta; la sesión la cierra con resolver_peticion.
fn repartir(e: &Estado, consolas: &Value) {
    e.soltar_olvidadas();
    let pend: Vec<Value> = e.peticiones.lock().unwrap().iter()
        .filter(|p| p["estado"] == "pendiente" && p["recogida"].is_null()).cloned().collect();
    if pend.is_empty() {
        return;
    }
    let pacto = Some(e.carpeta_propia());
    let mut usadas = std::collections::HashSet::new();
    for p in pend {
        let Some(id) = p["id"].as_u64() else { continue };
        // La carpeta, del modelo de ahora (las peticiones viejas no la llevan).
        let carpeta = p["sis"].as_str().and_then(|s| e.modelos.lock().unwrap().get(s)?["sistema"]["fuente"]["ruta"].as_str().map(String::from))
            .or_else(|| p["carpeta"].as_str().map(String::from));
        let libre = consolas.as_array().into_iter().flatten().find(|t| {
            t["orden"] != "shell" && t["viva"] == true && !usadas.contains(&t["id"].as_u64())
                && toca(carpeta.as_deref(), Path::new(t["cwd"].as_str().unwrap_or("")), pacto.as_deref())
                && estado_consola(e, t).as_deref() == Some("esperando")
        });
        let Some(t) = libre else { continue };
        usadas.insert(t["id"].as_u64());
        let texto = format!("Petición {id} desde la pantalla de PactoCode ({}): {}\n\nCuando acabes, ciérrala con la herramienta resolver_peticion de PactoCode (id {id}) con una respuesta corta para la persona.",
            p["sis"].as_str().unwrap_or(""), p["texto"].as_str().unwrap_or(""));
        // Pegado entre corchetes (bracketed paste) para que los saltos de línea no lo envíen a medias; luego, Intro.
        let teclas = format!("\x1b[200~{texto}\x1b[201~");
        if hablar(&e.datos, &json!({"op": "escribir", "id": t["id"], "texto": teclas})).is_ok() {
            std::thread::sleep(Duration::from_millis(300));
            let _ = hablar(&e.datos, &json!({"op": "escribir", "id": t["id"], "texto": "\r"}));
            e.recogida(&[id], t["pid"].as_u64().unwrap_or(0) as u32);
        }
    }
}

/// Si el agente de una consola trabaja o espera: lo que diga el propio agente (Claude Code) o, si no lo dice, lo que
/// dijo su último aviso (termina o espera: esperando; sigue: trabajando). None si no se sabe.
pub fn estado_consola(e: &Estado, t: &Value) -> Option<String> {
    let ag = crate::agente::de(t["orden"].as_str()?)?;
    if ag.puede().estado {
        return ag.sesion(t["pid"].as_u64()? as u32, t["cuenta"].as_str().unwrap_or("desarrollo")).map(|s| s.estado);
    }
    match e.ultimo_evento(t["id"].as_u64()?)?.as_str() {
        "termina" | "espera" => Some("esperando".into()),
        "sigue" => Some("trabajando".into()),
        _ => None,
    }
}

/// `cuentas.json` en la carpeta de datos: las cuentas elegidas a mano por proyecto ("" es PactoCode) y las reglas
/// "dueño en GitHub -> correo de la cuenta". El correo admite `*@dominio`.
fn ajustes(e: &Estado) -> Value {
    let mut v: Value = std::fs::read_to_string(e.datos.join("cuentas.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    if !v["reglas"].is_array() {
        v["reglas"] = json!([]);
    }
    if !v["proyectos"].is_object() {
        v["proyectos"] = json!({});
    }
    // El correo de cada cuenta indicado a mano: manda sobre el que se lee de su configuración (que puede estar viejo).
    if !v["correos"].is_object() {
        v["correos"] = json!({});
    }
    v
}

fn guardar_ajustes(e: &Estado, v: &Value) -> Result<(), String> {
    std::fs::write(e.datos.join("cuentas.json"), serde_json::to_vec_pretty(v).unwrap()).map_err(|x| x.to_string())
}

/// El dueño en GitHub del repositorio de una carpeta (solo lee `git remote`).
fn dueno_github(carpeta: &str) -> Option<String> {
    let o = nucleo::orden("git").args(["-C", carpeta, "remote", "get-url", "origin"]).output().ok()?;
    let u = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let resto = u.split_once("github.com").map(|(_, r)| r)?;
    // github.com/DUENO/repo, github.com:DUENO/repo o un alias de ssh como github.com-secundaria:DUENO/repo
    let resto = resto.trim_start_matches(|c: char| c != '/' && c != ':').trim_start_matches(['/', ':']);
    resto.split('/').next().filter(|d| !d.is_empty()).map(String::from)
}

fn casa_correo(patron: &str, correo: &str) -> bool {
    let (p, c) = (patron.to_lowercase(), correo.to_lowercase());
    match p.strip_prefix('*') { Some(dom) => c.ends_with(dom), None => p == c }
}

/// El agente con que se abren las consolas de un proyecto: el elegido (`cuentas.json`, `agentes`) o Claude Code.
pub fn agente_elegido(e: &Estado, sis: &str) -> &'static dyn crate::agente::Agente {
    ajustes(e)["agentes"][sis].as_str().and_then(crate::agente::de).unwrap_or(&crate::agente::Claude)
}

/// Elige el agente de un proyecto; vacío, vuelve a Claude Code. La cuenta elegida a mano era de otro agente: se olvida.
pub fn elegir_agente(e: &Estado, sis: &str, id: &str) -> Result<Value, String> {
    let mut aj = ajustes(e);
    if !aj["agentes"].is_object() {
        aj["agentes"] = json!({});
    }
    if id.is_empty() || id == "claude" {
        aj["agentes"].as_object_mut().unwrap().remove(sis);
    } else if crate::agente::de(id).is_none() {
        return Err(format!("No conozco el agente \"{id}\"."));
    } else {
        aj["agentes"][sis] = json!(id);
    }
    if let Some(p) = aj["proyectos"].as_object_mut() {
        p.remove(sis);
    }
    guardar_ajustes(e, &aj)?;
    Ok(cuenta(e, sis))
}

/// El correo indicado a mano de una cuenta: las de Claude Code, por su nombre (como siempre); las de otro agente,
/// "agente:cuenta".
fn clave_correo(ag: &dyn crate::agente::Agente, cuenta: &str) -> String {
    if ag.id() == "claude" { cuenta.to_string() } else { format!("{}:{cuenta}", ag.id()) }
}

/// Con qué agente y qué cuenta se abren las consolas de un proyecto, y por qué.
pub fn cuenta(e: &Estado, sis: &str) -> Value {
    cuenta_para(e, sis, agente_elegido(e, sis))
}

/// Con qué cuenta de un agente se abren las consolas de un proyecto, y por qué: la elegida a mano, la de la regla
/// "dueño en GitHub -> correo", la de su área (`~/Projects/areas.md`, solo Claude Code) o, si no, la misma con la que
/// corre PactoCode.
pub fn cuenta_para(e: &Estado, sis: &str, ag: &dyn crate::agente::Agente) -> Value {
    let todas = ag.cuentas();
    let claude = ag.id() == "claude";
    let propia = if claude {
        std::env::var("CLAUDE_CONFIG_DIR").ok().and_then(|d| Path::new(d.trim_end_matches('/')).file_name()?.to_str()?.strip_prefix(".claude-").map(String::from))
            .filter(|c| todas.contains(c)).unwrap_or_else(|| "desarrollo".into())
    } else {
        "desarrollo".into()
    };
    let carpeta = if sis.is_empty() { Some(e.carpeta_propia().to_string_lossy().into_owned()) }
        else { e.modelos.lock().unwrap().get(sis).and_then(|m| m["sistema"]["fuente"]["ruta"].as_str().map(String::from)) };
    let aj = ajustes(e);
    let correos: Vec<(String, Option<String>)> = todas.iter()
        .map(|t| (t.clone(), aj["correos"][clave_correo(ag, t)].as_str().filter(|c| c.contains('@')).map(String::from).or_else(|| ag.correo(t)))).collect();
    // Las áreas reparten cuentas de Claude Code.
    let area = carpeta.as_deref().filter(|_| claude).and_then(crate::agentes::cuenta_de_area).filter(|(_, c)| todas.contains(c));
    let dueno = carpeta.as_deref().and_then(dueno_github);
    let regla = dueno.as_ref().and_then(|d| aj["reglas"].as_array()?.iter().find(|r| r["github"].as_str().is_some_and(|g| g.eq_ignore_ascii_case(d))).cloned());
    let mut aviso = None;
    // Por la regla de GitHub: las cuentas con un correo que encaja; si hay varias, la del área.
    let por_regla = regla.as_ref().and_then(|r| {
        let patron = r["correo"].as_str().unwrap_or("");
        let validas: Vec<&String> = correos.iter().filter(|(_, c)| c.as_deref().is_some_and(|c| casa_correo(patron, c))).map(|(t, _)| t).collect();
        if validas.is_empty() {
            aviso = Some(format!("La regla de {} pide una cuenta de {} con el correo {patron} y no hay ninguna en esta máquina. {}",
                r["github"].as_str().unwrap_or(""), ag.nombre(), ag.como_crear_cuenta()));
            return None;
        }
        Some(area.as_ref().and_then(|(_, a)| validas.iter().find(|t| **t == a)).copied().unwrap_or(validas[0]).clone())
    });
    // La automática se calcula siempre: con una elegida a mano, el selector sigue diciendo cuál pondría sin ella.
    let (ca, porque_a) = if let Some(c) = por_regla {
        (c, format!("el repo es de {} en GitHub", dueno.clone().unwrap_or_default()))
    } else if let Some((nombre, c)) = area.clone() {
        (c, format!("la del área {nombre}"))
    } else {
        (propia, "la de PactoCode".to_string())
    };
    let (c, porque) = match aj["proyectos"][sis].as_str().filter(|c| todas.iter().any(|t| t == c)) {
        Some(c) => (c.to_string(), "elegida por ti".to_string()),
        None => (ca.clone(), porque_a.clone()),
    };
    // La sesión iniciada de verdad en cada cuenta (la que el agente tiene guardada en su carpeta: oauthAccount del
    // .claude.json en Claude Code): con ella entran sus consolas. Si no es el correo indicado a mano, o dos cuentas tienen
    // la misma, se dice: el selector no puede prometer otra cosa.
    let sesiones: Vec<(String, Option<String>)> = todas.iter().map(|t| (t.clone(), ag.correo(t))).collect();
    let mano = |t: &str| aj["correos"][clave_correo(ag, t)].as_str().filter(|m| m.contains('@')).map(String::from);
    let mut avisos = Vec::new();
    for (t, s) in &sesiones {
        let Some(s) = s else { continue };
        if let Some(m) = mano(t).filter(|m| !m.eq_ignore_ascii_case(s)) {
            avisos.push(format!("La cuenta {t} tiene iniciada la sesión de {s}, no la de {m}: sus consolas entran como {s}. Para volver a {m}: {}", como_login(ag, t, &m)));
        }
        if let Some((o, _)) = sesiones.iter().find(|(o, so)| o < t && so.as_deref().is_some_and(|so| so.eq_ignore_ascii_case(s))) {
            avisos.push(format!("Las cuentas {o} y {t} tienen iniciada la misma sesión, {s}: elegir una u otra no cambia de usuario."));
        }
    }
    json!({"agente": ag.id(), "agente_nombre": ag.nombre(), "empresa": ag.empresa(), "agentes": crate::agente::lista(),
        "cuenta": c, "porque": porque, "auto": {"cuenta": ca, "porque": porque_a}, "aviso": aviso, "avisos_cuentas": avisos, "github": dueno, "reglas": aj["reglas"],
        "cuentas": correos.iter().zip(&sesiones).map(|((t, co), (_, se))| json!({"cuenta": t, "correo": co, "sesion": se,
            "a_mano": aj["correos"][clave_correo(ag, t)].is_string(),
            "distinta": matches!((mano(t), se), (Some(m), Some(s)) if !m.eq_ignore_ascii_case(s)),
            "nivel": if claude { json!(crate::agentes::nivel_cuota(t)) } else { json!("SIN") }})).collect::<Vec<_>>()})
}

/// Cómo se inicia en una cuenta la sesión de otro correo. En Claude Code, la orden exacta con su carpeta (`~/.claude` es
/// la de siempre); en los demás agentes, dónde: cada uno inicia sesión a su manera.
fn como_login(ag: &dyn crate::agente::Agente, cuenta: &str, correo: &str) -> String {
    if ag.id() != "claude" {
        return format!("inicia en {} la sesión de {correo} con la cuenta {cuenta} (su carpeta: {}).", ag.nombre(), ag.config(cuenta).display());
    }
    let dir = ag.config(cuenta);
    let orden = if dir == casa().join(".claude") { "claude".to_string() }
        else { format!("CLAUDE_CONFIG_DIR={} claude", dir.display().to_string().replacen(&casa().display().to_string(), "~", 1)) };
    format!("en una shell, {orden} y /login con {correo}.")
}

/// Elige a mano la cuenta de un proyecto (del agente del proyecto); vacía, vuelve a la automática.
pub fn elegir_cuenta(e: &Estado, sis: &str, c: &str) -> Result<Value, String> {
    let mut aj = ajustes(e);
    let ag = agente_elegido(e, sis);
    if c.is_empty() {
        aj["proyectos"].as_object_mut().unwrap().remove(sis);
    } else if !ag.cuentas().iter().any(|t| t == c) {
        return Err(format!("No hay ninguna cuenta \"{c}\" de {} en esta máquina.", ag.nombre()));
    } else {
        aj["proyectos"][sis] = json!(c);
    }
    guardar_ajustes(e, &aj)?;
    Ok(cuenta(e, sis))
}

/// El gancho de avisos de los agentes, al día en la carpeta de datos (los ganchos de Codex y Gemini lo llaman ahí).
pub fn script_aviso(e: &Estado) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let f = e.datos.join("pactocode-aviso.sh");
    let texto = include_str!("../avisos/pactocode-aviso.sh");
    if std::fs::read_to_string(&f).ok().as_deref() != Some(texto) {
        std::fs::write(&f, texto).map_err(|x| x.to_string())?;
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).map_err(|x| x.to_string())?;
    }
    Ok(f)
}

/// "Conectar" un agente con PactoCode: añadir a su configuración los ganchos de "Te necesita" y, si no se le puede
/// pasar al lanzarlo, el MCP de PactoCode. Sin `aplicar`, solo dice qué fichero cambiaría y cómo quedaría, para
/// enseñarlo antes; con `aplicar`, lo escribe (con una copia `.antes-pactocode` del que había).
/// Los agentes instalados en esta máquina, cada uno con sus cuentas: su correo y si ya tiene los ganchos de PactoCode
/// (Te necesita). [{id, nombre, cuentas: [{cuenta, correo, conectado}]}]
pub fn conexiones(e: &Estado) -> Value {
    let (aviso, exe) = (script_aviso(e).ok(), ejecutable().ok());
    json!(crate::agente::todos().iter().filter(|a| a.programa().is_some()).map(|a| json!({"id": a.id(), "nombre": a.nombre(),
        "cuentas": a.cuentas().iter().map(|c| json!({"cuenta": c, "correo": a.correo(c),
            "conectado": match (&aviso, &exe) { (Some(av), Some(x)) => json!(a.conectar(c, av, x).is_none()), _ => Value::Null }})).collect::<Vec<_>>()})).collect::<Vec<_>>())
}

pub fn conectar_agente(e: &Estado, id: &str, cuenta: &str, aplicar: bool) -> Result<Value, String> {
    let ag = crate::agente::de(id).ok_or("No conozco ese agente.")?;
    if !ag.cuentas().iter().any(|c| c == cuenta) {
        return Err(format!("No hay ninguna cuenta \"{cuenta}\" de {} en esta máquina.", ag.nombre()));
    }
    let exe = ejecutable().map_err(|x| x.to_string())?;
    let aviso = script_aviso(e)?;
    let Some((f, nuevo)) = ag.conectar(cuenta, &aviso, &exe) else {
        return Ok(json!({"hecho": true, "que": format!("{} ya está conectado con PactoCode en esta cuenta.", ag.nombre())}));
    };
    let antes = std::fs::read_to_string(&f).ok();
    if !aplicar {
        return Ok(json!({"hecho": false, "fichero": f, "antes": antes, "despues": nuevo}));
    }
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|x| x.to_string())?;
    }
    if let Some(a) = &antes {
        std::fs::write(f.with_extension("json.antes-pactocode"), a).map_err(|x| x.to_string())?;
    }
    let tmp = f.with_extension("json.tmp");
    std::fs::write(&tmp, &nuevo).map_err(|x| x.to_string())?;
    std::fs::rename(&tmp, &f).map_err(|x| x.to_string())?;
    Ok(json!({"hecho": true, "fichero": f, "que": format!("{} conectado: avisa a Te necesita{}.", ag.nombre(), if ag.puede().mcp_por_orden { "" } else { " y usa el MCP de PactoCode" })}))
}

/// Cambia las reglas "dueño en GitHub -> correo de la cuenta" y, si vienen, los correos de las cuentas.
pub fn cambiar_reglas(e: &Estado, reglas: &Value, correos: &Value) -> Result<Value, String> {
    let l: Vec<Value> = reglas.as_array().ok_or("Faltan las reglas.")?.iter()
        .filter_map(|r| {
            let g = r["github"].as_str()?.trim();
            let c = r["correo"].as_str()?.trim();
            (!g.is_empty() && c.contains('@')).then(|| json!({"github": g, "correo": c}))
        }).collect();
    let mut aj = ajustes(e);
    aj["reglas"] = json!(l);
    if let Some(m) = correos.as_object() {
        // Las claves válidas: las cuentas de cada agente ("cuenta" para Claude Code, "agente:cuenta" para los demás).
        let todas: Vec<String> = crate::agente::todos().iter().flat_map(|a| a.cuentas().into_iter().map(|t| clave_correo(*a, &t))).collect();
        // Solo se cambian los agentes que vienen; los correos de los demás se quedan.
        let grupo = |k: &str| k.split_once(':').map(|(a, _)| a.to_string()).unwrap_or_default();
        let vienen: std::collections::HashSet<String> = m.keys().map(|k| grupo(k)).collect();
        let mut c: serde_json::Map<String, Value> = aj["correos"].as_object().cloned().unwrap_or_default().into_iter().filter(|(k, _)| !vienen.contains(&grupo(k))).collect();
        for (k, v) in m {
            if let Some(v) = v.as_str().map(str::trim).filter(|v| v.contains('@')) {
                if todas.contains(k) {
                    c.insert(k.clone(), json!(v));
                }
            }
        }
        aj["correos"] = Value::Object(c);
    }
    guardar_ajustes(e, &aj)?;
    Ok(aj["reglas"].clone())
}

/// Abre una consola. `que`: un agente ("claude", "codex", "gemini"; "agente" = el del proyecto), conectado a PactoCode, o "shell". `sis`: el proyecto, para la carpeta.
pub fn abrir(e: &Arc<Estado>, sis: &str, que: &str) -> Result<Value, String> {
    abrir_en(e, sis, que, None, None, None)
}

/// Como `abrir`, pero en otra carpeta (la de una tarea), con otro título y, para Claude Code, un primer mensaje.
pub fn abrir_en(e: &Arc<Estado>, sis: &str, que: &str, carpeta: Option<PathBuf>, titulo_dado: Option<String>, primer: Option<String>) -> Result<Value, String> {
    abrir_con(e, sis, que, carpeta, titulo_dado, primer, None)
}

/// `vuelta`: una consola guardada en `consolas.json` que se reabre con su título, su cuenta y su sesión.
fn abrir_con(e: &Arc<Estado>, sis: &str, que: &str, carpeta: Option<PathBuf>, titulo_dado: Option<String>, primer: Option<String>, vuelta: Option<&Value>) -> Result<Value, String> {
    // El agente: el de la consola (Claude Code, Codex…); "agente", el del proyecto; para una shell, también el del
    // proyecto, cuya cuenta hereda.
    let ag = match que {
        "shell" | "agente" => agente_elegido(e, sis),
        id => crate::agente::de(id).ok_or("Solo hay consolas de un agente (Claude Code, Codex CLI, Gemini CLI) o de \"shell\".")?,
    };
    // La cuenta: la de la consola que vuelve, si sigue en esta máquina; si no, la que toca al proyecto.
    let cu = vuelta.and_then(|v| v["cuenta"].as_str()).filter(|c| !c.is_empty() && ag.config(c).is_dir()).map(String::from)
        .unwrap_or_else(|| cuenta_para(e, sis, ag)["cuenta"].as_str().unwrap_or("desarrollo").to_string());
    let titulo_dado = titulo_dado.or_else(|| vuelta.and_then(|v| v["titulo"].as_str()).map(String::from));
    let (cwd, nombre) = if sis.is_empty() {
        (e.carpeta_propia(), "PactoCode".to_string())
    } else {
        let m = e.modelos.lock().unwrap().get(sis).cloned().ok_or(format!("No conozco el sistema {sis}."))?;
        let ruta = m["sistema"]["fuente"]["ruta"].as_str().ok_or("Este sistema no dice dónde está su código.")?.to_string();
        (PathBuf::from(ruta), m["sistema"]["nombre"].as_str().unwrap_or(sis).to_string())
    };
    let cwd = carpeta.unwrap_or(cwd);
    let cwd = cwd.canonicalize().map_err(|_| format!("La carpeta {} no está en esta máquina.", cwd.display()))?;
    // Un .pacto suelto es un sistema cuya ruta es un fichero: su consola, en la carpeta que lo contiene.
    let cwd = if cwd.is_file() { cwd.parent().map(Path::to_path_buf).unwrap_or(cwd) } else { cwd };
    if !cwd.starts_with(casa()) || !cwd.is_dir() {
        return Err("Solo se abren consolas en carpetas dentro de tu carpeta personal.".into());
    }
    let que = if que == "agente" { ag.id() } else { que };
    let (programa, args): (String, Vec<String>) = if que == "shell" {
        (std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into()), vec!["-l".into()])
    } else {
        let n = match (vuelta.and_then(|v| v["nombre"].as_str()), &titulo_dado) {
            // Hasta la 0.2.1 los nombres acababan así; al reabrir una de entonces, se quita.
            (Some(n), _) => n.trim_end_matches(" (desde PactoCode)").to_string(),
            (None, Some(t)) if vuelta.is_none() => format!("{t} de {nombre}"),
            _ => nombre.clone(),
        };
        let programa = ag.programa().ok_or(format!("No encuentro {} en esta máquina. Instálalo o ponlo en el PATH.", ag.nombre()))?;
        let exe = ejecutable().map_err(|x| x.to_string())?;
        // La conversación de antes del apagón, si el agente la guardó.
        let reanudar = vuelta.and_then(|v| v["sesion"].as_str()).filter(|s| ag.puede().reanudar && ag.guardada(&cu, s));
        let primer = primer.as_deref().filter(|_| ag.puede().primer_mensaje);
        let opciones: Vec<String> = vuelta.and_then(|v| v["opciones"].as_array()).into_iter().flatten().filter_map(|o| o.as_str().map(String::from)).collect();
        let args = ag.orden(&crate::agente::Lanzar { cwd: &cwd, nombre: &n, datos: &e.datos, pactocode: &exe, reanudar, opciones: &opciones, primer })?;
        (programa.to_string_lossy().into_owned(), args)
    };
    asegurar(e)?;
    // El número sigue al más alto de las consolas abiertas, no a cuántas hay: tras cerrar "Claude 2" de tres, la
    // nueva sería otra "Claude 3", y "Te necesita" y las pestañas no sabrían distinguirlas.
    let base = if que == "shell" { "Shell" } else { ag.nombre().split(' ').next().unwrap_or("Agente") };
    let n = refrescar(e).as_array().map(|l| l.iter().filter(|t| t["sis"] == sis && t["orden"] == que)
        .filter_map(|t| t["titulo"].as_str()?.strip_prefix(base)?.trim().parse::<u64>().ok()).max().unwrap_or(0)).unwrap_or(0);
    let titulo = titulo_dado.unwrap_or_else(|| format!("{base} {}", n + 1));
    // La cuenta del agente (para Claude Code, CLAUDE_CONFIG_DIR). Vale también para la shell: un agente lanzado desde
    // ella usa esa cuenta.
    let mut env = json!({"TERM": "xterm-256color", "COLORTERM": "truecolor", "PACTOCODE_PUERTO": e.puerto.to_string()});
    // La carpeta del agente, delante en el PATH: si es de npm o nvm, necesita el node de al lado.
    if que != "shell" {
        if let Some(d) = Path::new(&programa).parent() {
            let resto = std::env::var_os("PATH").unwrap_or_default();
            let todo = std::env::join_paths(std::iter::once(d.to_path_buf()).chain(std::env::split_paths(&resto))).unwrap_or(resto);
            env["PATH"] = json!(todo.to_string_lossy());
        }
    }
    let mut quitar = vec![];
    // Lo que entra de la página es UTF-8: sin un idioma UTF-8 (un servicio o una sesión ssh que no lo pasan), la
    // shell y Claude Code no saben leer las tildes. El idioma de los mensajes (LANG) se respeta.
    if !utf8(&locale_efectivo()) {
        env["LC_CTYPE"] = json!("C.UTF-8");
        quitar.push("LC_ALL");
    }
    let en = ag.entorno(&cu);
    quitar.extend(en.quitar.iter().map(String::as_str));
    for (k, v) in &en.fijar {
        env[k.as_str()] = json!(v);
    }
    // Un fichero propio de la consola, donde la barra de estado de Claude Code deja su cuenta, modelo, contexto y uso
    // (PACTOCODE_BARRA, ver statusline-command.sh). Su número lo da el proceso de las consolas al abrirla: entonces
    // se enlaza como c<número>.json, que es como lo busca `barras`.
    let dir = e.datos.join("barras");
    let _ = std::fs::create_dir_all(&dir);
    let ficha = dir.join(format!("f{}.json", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    env["PACTOCODE_BARRA"] = json!(ficha.to_string_lossy());
    let r = hablar(&e.datos, &json!({"op": "abrir", "programa": programa, "args": args, "cwd": cwd, "sis": sis, "orden": que, "titulo": titulo,
        "cuenta": cu, "env": env, "quitar": quitar}))?;
    if let Some(err) = r["error"].as_str() {
        return Err(err.to_string());
    }
    if let Some(id) = r["id"].as_u64() {
        let enlace = dir.join(format!("c{id}.json"));
        let _ = std::fs::remove_file(&enlace);
        let _ = std::os::unix::fs::symlink(&ficha, &enlace);
    }
    refrescar(e);
    Ok(r)
}

/// Lo último que dejó la barra de estado de cada consola abierta: {número: {correo, nombre, modelo, contexto, rl…}}.
/// Las fichas de consolas que ya no existen se borran.
pub fn barras(e: &Estado) -> Value {
    let dir = e.datos.join("barras");
    let ids: Vec<u64> = e.terminales.lista().as_array().map(|l| l.iter().filter_map(|t| t["id"].as_u64()).collect()).unwrap_or_default();
    let mut m = serde_json::Map::new();
    for id in &ids {
        if let Some(v) = std::fs::read_to_string(dir.join(format!("c{id}.json"))).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            m.insert(id.to_string(), v);
        }
    }
    // Limpieza: los enlaces de consolas cerradas y sus fichas.
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for d in rd.flatten() {
            let n = d.file_name().to_string_lossy().into_owned();
            if let Some(id) = n.strip_prefix('c').and_then(|x| x.strip_suffix(".json")).and_then(|x| x.parse::<u64>().ok()) {
                if !ids.contains(&id) && !ids.is_empty() {
                    if let Ok(f) = std::fs::read_link(d.path()) { let _ = std::fs::remove_file(f); }
                    let _ = std::fs::remove_file(d.path());
                }
            }
        }
    }
    Value::Object(m)
}

/// El idioma de los caracteres que vería un programa: LC_ALL, si no LC_CTYPE, si no LANG.
fn locale_efectivo() -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default()
}

fn utf8(l: &str) -> bool {
    let l = l.to_ascii_lowercase().replace('-', "");
    l.ends_with(".utf8") || l.contains(".utf8@")
}

/// Guarda una imagen pegada en la consola `id` y escribe su ruta como un pegado (entre corchetes), que es como Claude
/// Code reconoce una imagen arrastrada. Las de más de una semana se borran.
pub fn pegar_imagen(e: &Estado, id: u64, ext: &str, datos: &[u8]) -> Result<String, String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if datos.is_empty() {
        return Err("La imagen está vacía.".into());
    }
    if !existe(e, id) {
        return Err("Esa consola no existe.".into());
    }
    let dir = e.datos.join("pegadas");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|x| x.to_string())?;
    if let Ok(l) = std::fs::read_dir(&dir) {
        for f in l.flatten() {
            if f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d > Duration::from_secs(7 * 86400)) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    let ahora = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let ruta = dir.join(format!("pegada-{}-{:03}.{ext}", ahora.as_secs(), ahora.subsec_millis()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&ruta).map_err(|x| x.to_string())?;
    f.write_all(datos).map_err(|x| x.to_string())?;
    let ruta = ruta.to_string_lossy().into_owned();
    let r = hablar(&e.datos, &json!({"op": "escribir", "id": id, "texto": format!("\x1b[200~{ruta}\x1b[201~")}))?;
    match r["error"].as_str() {
        Some(err) => Err(err.to_string()),
        None => Ok(ruta),
    }
}

/// Una imagen del disco por su ruta entera (o desde `~/`): sus bytes, su tipo y cuándo cambió. Solo si por dentro es un
/// PNG, JPEG, GIF o WebP de verdad, diga lo que diga su nombre: así no sirve para leer otra cosa.
pub fn imagen_de(ruta: &str) -> Option<(Vec<u8>, &'static str, u128)> {
    use std::io::Read;
    let ruta = match ruta.strip_prefix("~/") {
        Some(r) => std::path::PathBuf::from(std::env::var_os("HOME")?).join(r),
        None => std::path::PathBuf::from(ruta),
    };
    let m = std::fs::metadata(&ruta).ok()?;
    if !ruta.is_absolute() || !m.is_file() || m.len() > 30 << 20 {
        return None;
    }
    let mut f = std::fs::File::open(&ruta).ok()?;
    let mut b = Vec::new();
    (&mut f).take(12).read_to_end(&mut b).ok()?;
    let tipo = match &b[..] {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P'] => "image/webp",
        _ => return None,
    };
    f.take(30 << 20).read_to_end(&mut b).ok()?;
    let fecha = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    Some((b, tipo, fecha))
}

/// Qué fichero es cada "[Image #N]" de la consola `id`, si es de Claude Code.
pub fn pegadas(e: &Estado, id: u64) -> Value {
    leer_abiertas(e).iter().find(|t| t["id"].as_u64() == Some(id) && t["orden"] == "claude").and_then(|t| t["sesion"].as_str())
        .map_or_else(|| json!({}), crate::agentes::pegadas_de)
}

fn argumentos(pid: u64) -> Vec<String> {
    std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default()
        .split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

/// El estado, el padre y el arranque de un proceso (`/proc/PID/stat`). El nombre va entre paréntesis y puede llevar espacios.
fn proceso(pid: u64) -> Option<(String, u64, String)> {
    let t = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let c: Vec<&str> = t.rsplit_once(')')?.1.split_whitespace().collect();
    Some((c.first()?.to_string(), c.get(1)?.parse().ok()?, c.get(19)?.to_string()))
}

/// El proyecto cuya carpeta contiene esta, el más de dentro; "" (Inicio) si ninguno.
fn sistema_de(e: &Estado, carpeta: &Path) -> String {
    e.modelos.lock().unwrap().iter()
        .filter_map(|(id, m)| Some((Path::new(m["sistema"]["fuente"]["ruta"].as_str()?).canonicalize().ok()?, id.clone())))
        .filter(|(r, _)| r.is_dir() && *r != casa() && carpeta.starts_with(r))
        .max_by_key(|(r, id)| (r.components().count(), std::cmp::Reverse(id.clone()))).map(|(_, id)| id).unwrap_or_default()
}

/// Trae a una consola la sesión de Claude Code que corre en otra terminal. Un proceso no se puede cambiar de terminal:
/// se cierra (SIGTERM, y nunca a la fuerza) y se reanuda aquí con su cuenta, su nombre, sus permisos y su modelo. Si
/// está trabajando no se toca sin `aunque_trabaje`: se le cortaría lo que tenga a medias.
pub fn traer(e: &Arc<Estado>, pid: u64, aunque_trabaje: bool) -> Result<Value, String> {
    // Dos pulsaciones seguidas la abrirían dos veces.
    static UNA: Mutex<()> = Mutex::new(());
    let _una = UNA.lock().unwrap_or_else(|x| x.into_inner());
    let s = crate::agentes::sesion_viva(pid).ok_or("Esa sesión ya no está abierta.")?;
    // ¿Está ya en una consola de aquí, ella o la shell desde la que se lanzó? Se enseña esa.
    let cons = refrescar(e);
    let mut p = pid;
    while p > 1 {
        if let Some(t) = cons.as_array().into_iter().flatten().find(|t| t["viva"] == true && t["pid"].as_u64() == Some(p)) {
            return Ok(json!({"id": t["id"], "ya": true}));
        }
        p = proceso(p).map_or(0, |x| x.1);
    }
    let ag = &crate::agente::Claude as &dyn crate::agente::Agente;
    let args = argumentos(pid);
    let es_claude = args.iter().take(2).any(|a| Path::new(a).file_name().is_some_and(|n| n == "claude"));
    let arranque = proceso(pid).map(|x| x.2);
    if !es_claude || (s.arranque.is_some() && s.arranque != arranque) {
        return Err("Ese proceso ya no es la sesión de Claude Code que era.".into());
    }
    if !s.interactiva {
        return Err("Esa sesión no está en una terminal (va en segundo plano o la lleva otro programa): no se puede traer.".into());
    }
    if !ag.guardada(&s.cuenta, &s.id) {
        return Err("Esa sesión aún no tiene conversación guardada: si la cierro, se pierde.".into());
    }
    let cwd = Path::new(&s.carpeta).canonicalize().ok().filter(|c| c.is_dir() && c.starts_with(casa()))
        .ok_or_else(|| format!("Su carpeta, {}, no está dentro de tu carpeta personal.", s.carpeta))?;
    if ag.programa().is_none() {
        return Err("No encuentro Claude Code en esta máquina.".into());
    }
    // Las consolas tienen que contestar antes de cerrar nada.
    asegurar(e)?;
    if s.estado != "idle" && !aunque_trabaje {
        return Ok(json!({"trabaja": true, "aviso": format!("\"{}\" {}. Al traerla se corta. Pulsa otra vez para traerla igualmente.", s.nombre,
            match s.estado.as_str() { "busy" => "está trabajando", "shell" => "tiene una orden en marcha", _ => "no está en reposo" })}));
    }
    let vuelta = json!({"cuenta": s.cuenta, "titulo": s.nombre, "nombre": s.nombre, "sesion": s.id, "opciones": ag.opciones(&args)});
    if !nucleo::orden("kill").args(["-TERM", &pid.to_string()]).status().is_ok_and(|x| x.success()) {
        return Err("No he podido cerrar la sesión donde estaba. Sigue abierta allí.".into());
    }
    let t0 = Instant::now();
    // Muerta es que ya no está, que es otra con su número o que solo falta que su padre la recoja (Z).
    while proceso(pid).is_some_and(|x| x.0 != "Z" && Some(&x.2) == arranque.as_ref()) {
        if t0.elapsed() > Duration::from_secs(15) {
            return Err(format!("\"{}\" no termina de cerrarse. No la abro aquí para no tenerla dos veces: ciérrala con /exit y vuelve a intentarlo.", s.nombre));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    abrir_con(e, &sistema_de(e, &cwd), "claude", Some(cwd), None, None, Some(&vuelta))
        .map_err(|x| format!("La sesión se ha cerrado, pero no he podido abrirla aquí: {x} Su conversación está guardada: claude --resume {}", s.id))
}

pub fn cerrar(e: &Estado, id: u64) -> Result<Value, String> {
    let r = hablar(&e.datos, &json!({"op": "cerrar", "id": id})).map_err(|_| "Esa consola no existe.".to_string())?;
    refrescar(e);
    match r["error"].as_str() {
        Some(err) => Err(err.to_string()),
        None => Ok(json!({"ok": true})),
    }
}

pub fn existe(e: &Estado, id: u64) -> bool {
    refrescar(e).as_array().is_some_and(|l| l.iter().any(|t| t["id"].as_u64() == Some(id)))
}

/// El WebSocket de una consola, empalmado con el proceso de las consolas: primero lo que ya había en pantalla, luego
/// en directo. Entra texto JSON: {"in": "teclas"} o {"tam": [columnas, filas]}.
pub async fn conectar(e: Arc<Estado>, id: u64, mut ws: WebSocket) {
    let datos = e.datos.clone();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(s) = tokio::net::UnixStream::connect(socket(&datos)).await else { return };
    let (mut rd, mut wr) = s.into_split();
    if wr.write_all(format!("{}\n", json!({"op": "conectar", "id": id})).as_bytes()).await.is_err() {
        return;
    }
    let mut buf = vec![0u8; 16384];
    loop {
        tokio::select! {
            n = rd.read(&mut buf) => match n {
                Ok(0) | Err(_) => break,
                Ok(n) => if ws.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() { break },
            },
            m = ws.recv() => match m {
                Some(Ok(Message::Text(t))) => {
                    // Una orden por línea: JSON.stringify no deja saltos de línea sueltos, pero por si acaso.
                    let linea = t.replace('\n', "\\n");
                    // Escribir en una consola es atenderla: su aviso de "te necesita" se quita.
                    if linea.starts_with("{\"in\"") {
                        e.quitar_aviso(id);
                    }
                    if wr.write_all(format!("{linea}\n").as_bytes()).await.is_err() { break }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
        }
    }
}

/* ------------------------------------------------------------------------------------------------------------- */
/* El proceso de las consolas (`pactocode --consolas`).                                                            */
/* ------------------------------------------------------------------------------------------------------------- */

struct Term {
    id: u64,
    sis: String,
    pid: u32,
    titulo: String,
    cuenta: String,
    cwd: String,
    orden: String,
    creado: u64,
    escritor: Mutex<Box<dyn Write + Send>>,
    maestro: Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    hijo: Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
    memoria: Mutex<Vec<u8>>,
    mirones: Mutex<Vec<std::sync::mpsc::Sender<Vec<u8>>>>,
    viva: std::sync::atomic::AtomicBool,
}

type Lista = Arc<Mutex<std::collections::BTreeMap<u64, Arc<Term>>>>;

fn ficha(t: &Term) -> Value {
    // El tamaño de la consola de verdad (columnas, filas): la página pinta a ese tamaño las pestañas que no se ven y lo
    // que ya había en pantalla al conectar, porque los programas colocan el texto contando con él.
    let tam = t.maestro.lock().ok().and_then(|m| m.get_size().ok()).map(|s| json!([s.cols, s.rows]));
    json!({"id": t.id, "sis": t.sis, "pid": t.pid, "titulo": t.titulo, "cuenta": t.cuenta, "cwd": t.cwd, "orden": t.orden, "creado": t.creado,
        "viva": t.viva.load(std::sync::atomic::Ordering::Relaxed), "tam": tam})
}

pub fn demonio(datos: PathBuf) {
    let sock = socket(&datos);
    if UnixStream::connect(&sock).is_ok() {
        return; // ya hay otro
    }
    let _ = std::fs::remove_file(&sock);
    let viejo = unsafe { libc_umask(0o177) };
    let Ok(l) = UnixListener::bind(&sock) else { return };
    unsafe { libc_umask(viejo) };
    let lista: Lista = Default::default();
    let siguiente = Arc::new(std::sync::atomic::AtomicU64::new(0));
    // Sin consolas durante 15 minutos, se va.
    {
        let (lista, sock) = (lista.clone(), sock.clone());
        std::thread::spawn(move || {
            let mut vacio = Instant::now();
            loop {
                std::thread::sleep(Duration::from_secs(30));
                if !lista.lock().unwrap().is_empty() {
                    vacio = Instant::now();
                } else if vacio.elapsed() > Duration::from_secs(900) {
                    let _ = std::fs::remove_file(&sock);
                    std::process::exit(0);
                }
            }
        });
    }
    for c in l.incoming().flatten() {
        let (lista, siguiente) = (lista.clone(), siguiente.clone());
        std::thread::spawn(move || atender(c, lista, siguiente));
    }
}

extern "C" {
    #[link_name = "umask"]
    fn libc_umask(mask: u32) -> u32;
    fn setsid() -> i32;
}

/// `pactocode --consolas-fuera`: arranca `--consolas` en una sesión nueva y se va enseguida.
pub fn lanzar_fuera() {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = ejecutable() else { return };
    let mut c = nucleo::orden(exe);
    c.arg("--consolas").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    unsafe {
        c.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
    let _ = c.spawn();
}

fn atender(c: UnixStream, lista: Lista, siguiente: Arc<std::sync::atomic::AtomicU64>) {
    let Ok(mut salida) = c.try_clone() else { return };
    let mut entrada = BufReader::new(c);
    let mut linea = String::new();
    if entrada.read_line(&mut linea).is_err() {
        return;
    }
    let orden: Value = serde_json::from_str(&linea).unwrap_or_default();
    let responder = |s: &mut UnixStream, v: Value| { let _ = writeln!(s, "{v}"); };
    match orden["op"].as_str().unwrap_or("") {
        "lista" => {
            let v: Vec<Value> = lista.lock().unwrap().values().map(|t| ficha(t)).collect();
            responder(&mut salida, json!(v));
        }
        "abrir" => match arrancar(&orden, &lista, &siguiente) {
            Ok(t) => responder(&mut salida, json!({"id": t.id, "titulo": t.titulo})),
            Err(err) => responder(&mut salida, json!({"error": err})),
        },
        "cerrar" => {
            let t = orden["id"].as_u64().and_then(|i| lista.lock().unwrap().remove(&i));
            match t {
                Some(t) => {
                    let _ = t.hijo.lock().unwrap().kill();
                    responder(&mut salida, json!({"ok": true}));
                }
                None => responder(&mut salida, json!({"error": "Esa consola no existe."})),
            }
        }
        "escribir" => {
            let t = orden["id"].as_u64().and_then(|i| lista.lock().unwrap().get(&i).cloned());
            match (t, orden["texto"].as_str()) {
                (Some(t), Some(x)) => {
                    let _ = t.escritor.lock().unwrap().write_all(x.as_bytes());
                    responder(&mut salida, json!({"ok": true}));
                }
                _ => responder(&mut salida, json!({"error": "Esa consola no existe."})),
            }
        }
        "conectar" => {
            let Some(t) = orden["id"].as_u64().and_then(|i| lista.lock().unwrap().get(&i).cloned()) else { return };
            let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
            {
                // Lo que ya había y el directo, sin perder nada entre medias.
                let m = t.memoria.lock().unwrap();
                if salida.write_all(&m).is_err() {
                    return;
                }
                t.mirones.lock().unwrap().push(tx);
            }
            std::thread::spawn(move || {
                for b in rx {
                    if salida.write_all(&b).is_err() {
                        break;
                    }
                }
            });
            for l in entrada.lines() {
                let Ok(l) = l else { break };
                let v: Value = serde_json::from_str(&l).unwrap_or_default();
                if let Some(i) = v["in"].as_str() {
                    let _ = t.escritor.lock().unwrap().write_all(i.as_bytes());
                }
                if let (Some(c), Some(f)) = (v["tam"][0].as_u64(), v["tam"][1].as_u64()) {
                    let _ = t.maestro.lock().unwrap().resize(portable_pty::PtySize { rows: f.clamp(5, 300) as u16, cols: c.clamp(20, 500) as u16, pixel_width: 0, pixel_height: 0 });
                }
            }
        }
        _ => responder(&mut salida, json!({"error": "Orden desconocida: este proceso de consolas es de una versión anterior."})),
    }
}

fn arrancar(o: &Value, lista: &Lista, siguiente: &std::sync::atomic::AtomicU64) -> Result<Arc<Term>, String> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    let programa = o["programa"].as_str().ok_or("Falta el programa.")?;
    let mut cmd = CommandBuilder::new(programa);
    for a in o["args"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        cmd.arg(a);
    }
    let cwd = o["cwd"].as_str().ok_or("Falta la carpeta.")?;
    cmd.cwd(cwd);
    for k in o["quitar"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        cmd.env_remove(k);
    }
    for (k, v) in o["env"].as_object().into_iter().flatten() {
        if let Some(v) = v.as_str() {
            cmd.env(k, v);
        }
    }
    let par = native_pty_system().openpty(PtySize { rows: 30, cols: 110, pixel_width: 0, pixel_height: 0 }).map_err(|x| x.to_string())?;
    let hijo = par.slave.spawn_command(cmd).map_err(|x| format!("No puedo arrancar {programa}: {x}"))?;
    let pid = hijo.process_id().unwrap_or(0);
    drop(par.slave);
    let mut lector = par.master.try_clone_reader().map_err(|x| x.to_string())?;
    let escritor = par.master.take_writer().map_err(|x| x.to_string())?;
    let id = siguiente.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let t = Arc::new(Term {
        id, sis: o["sis"].as_str().unwrap_or("").into(), pid, titulo: o["titulo"].as_str().unwrap_or("Consola").into(), cuenta: o["cuenta"].as_str().unwrap_or("").into(), cwd: cwd.into(),
        orden: o["orden"].as_str().unwrap_or("").into(), creado: crate::servidor::ts(), escritor: Mutex::new(escritor),
        maestro: Mutex::new(par.master), hijo: Mutex::new(hijo), memoria: Mutex::new(Vec::new()), mirones: Mutex::new(Vec::new()),
        viva: std::sync::atomic::AtomicBool::new(true),
    });
    lista.lock().unwrap().insert(id, t.clone());
    let t2 = t.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let repartir = |b: Vec<u8>| {
            let mut m = t2.memoria.lock().unwrap();
            m.extend_from_slice(&b);
            if m.len() > MEMORIA {
                let sobra = m.len() - MEMORIA;
                m.drain(..sobra);
            }
            t2.mirones.lock().unwrap().retain(|tx| tx.send(b.clone()).is_ok());
        };
        loop {
            match lector.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => repartir(buf[..n].to_vec()),
            }
        }
        let _ = t2.hijo.lock().unwrap().wait();
        t2.viva.store(false, std::sync::atomic::Ordering::Relaxed);
        repartir(b"\r\n\x1b[2m[la consola ha terminado]\x1b[0m\r\n".to_vec());
    });
    Ok(t)
}
