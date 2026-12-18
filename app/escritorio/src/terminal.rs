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
//! WebSocket), solo en carpetas dentro de la carpeta personal y solo "claude" o "shell".

use crate::servidor::Estado;
use axum::extract::ws::{Message, WebSocket};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MEMORIA: usize = 400_000;

#[cfg(test)]
mod pruebas {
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
        None => std::env::current_exe(),
    }
}

/// Dónde está `claude`. Un servicio de systemd no lleva el PATH de la persona: se busca en el PATH y en los sitios
/// donde lo dejan sus instaladores (el suyo, npm, nvm).
fn buscar_claude() -> Option<PathBuf> {
    let mut sitios: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let c = casa();
    sitios.extend([c.join(".local/bin"), c.join(".claude/local"), c.join(".npm-global/bin"), c.join(".bun/bin"), PathBuf::from("/usr/local/bin")]);
    let mut nvm: Vec<PathBuf> = std::fs::read_dir(c.join(".nvm/versions/node")).into_iter().flatten().flatten().map(|d| d.path().join("bin")).collect();
    nvm.sort();
    sitios.extend(nvm.into_iter().rev());
    sitios.into_iter().map(|d| d.join("claude")).find(|f| f.is_file())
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
    let v = hablar(&e.datos, &json!({"op": "lista"})).ok().filter(Value::is_array).unwrap_or_else(|| json!([]));
    let cambia = *e.terminales.ultima.lock().unwrap() != v;
    if cambia {
        *e.terminales.ultima.lock().unwrap() = v.clone();
        e.emitir("terminales", &v);
    }
    v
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
            t["orden"] == "claude" && t["viva"] == true && !usadas.contains(&t["id"].as_u64())
                && toca(carpeta.as_deref(), Path::new(t["cwd"].as_str().unwrap_or("")), pacto.as_deref())
                && t["pid"].as_u64().and_then(|pid| crate::agentes::sesion_de(pid as u32)).is_some_and(|s| s["estado"] == "esperando")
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

/// `cuentas.json` en la carpeta de datos: las cuentas elegidas a mano por proyecto ("" es PactoCode) y las reglas
/// "dueño en GitHub -> correo de la cuenta". El correo admite `*@dominio`.
fn ajustes(e: &Estado) -> Value {
    let mut v: Value = std::fs::read_to_string(e.datos.join("cuentas.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    if !v["reglas"].is_array() {
        v["reglas"] = json!([{"github": "FreeMEM", "correo": "devel@freemem.space"}, {"github": "Mientras-Esperas-S-L", "correo": "*@greencitycontrol.com"}]);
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

/// Con qué cuenta de Claude Code se abren las consolas de un proyecto, y por qué: la elegida a mano, la de su área
/// (`~/Projects/areas.md`) o, si no, la misma con la que corre PactoCode.
pub fn cuenta(e: &Estado, sis: &str) -> Value {
    let todas = crate::agentes::cuentas();
    let propia = std::env::var("CLAUDE_CONFIG_DIR").ok().and_then(|d| Path::new(d.trim_end_matches('/')).file_name()?.to_str()?.strip_prefix(".claude-").map(String::from))
        .unwrap_or_else(|| "desarrollo".into());
    let carpeta = if sis.is_empty() { Some(e.carpeta_propia().to_string_lossy().into_owned()) }
        else { e.modelos.lock().unwrap().get(sis).and_then(|m| m["sistema"]["fuente"]["ruta"].as_str().map(String::from)) };
    let aj = ajustes(e);
    let correos: Vec<(String, Option<String>)> = todas.iter()
        .map(|t| (t.clone(), aj["correos"][t].as_str().filter(|c| c.contains('@')).map(String::from).or_else(|| crate::agentes::correo_de(t)))).collect();
    let area = carpeta.as_deref().and_then(crate::agentes::cuenta_de_area);
    let dueno = carpeta.as_deref().and_then(dueno_github);
    let regla = dueno.as_ref().and_then(|d| aj["reglas"].as_array()?.iter().find(|r| r["github"].as_str().is_some_and(|g| g.eq_ignore_ascii_case(d))).cloned());
    let mut aviso = None;
    // Por la regla de GitHub: las cuentas con un correo que encaja; si hay varias, la del área.
    let por_regla = regla.as_ref().and_then(|r| {
        let patron = r["correo"].as_str().unwrap_or("");
        let validas: Vec<&String> = correos.iter().filter(|(_, c)| c.as_deref().is_some_and(|c| casa_correo(patron, c))).map(|(t, _)| t).collect();
        if validas.is_empty() {
            aviso = Some(format!("La regla de {} pide una cuenta con el correo {patron} y no hay ninguna en esta máquina. Créala en una shell con CLAUDE_CONFIG_DIR=~/.claude-NOMBRE claude y /login.", r["github"].as_str().unwrap_or("")));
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
    // La sesión iniciada de verdad en cada cuenta (oauthAccount de su .claude.json): con ella entran sus consolas. Si no es
    // el correo indicado a mano, o dos cuentas tienen la misma, se dice: el selector no puede prometer otra cosa.
    let sesiones: Vec<(String, Option<String>)> = todas.iter().map(|t| (t.clone(), crate::agentes::correo_de(t))).collect();
    let mut avisos = Vec::new();
    for (t, s) in &sesiones {
        let Some(s) = s else { continue };
        if let Some(m) = aj["correos"][t].as_str().filter(|m| m.contains('@') && !m.eq_ignore_ascii_case(s)) {
            avisos.push(format!("La cuenta {t} tiene iniciada la sesión de {s}, no la de {m}: sus consolas entran como {s}. Para volver a {m}: en una shell, {} y /login con {m}.", orden_login(t)));
        }
        if let Some((o, _)) = sesiones.iter().find(|(o, so)| o < t && so.as_deref().is_some_and(|so| so.eq_ignore_ascii_case(s))) {
            avisos.push(format!("Las cuentas {o} y {t} tienen iniciada la misma sesión, {s}: elegir una u otra no cambia de usuario."));
        }
    }
    json!({"cuenta": c, "porque": porque, "auto": {"cuenta": ca, "porque": porque_a}, "aviso": aviso, "avisos_cuentas": avisos, "github": dueno, "reglas": aj["reglas"],
        "cuentas": correos.iter().zip(&sesiones).map(|((t, co), (_, se))| json!({"cuenta": t, "correo": co, "sesion": se, "a_mano": aj["correos"][t].is_string(),
            "distinta": matches!((aj["correos"][t].as_str(), se), (Some(m), Some(s)) if m.contains('@') && !m.eq_ignore_ascii_case(s)),
            "nivel": crate::agentes::nivel_cuota(t)})).collect::<Vec<_>>()})
}

/// Cómo se inicia sesión en una cuenta desde una shell: "desarrollo" es ~/.claude; las demás, ~/.claude-NOMBRE.
fn orden_login(cuenta: &str) -> String {
    if cuenta == "desarrollo" { "claude".into() } else { format!("CLAUDE_CONFIG_DIR=~/.claude-{cuenta} claude") }
}

/// Elige a mano la cuenta de un proyecto; vacía, vuelve a la automática (regla de GitHub, área o la de PactoCode).
pub fn elegir_cuenta(e: &Estado, sis: &str, c: &str) -> Result<Value, String> {
    let mut aj = ajustes(e);
    if c.is_empty() {
        aj["proyectos"].as_object_mut().unwrap().remove(sis);
    } else if !crate::agentes::cuentas().iter().any(|t| t == c) {
        return Err(format!("No hay ninguna cuenta \"{c}\" en esta máquina."));
    } else {
        aj["proyectos"][sis] = json!(c);
    }
    guardar_ajustes(e, &aj)?;
    Ok(cuenta(e, sis))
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
        let todas = crate::agentes::cuentas();
        let mut c = serde_json::Map::new();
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

/// Abre una consola. `que`: "claude" (Claude Code conectado a PactoCode) o "shell". `sis`: el proyecto, para la carpeta.
pub fn abrir(e: &Arc<Estado>, sis: &str, que: &str) -> Result<Value, String> {
    abrir_en(e, sis, que, None, None, None)
}

/// Como `abrir`, pero en otra carpeta (la de una tarea), con otro título y, para Claude Code, un primer mensaje.
pub fn abrir_en(e: &Arc<Estado>, sis: &str, que: &str, carpeta: Option<PathBuf>, titulo_dado: Option<String>, primer: Option<String>) -> Result<Value, String> {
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
    let (programa, args): (String, Vec<String>) = match que {
        "claude" => {
            let mut a = vec!["-n".to_string(), match &titulo_dado { Some(t) => format!("{t} de {nombre} (desde PactoCode)"), None => format!("{nombre} (desde PactoCode)") }];
            // Conectada a PactoCode. En la carpeta de Pacto ya lo está por su .mcp.json; fuera, con un fichero aparte.
            if !std::fs::read_to_string(cwd.join(".mcp.json")).unwrap_or_default().contains("pactocode") {
                let f = e.datos.join("mcp-pactocode.json");
                let exe = ejecutable().map_err(|x| x.to_string())?;
                let conf = json!({"mcpServers": {"pactocode": {"command": exe, "args": ["--mcp"]}}});
                std::fs::write(&f, serde_json::to_vec_pretty(&conf).unwrap()).map_err(|x| x.to_string())?;
                a.extend(["--mcp-config".into(), f.to_string_lossy().into_owned()]);
            }
            // El primer mensaje va al final, como argumento: Claude Code arranca con él ya escrito y enviado. Detrás de
            // `--`, porque --mcp-config admite varios ficheros y se lo tragaría como uno más.
            if let Some(p) = &primer {
                a.extend(["--".to_string(), p.clone()]);
            }
            let claude = buscar_claude().ok_or("No encuentro claude (Claude Code). Instálalo o ponlo en el PATH.")?;
            (claude.to_string_lossy().into_owned(), a)
        }
        "shell" => (std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into()), vec!["-l".into()]),
        _ => return Err("Solo hay consolas de \"claude\" o de \"shell\".".into()),
    };
    asegurar(e)?;
    let n = refrescar(e).as_array().map(|l| l.iter().filter(|t| t["sis"] == sis && t["orden"] == que).count()).unwrap_or(0);
    let titulo = titulo_dado.unwrap_or_else(|| format!("{} {}", if que == "claude" { "Claude" } else { "Shell" }, n + 1));
    // La cuenta: "desarrollo" es ~/.claude (sin CLAUDE_CONFIG_DIR); cualquier otra, ~/.claude-NOMBRE. Vale también
    // para la shell: un `claude` lanzado desde ella usa esa cuenta.
    let cu = cuenta(e, sis)["cuenta"].as_str().unwrap_or("desarrollo").to_string();
    let mut env = json!({"TERM": "xterm-256color", "COLORTERM": "truecolor", "PACTOCODE_PUERTO": e.puerto.to_string()});
    // La carpeta de claude, delante en el PATH: si es de npm o nvm, necesita el node de al lado.
    if que == "claude" {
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
    if cu == "desarrollo" {
        quitar.push("CLAUDE_CONFIG_DIR");
    } else {
        env["CLAUDE_CONFIG_DIR"] = json!(casa().join(format!(".claude-{cu}")).to_string_lossy());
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
    json!({"id": t.id, "sis": t.sis, "pid": t.pid, "titulo": t.titulo, "cuenta": t.cuenta, "cwd": t.cwd, "orden": t.orden, "creado": t.creado,
        "viva": t.viva.load(std::sync::atomic::Ordering::Relaxed)})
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
