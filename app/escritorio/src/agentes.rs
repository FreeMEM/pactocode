//! Los agentes de esta máquina como un sistema más: las sesiones de Claude Code abiertas, quién manda a quién
//! (la persona, los jefes de área, las sesiones de trabajo y los vigías) y lo que gasta cada cuenta.
//!
//! Todo se lee, nada se escribe: `~/.claude*/sessions/*.json` (cada sesión deja ahí su nombre y su estado),
//! `~/Projects/areas.md` (el reparto de áreas), `~/.claude/cache/usage-now-*.json` (lo que deja la barra de estado)
//! y `~/.claude/state/cuota-config.json` (los mandos del panel "Cuota semanal"). El modelo vive solo en memoria:
//! no se guarda en disco, porque lleva lo último que se pidió a cada sesión.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn casa() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn ahora() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn hace(seg: f64) -> String {
    let s = seg.max(0.0);
    if s < 90.0 {
        "hace un momento".into()
    } else if s < 5400.0 {
        format!("hace {} min", (s / 60.0).round())
    } else if s < 2.0 * 86400.0 {
        format!("hace {} h", (s / 3600.0).round())
    } else {
        format!("hace {} días", (s / 86400.0).round())
    }
}

pub struct Area {
    pub id: String,
    pub nombre: String,
    pub jefe: Option<String>,
    pub cuenta: String,
    pub canal: Option<String>,
    pub repos: Vec<String>,
}

/// `## parques (Empresa Ejemplo S.L.)` con sus líneas `- Jefe: sesión `jefe-parques``, `- Repos: `a`, `b*``…
pub fn areas(texto: &str) -> Vec<Area> {
    let mut v: Vec<Area> = Vec::new();
    let tics = |l: &str| -> Vec<String> { l.split('`').skip(1).step_by(2).map(String::from).collect() };
    // La lista de repos puede seguir en líneas sangradas bajo `- Repos:`, hasta la primera sin sangría u otro campo.
    let mut en_repos = false;
    for l in texto.lines() {
        let sangrada = l.starts_with([' ', '\t']) && !l.trim().is_empty();
        let campo = l.trim_start().trim_start_matches("- ").split_once(':').is_some_and(|(k, _)| !k.is_empty() && !k.contains('`') && !k.contains(' '));
        if en_repos && sangrada && !campo {
            if let Some(a) = v.last_mut() {
                a.repos.extend(tics(l));
            }
            continue;
        }
        en_repos = false;
        if let Some(t) = l.strip_prefix("## ") {
            let nombre = t.split(" (").next().unwrap_or(t).trim().to_string();
            if nombre.to_lowercase().starts_with("sin área") {
                v.push(Area { id: "sin-area".into(), nombre: "Sin área".into(), jefe: None, cuenta: "desarrollo".into(), canal: None, repos: Vec::new() });
                continue;
            }
            let id = nombre.split_whitespace().next().unwrap_or("").to_lowercase();
            v.push(Area { id, nombre, jefe: None, cuenta: String::new(), canal: None, repos: Vec::new() });
            continue;
        }
        let Some(a) = v.last_mut() else { continue };
        let l = l.trim_start_matches("- ").trim();
        if l.starts_with("Jefe:") {
            a.jefe = tics(l).into_iter().find(|x| x.starts_with("jefe-"));
        } else if l.starts_with("Cuenta:") {
            a.cuenta = l["Cuenta:".len()..].split_whitespace().next().unwrap_or("").to_string();
        } else if l.starts_with("Canal:") {
            a.canal = tics(l).into_iter().next();
        } else if l.starts_with("Repos:") {
            a.repos = tics(l);
            en_repos = true;
        }
    }
    v
}

/// ¿Esta carpeta es de uno de los repos del área? `parques/*` vale para todo lo que cuelga de parques;
/// `trainalong-*-wt` para cualquier carpeta que empiece por trainalong- y acabe en -wt.
fn de_area(carpeta: &str, a: &Area) -> bool {
    let p = casa().join("Projects");
    let Some(rel) = Path::new(carpeta).strip_prefix(&p).ok().and_then(|r| r.to_str()) else { return false };
    let primero = rel.split('/').next().unwrap_or("");
    a.repos.iter().any(|r| {
        let r = r.trim_end_matches("/*");
        match r.split_once('*') {
            Some((ini, fin)) => primero.starts_with(ini) && primero.ends_with(fin),
            None => primero == r,
        }
    })
}

/// Nombre, estado y carpeta de la sesión de Claude Code con ese proceso, si está viva.
pub(crate) fn sesion_de(pid: u32) -> Option<Value> {
    sesiones_de(&[pid]).remove(&pid)
}

/// Lo mismo de varios procesos, con una sola lectura de los ficheros de sesión. Para más de uno, siempre esta: preguntar
/// uno a uno los relee todos cada vez, y cada sesión conectada hace que se pregunte por todas más de una vez por segundo.
pub(crate) fn sesiones_de(pids: &[u32]) -> HashMap<u32, Value> {
    if pids.is_empty() {
        return HashMap::new();
    }
    elegir(sesiones(), pids)
}

fn elegir(sesiones: Vec<Sesion>, pids: &[u32]) -> HashMap<u32, Value> {
    sesiones.into_iter().filter_map(|s| {
        let pid = u32::try_from(s.pid).ok().filter(|p| pids.contains(p))?;
        let estado = match s.estado.as_str() { "busy" => "trabajando", "idle" => "esperando", "shell" => "en la terminal", e => e };
        Some((pid, json!({"pid": pid, "nombre": s.nombre, "estado": estado, "carpeta": s.carpeta})))
    }).collect()
}

/// Las cuentas de Claude Code de esta máquina: "desarrollo" (`~/.claude`) y una por cada `~/.claude-NOMBRE`.
pub(crate) fn cuentas() -> Vec<String> {
    let mut v = vec!["desarrollo".to_string()];
    if let Ok(rd) = fs::read_dir(casa()) {
        let mut otras: Vec<String> = rd.flatten().filter(|d| d.path().is_dir())
            .filter_map(|d| d.file_name().to_str()?.strip_prefix(".claude-").map(String::from)).collect();
        otras.sort();
        v.extend(otras);
    }
    v
}

/// La carpeta de cada cuenta de Claude Code: `~/.claude` para "desarrollo", `~/.claude-NOMBRE` para las demás.
fn carpeta_cuenta(cuenta: &str) -> PathBuf {
    if cuenta == "desarrollo" { casa().join(".claude") } else { casa().join(format!(".claude-{cuenta}")) }
}

/// La subcarpeta `sub` (sessions, projects) de todas las cuentas, sin repetir: una cuenta puede tener la suya como
/// enlace a la de otra (las de ~/.claude-otra pueden apuntar a las de ~/.claude), y entonces se recorrería dos veces.
fn de_cuentas(sub: &str) -> Vec<PathBuf> {
    let mut vistas = std::collections::HashSet::new();
    cuentas().iter().map(|c| carpeta_cuenta(c).join(sub))
        .filter(|d| fs::canonicalize(d).is_ok_and(|r| vistas.insert(r)))
        .collect()
}

/// El correo con el que está iniciada una cuenta, según su configuración local (`.claude.json`, `oauthAccount`).
pub(crate) fn correo_de(cuenta: &str) -> Option<String> {
    let fs_ = if cuenta == "desarrollo" { vec![casa().join(".claude.json"), casa().join(".claude/.claude.json")] }
        else { vec![casa().join(format!(".claude-{cuenta}/.claude.json"))] };
    fs_.iter().find_map(|f| {
        let v: Value = serde_json::from_str(&fs::read_to_string(f).ok()?).ok()?;
        v["oauthAccount"]["emailAddress"].as_str().map(String::from)
    })
}

/// La cuenta del área a la que pertenece una carpeta según `~/Projects/areas.md`, con el nombre del área.
pub(crate) fn cuenta_de_area(carpeta: &str) -> Option<(String, String)> {
    let ars = fs::read_to_string(casa().join("Projects/areas.md")).map(|t| areas(&t)).unwrap_or_default();
    ars.iter().filter(|a| a.id != "sin-area" && !a.cuenta.is_empty()).find(|a| de_area(carpeta, a)).map(|a| (a.nombre.clone(), a.cuenta.clone()))
}

/// Cómo va la cuota de una cuenta: VERDE, AMBAR o ROJO.
pub(crate) fn nivel_cuota(cuenta: &str) -> String {
    let cfg: Value = fs::read_to_string(casa().join(".claude/state/cuota-config.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let q = cuota(cuenta, &cfg);
    if q["sin_datos"] == true { "SIN".into() } else { q["nivel"].as_str().unwrap_or("VERDE").to_string() }
}

/// Las lecturas de uso que deja la barra de estado de Claude Code (`~/.claude/cache/usage-now*.json`), cada una con
/// el correo de su cuenta: `usage-now.json` es la de `~/.claude`; `usage-now-X.json`, la cuenta cuyo correo empieza
/// por `X@` (así las escribe el script) o, en las de antes, la carpeta `~/.claude-X`.
fn lecturas_uso() -> Vec<(Option<String>, Value)> {
    let cs: Vec<(String, Option<String>)> = cuentas().into_iter().map(|c| { let co = correo_de(&c); (c, co) }).collect();
    let Ok(rd) = fs::read_dir(casa().join(".claude/cache")) else { return Vec::new() };
    rd.flatten().filter_map(|d| {
        let n = d.file_name().to_str()?.to_string();
        let resto = n.strip_prefix("usage-now")?.strip_suffix(".json")?.to_string();
        let v: Value = serde_json::from_str(&fs::read_to_string(d.path()).ok()?).ok()?;
        let correo = match resto.strip_prefix('-') {
            None if resto.is_empty() => correo_de("desarrollo"),
            Some(x) => cs.iter().find(|(_, co)| co.as_deref().is_some_and(|co| co.split('@').next() == Some(x))).and_then(|(_, co)| co.clone())
                .or_else(|| cs.iter().find(|(c, _)| c == x).and_then(|(_, co)| co.clone())),
            None => return None,
        };
        Some((correo, v))
    }).collect()
}

/// La lectura de uso más reciente de una cuenta. Cuentas con el mismo correo comparten cuota: vale la de cualquiera.
fn uso_de(cuenta: &str) -> Option<Value> {
    let correo = correo_de(cuenta)?;
    lecturas_uso().into_iter().filter(|(c, _)| c.as_deref() == Some(correo.as_str())).map(|(_, v)| v)
        .max_by(|a, b| a["t"].as_f64().unwrap_or(0.0).total_cmp(&b["t"].as_f64().unwrap_or(0.0)))
}

/// Lo que enseñaría `/usage` de cada cuenta de Anthropic de esta máquina: las cuentas con el mismo correo, juntas.
pub fn uso_cuentas() -> Value {
    let cfg: Value = fs::read_to_string(casa().join(".claude/state/cuota-config.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let mut grupos: Vec<(String, Vec<String>)> = Vec::new();
    for c in cuentas() {
        let correo = correo_de(&c).unwrap_or_else(|| format!("{c} (sin sesión iniciada)"));
        match grupos.iter_mut().find(|(co, _)| *co == correo) { Some((_, v)) => v.push(c), None => grupos.push((correo, vec![c])) }
    }
    let t = ahora();
    json!(grupos.into_iter().map(|(correo, carpetas)| {
        let d = uso_de(&carpetas[0]);
        let ventana = |k: &str| d.as_ref().map(|d| &d["rl"][k]).filter(|w| w["used_percentage"].is_number()).map(|w| {
            let pasada = w["resets_at"].as_f64().is_some_and(|r| r < t);
            json!({"uso": if pasada { 0.0 } else { w["used_percentage"].as_f64().unwrap_or(0.0) }, "reinicio": if pasada { Value::Null } else { w["resets_at"].clone() }})
        });
        let q = cuota(&carpetas[0], &cfg);
        json!({"correo": correo, "carpetas": carpetas, "cinco_h": ventana("five_hour"), "semana": ventana("seven_day"),
               "leido": d.as_ref().and_then(|d| d["t"].as_f64()), "nivel": if q["sin_datos"] == true { json!("SIN") } else { q["nivel"].clone() }, "motivo": q["motivo"]})
    }).collect::<Vec<_>>())
}

pub(crate) struct Sesion {
    pub pid: u64,
    pub nombre: String,
    /// Como lo dice Claude Code: busy, idle, shell…
    pub estado: String,
    pub carpeta: String,
    pub cuenta: String,
    pub id: String,
    desde: f64,
    /// En una terminal, con alguien delante; no una en segundo plano ni una que lleva otro programa.
    pub interactiva: bool,
    /// Cuándo arrancó el proceso, como en `/proc/PID/stat`: si no es el mismo, el número es ya de otro.
    pub arranque: Option<String>,
}

/// La sesión de Claude Code de ese proceso, si está viva.
pub(crate) fn sesion_viva(pid: u64) -> Option<Sesion> {
    sesiones().into_iter().find(|s| s.pid == pid)
}

fn sesiones() -> Vec<Sesion> {
    let mut v = Vec::new();
    let mut vistos = std::collections::HashSet::new();
    for dir in de_cuentas("sessions") {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for f in rd.flatten() {
            let p = f.path();
            if p.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let Ok(d) = fs::read_to_string(&p).map(|t| serde_json::from_str::<Value>(&t).unwrap_or(Value::Null)) else { continue };
            let Some(pid) = d["pid"].as_u64() else { continue };
            // Solo las vivas: el fichero se queda si la sesión se cerró mal.
            if !Path::new(&format!("/proc/{pid}")).exists() || !vistos.insert(pid) {
                continue;
            }
            v.push(Sesion {
                pid,
                nombre: d["name"].as_str().unwrap_or("sin nombre").to_string(),
                estado: d["status"].as_str().unwrap_or("").to_string(),
                carpeta: d["cwd"].as_str().unwrap_or("").to_string(),
                cuenta: cuenta_de(pid),
                id: d["sessionId"].as_str().unwrap_or("").to_string(),
                desde: d["startedAt"].as_f64().map(|x| x / 1000.0).unwrap_or(0.0),
                interactiva: d["kind"].as_str().is_none_or(|k| k == "interactive") && d["entrypoint"].as_str().is_none_or(|x| x == "cli"),
                arranque: d["procStart"].as_str().map(String::from),
            });
        }
    }
    v
}

/// Con qué cuenta corre una sesión: su CLAUDE_CONFIG_DIR (~/.claude-otra -> otra; sin él, la de ~/.claude).
/// Del entorno del proceso solo se mira esa variable.
fn cuenta_de(pid: u64) -> String {
    let env = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    env.split(|b| *b == 0)
        .filter_map(|x| std::str::from_utf8(x).ok())
        .find_map(|x| x.strip_prefix("CLAUDE_CONFIG_DIR="))
        .and_then(|d| Path::new(d.trim_end_matches('/')).file_name()?.to_str()?.strip_prefix(".claude-").map(String::from))
        .unwrap_or_else(|| "desarrollo".into())
}

/// Qué fichero es cada "[Image #N]" que la persona pegó en una sesión de Claude Code, según su transcripción. El
/// número viene en `imagePasteIds`; la ruta, en la misma línea (`inlinedImagePaths`) o en la que acompaña al mensaje,
/// con el mismo `promptId`: "[Image: source: RUTA]", en el mismo orden.
#[derive(Default)]
struct Pegadas {
    hasta: u64,
    rutas: std::collections::BTreeMap<u64, String>,
    pendientes: std::collections::HashMap<String, Vec<u64>>,
}

impl Pegadas {
    fn leer(&mut self, texto: &str) {
        for l in texto.lines().filter(|l| l.contains("\"imagePasteIds\"") || l.contains("[Image: source: ")) {
            let Ok(x) = serde_json::from_str::<Value>(l) else { continue };
            let a = if x["attachment"].is_object() { &x["attachment"] } else { &x };
            let turno = x["promptId"].as_str().unwrap_or("").to_string();
            let ids: Vec<u64> = a["imagePasteIds"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
            if !ids.is_empty() {
                let r: Vec<&str> = a["inlinedImagePaths"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                if r.len() == ids.len() {
                    self.rutas.extend(ids.into_iter().zip(r.into_iter().map(String::from)));
                } else if !turno.is_empty() {
                    self.pendientes.insert(turno, ids);
                }
            } else if x["isMeta"] == true {
                let r: Vec<&str> = x["message"]["content"].as_array().into_iter().flatten()
                    .filter_map(|b| b["text"].as_str()?.strip_prefix("[Image: source: ")?.strip_suffix(']')).collect();
                if self.pendientes.get(&turno).is_some_and(|i| i.len() == r.len()) {
                    let ids = self.pendientes.remove(&turno).unwrap_or_default();
                    self.rutas.extend(ids.into_iter().zip(r.into_iter().map(String::from)));
                }
            }
        }
    }
}

/// Las imágenes pegadas en una sesión: número -> ruta. La transcripción solo crece (y puede pasar de 20 MB): cada vez
/// se lee lo que se ha añadido desde la anterior.
pub(crate) fn pegadas_de(sesion: &str) -> Value {
    static LEIDAS: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, Pegadas>>> = std::sync::Mutex::new(None);
    if !crate::agente::sesion_valida(sesion) {
        return json!({});
    }
    let Some(f) = de_cuentas("projects").iter().filter_map(|d| fs::read_dir(d).ok()).flat_map(|d| d.flatten())
        .map(|p| p.path().join(format!("{sesion}.jsonl"))).find(|f| f.is_file()) else { return json!({}) };
    let mut g = LEIDAS.lock().unwrap_or_else(|x| x.into_inner());
    let p = g.get_or_insert_with(Default::default).entry(f.clone()).or_default();
    if let Ok(mut fh) = fs::File::open(&f) {
        if fh.metadata().is_ok_and(|m| m.len() < p.hasta) {
            *p = Pegadas::default();
        }
        let mut b = Vec::new();
        if fh.seek(SeekFrom::Start(p.hasta)).is_ok() && fh.read_to_end(&mut b).is_ok() {
            // La última línea puede estar a medio escribir.
            let n = b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
            p.leer(&String::from_utf8_lossy(&b[..n]));
            p.hasta += n as u64;
        }
    }
    json!(p.rutas.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>())
}

/// La transcripción de una sesión: cuándo escribió por última vez, lo último que pidió la persona y qué otras
/// sesiones le han escrito (los mensajes entre sesiones llegan como `<cross-session-message from-name="…">`).
fn transcripcion(id: &str) -> (Option<f64>, Option<String>, Vec<String>) {
    if id.is_empty() {
        return (None, None, Vec::new());
    }
    for dir in de_cuentas("projects") {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for p in rd.flatten() {
            let f = p.path().join(format!("{id}.jsonl"));
            let Ok(meta) = fs::metadata(&f) else { continue };
            let cuando = meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs_f64());
            let mut texto = String::new();
            if let Ok(mut fh) = fs::File::open(&f) {
                let n = meta.len();
                let _ = fh.seek(SeekFrom::Start(n.saturating_sub(400_000)));
                let mut b = Vec::new();
                let _ = fh.read_to_end(&mut b);
                texto = String::from_utf8_lossy(&b).into_owned();
            }
            let mut pide = None;
            let mut de = Vec::new();
            for x in texto.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                if x["type"] != "user" {
                    continue;
                }
                let c = &x["message"]["content"];
                let Some(t) = c.as_str().map(String::from).or_else(|| {
                    c.as_array()?.iter().find(|b| b["type"] == "text").and_then(|b| b["text"].as_str()).map(String::from)
                }) else { continue };
                let t = t.trim();
                if let Some(i) = t.find("from-name=\"") {
                    let resto = &t[i + 11..];
                    if let Some(nombre) = resto.split('"').next().filter(|n| !n.is_empty()) {
                        if !de.iter().any(|d: &String| d == nombre) {
                            de.push(nombre.to_string());
                        }
                    }
                    continue;
                }
                // Las órdenes y avisos del sistema no son peticiones de la persona.
                if pide.is_none() && !t.is_empty() && !t.starts_with('<') && !t.starts_with('[') && !t.starts_with("Another Claude session") {
                    pide = Some(t.chars().take(140).collect::<String>());
                }
            }
            return (cuando, pide, de);
        }
    }
    (None, None, Vec::new())
}

/// Segundos desde 1970 de una fecha ISO como "2026-12-15T18:28:42.050Z" (siempre en UTC en las transcripciones).
fn epoch(iso: &str) -> Option<f64> {
    let (f, h) = iso.split_once('T')?;
    let mut d = f.split('-').map(|x| x.parse::<i64>());
    let (y, m, dd) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let h = h.trim_end_matches('Z');
    let mut t = h.split(':');
    let (hh, mm, ss) = (t.next()?.parse::<f64>().ok()?, t.next()?.parse::<f64>().ok()?, t.next()?.parse::<f64>().ok()?);
    // Días desde 1970 (algoritmo de Howard Hinnant).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + dd - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let dias = era * 146097 + doe - 719468;
    Some(dias as f64 * 86400.0 + hh * 3600.0 + mm * 60.0 + ss)
}

/// Tokens que ha gastado una transcripción: lo que entra nuevo (entrada más lo que se escribe en caché), lo que sale,
/// y lo que se relee de caché (barato, se cuenta aparte). Cada mensaje sale varias veces en el fichero (una por
/// bloque), así que se cuenta por su id. Se lee por trozos: solo lo que se ha añadido desde la última vez.
#[derive(Default, Clone)]
pub struct Gasto {
    leido: u64,
    vistos: std::collections::HashSet<String>,
    pub entrada: u64,
    pub salida: u64,
    pub cache: u64,
    pub mensajes: u64,
    /// Tokens nuevos (entrada + salida) por hora, para "en la última hora".
    pub por_hora: HashMap<i64, u64>,
}

fn sumar(g: &mut Gasto, f: &Path) {
    let Ok(meta) = fs::metadata(f) else { return };
    if meta.len() < g.leido {
        *g = Gasto::default();
    }
    if meta.len() == g.leido {
        return;
    }
    let Ok(mut fh) = fs::File::open(f) else { return };
    let _ = fh.seek(SeekFrom::Start(g.leido));
    let mut b = Vec::new();
    let _ = fh.read_to_end(&mut b);
    // Solo hasta el último salto de línea: una línea a medio escribir se lee la próxima vez.
    let Some(fin) = b.iter().rposition(|c| *c == b'\n') else { return };
    g.leido += fin as u64 + 1;
    for l in b[..fin].split(|c| *c == b'\n') {
        if !l.windows(7).any(|w| w == b"\"usage\"") {
            continue;
        }
        let Ok(x) = serde_json::from_slice::<Value>(l) else { continue };
        let m = &x["message"];
        let Some(id) = m["id"].as_str() else { continue };
        if m["model"] == "<synthetic>" || !g.vistos.insert(id.to_string()) {
            continue;
        }
        let u = &m["usage"];
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        let entra = n("input_tokens") + n("cache_creation_input_tokens");
        g.entrada += entra;
        g.salida += n("output_tokens");
        g.cache += n("cache_read_input_tokens");
        g.mensajes += 1;
        if let Some(t) = x["timestamp"].as_str().and_then(epoch) {
            *g.por_hora.entry((t / 3600.0).floor() as i64).or_default() += entra + n("output_tokens");
        }
    }
}

static GASTOS: std::sync::Mutex<Option<HashMap<PathBuf, Gasto>>> = std::sync::Mutex::new(None);

/// Los subagentes de una sesión que están trabajando ahora (sin `finished` en su ficha y con su transcripción tocada
/// hace menos de 2 horas) o que han terminado hace menos de 10 minutos. Cada uno con su encargo, su tipo y su gasto.
/// Lee `projects/<carpeta>/<sesion>/subagents/agent-*.meta.json` y su `.jsonl`; no escribe nada.
fn subagentes(id: &str) -> Vec<Value> {
    if id.is_empty() {
        return Vec::new();
    }
    let t = ahora();
    let mut v = Vec::new();
    for dir in de_cuentas("projects") {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for p in rd.flatten() {
            let d = p.path().join(id).join("subagents");
            let Ok(rd) = fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let f = e.path();
                let Some(n) = f.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".jsonl")).map(String::from) else { continue };
                let tocada = fs::metadata(&f).and_then(|m| m.modified()).ok()
                    .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                let meta: Value = fs::read_to_string(d.join(format!("{n}.meta.json"))).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
                let acabado = meta["finished"] == true;
                let quieto = t - tocada;
                if !((!acabado && quieto < 7200.0) || (acabado && quieto < 600.0)) {
                    continue;
                }
                let mut cache = GASTOS.lock().unwrap();
                let g = cache.get_or_insert_with(HashMap::new).entry(f.clone()).or_default();
                sumar(g, &f);
                v.push(json!({"id": n.trim_start_matches("agent-"), "encargo": meta["description"].as_str().unwrap_or("sin descripción"),
                    "tipo": meta["agentType"].as_str().unwrap_or("agente"), "acabado": acabado, "quieto": hace(quieto),
                    "tokens": g.entrada + g.salida, "mensajes": g.mensajes}));
            }
            return v;
        }
    }
    v
}

/// El gasto de una sesión (su transcripción y las de sus subagentes) y cuántos subagentes ha lanzado.
fn gasto(id: &str) -> Option<(Gasto, usize)> {
    if id.is_empty() {
        return None;
    }
    for dir in de_cuentas("projects") {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for p in rd.flatten() {
            let f = p.path().join(format!("{id}.jsonl"));
            if !f.exists() {
                continue;
            }
            let mut fs_: Vec<PathBuf> = vec![f];
            let subs: Vec<PathBuf> = fs::read_dir(p.path().join(id).join("subagents")).into_iter().flatten().flatten()
                .map(|e| e.path()).filter(|x| x.extension().is_some_and(|e| e == "jsonl")).collect();
            let nsub = subs.len();
            fs_.extend(subs);
            let mut cache = GASTOS.lock().unwrap();
            let c = cache.get_or_insert_with(HashMap::new);
            let mut total = Gasto::default();
            for f in fs_ {
                let g = c.entry(f.clone()).or_default();
                sumar(g, &f);
                total.entrada += g.entrada;
                total.salida += g.salida;
                total.cache += g.cache;
                total.mensajes += g.mensajes;
                for (h, n) in &g.por_hora {
                    *total.por_hora.entry(*h).or_default() += n;
                }
            }
            return Some((total, nsub));
        }
    }
    None
}

fn rama(carpeta: &str) -> Option<String> {
    let mut d = PathBuf::from(carpeta);
    for _ in 0..6 {
        let g = d.join(".git");
        let head = if g.is_dir() {
            fs::read_to_string(g.join("HEAD")).ok()
        } else if g.is_file() {
            let t = fs::read_to_string(&g).ok()?;
            let dir = t.trim().strip_prefix("gitdir: ")?;
            fs::read_to_string(Path::new(dir).join("HEAD")).ok()
        } else {
            None
        };
        if let Some(h) = head {
            return h.trim().strip_prefix("ref: refs/heads/").map(String::from);
        }
        if !d.pop() {
            break;
        }
    }
    None
}

/// Cómo va el gasto de una cuenta frente a su semana, con el mismo criterio que `cuota.py`.
pub fn cuota(cuenta: &str, cfg: &Value) -> Value {
    // Sin lectura, el nivel sigue siendo VERDE para los mandos (no frenan por no saber), pero `sin_datos` avisa a la
    // pantalla para que no lo pinte de verde.
    let Some(d) = uso_de(cuenta) else {
        return json!({"cuenta": cuenta, "nivel": "VERDE", "sin_datos": true, "motivo": "sin datos de uso: ninguna sesión de esta cuenta ha pintado aún la barra de estado"});
    };
    let t = ahora();
    let s = &d["rl"]["seven_day"];
    let c = &d["rl"]["five_hour"];
    let mut uso7 = s["used_percentage"].as_f64();
    let mut reset7 = s["resets_at"].as_f64();
    let mut uso5 = c["used_percentage"].as_f64();
    if c["resets_at"].as_f64().is_some_and(|r| r < t) {
        uso5 = Some(0.0);
    }
    if reset7.is_some_and(|r| r < t) {
        uso7 = Some(0.0);
        reset7 = None;
    }
    let objetivo = cfg["objetivo"].as_f64().unwrap_or(95.0);
    let edad = (t - d["t"].as_f64().unwrap_or(0.0)) / 60.0;
    let Some(u7) = uso7 else { return json!({"cuenta": cuenta, "nivel": "VERDE", "sin_datos": true, "motivo": "sin datos de uso semanal"}) };
    let quedan = (reset7.unwrap_or(t + 7.0 * 86400.0) - t).max(0.0);
    let transcurrido = (1.0 - quedan / (7.0 * 86400.0)).clamp(0.0, 1.0);
    let toca = objetivo * transcurrido;
    let exceso = u7 - toca;
    let dias = quedan / 86400.0;
    let por_dia = if dias > 0.05 { (objetivo - u7).max(0.0) / dias } else { 0.0 };
    let (ma, mr) = (cfg["margenAmbar"].as_f64().unwrap_or(5.0), cfg["margenRojo"].as_f64().unwrap_or(15.0));
    let mut nivel = "VERDE";
    if exceso > ma || u7 >= objetivo - 7.0 {
        nivel = "AMBAR";
    }
    if exceso > mr || u7 >= objetivo {
        nivel = "ROJO";
    }
    let mut motivo = format!("semana al {u7:.0} %, tocaría {toca:.0} %; quedan {dias:.1} días a {por_dia:.0} % por día");
    if let Some(u5) = uso5 {
        if u5 >= 90.0 {
            nivel = "ROJO";
            motivo += &format!("; ventana de 5 h al {u5:.0} %");
        } else if u5 >= 75.0 && nivel == "VERDE" {
            nivel = "AMBAR";
            motivo += &format!("; ventana de 5 h al {u5:.0} %");
        }
    }
    if cfg["piloto"] == false {
        nivel = cfg["manual"][cuenta].as_str().unwrap_or("VERDE");
        motivo = "nivel puesto a mano en el panel (piloto automático apagado)".into();
    }
    if edad > 90.0 {
        motivo += &format!(" (dato de {})", hace(edad * 60.0));
    }
    let fin = reset7.unwrap_or(t + 7.0 * 86400.0);
    json!({"cuenta": cuenta, "nivel": nivel, "motivo": motivo, "semana": u7, "toca": toca, "cinco_h": uso5, "por_dia": por_dia, "dias": dias,
        "objetivo": objetivo, "inicio": fin - 7.0 * 86400.0, "fin": fin, "ahora": t, "historial": historial(cuenta, fin)})
}

/// El modelo sin lo que cambia solo con el reloj (en cada cuota: ahora, toca, por_dia y dias), para saber si ha
/// cambiado algo de verdad y no mandar el modelo entero a cada pantalla cada 5 s.
pub fn sin_reloj(m: &Value) -> Value {
    let mut m = m.clone();
    if let Some(l) = m["cuota"]["cuentas"].as_array_mut() {
        for q in l.iter_mut().filter_map(Value::as_object_mut) {
            for k in ["ahora", "toca", "por_dia", "dias"] {
                q.remove(k);
            }
        }
    }
    m
}

/// Las muestras de esta semana de una cuenta, del historial que apunta `cuota.py` (solo se lee): [segundos, %].
fn historial(cuenta: &str, fin: f64) -> Vec<[f64; 2]> {
    let inicio = fin - 7.0 * 86400.0;
    let Ok(t) = fs::read_to_string(casa().join(".claude/state/cuota-historial.jsonl")) else { return Vec::new() };
    let mut v: Vec<[f64; 2]> = t.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|x| x["c"] == cuenta)
        .filter_map(|x| Some([x["t"].as_f64()?, x["u7"].as_f64()?]))
        .filter(|[ts, _]| *ts >= inicio && *ts <= fin)
        .collect();
    v.sort_by(|a, b| a[0].total_cmp(&b[0]));
    v
}

pub fn modelo() -> Value {
    let cfg: Value = fs::read_to_string(casa().join(".claude/state/cuota-config.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let ars = fs::read_to_string(casa().join("Projects/areas.md")).map(|t| areas(&t)).unwrap_or_default();
    let ss = sesiones();
    let t = ahora();
    let mut piezas = vec![json!({"id": "tu", "nombre": "Tú", "tipo": "persona", "capa": "tu", "que": "El piloto: toda cadena de encargos empieza aquí.", "origen": "traza"})];
    let mut conexiones = Vec::new();
    let mut cuentas: Vec<String> = Vec::new();
    for a in &ars {
        if !cuentas.contains(&a.cuenta) && !a.cuenta.is_empty() {
            cuentas.push(a.cuenta.clone());
        }
        piezas.push(json!({"id": format!("area-{}", a.id), "nombre": a.nombre, "tipo": "grupo", "capa": "trabajo",
            "que": format!("Área {}: cuenta {}{}.", a.nombre, a.cuenta, a.canal.as_ref().map(|c| format!(", canal {c}")).unwrap_or_default()),
            "lista": a.repos, "lista_titulo": "Repos", "origen": "lectura", "codigo": [{"ruta": "~/Projects/areas.md", "linea": 1}]}));
    }
    for s in &ss {
        if !cuentas.contains(&s.cuenta) {
            cuentas.push(s.cuenta.clone());
        }
    }
    let mut cuotas = Vec::new();
    for c in &cuentas {
        let q = cuota(c, &cfg);
        let salud = match q["nivel"].as_str() { Some("ROJO") => "caida", Some("AMBAR") => "aviso", _ => "ok" };
        piezas.push(json!({"id": format!("cuenta-{c}"), "nombre": format!("Cuenta {c}"), "tipo": "cuenta", "capa": "cuentas",
            "que": q["motivo"], "estado": {"salud": salud, "detalle": format!("{}: {}", q["nivel"].as_str().unwrap_or(""), q["motivo"].as_str().unwrap_or("")), "fuente": "cuota"}, "origen": "traza"}));
        cuotas.push(q);
    }
    // Cuentas que tienen iniciada la misma sesión (el mismo correo en su .claude.json): son una sola cuota contada varias
    // veces, y repartir áreas entre ellas no reparte el gasto. Cada cuota lo lleva dicho y sale como hallazgo.
    let sesiones: Vec<Option<String>> = cuentas.iter().map(|c| correo_de(c).map(|x| x.to_lowercase())).collect();
    let mut compartidas: Vec<(String, Vec<String>)> = Vec::new();
    for (i, q) in cuotas.iter_mut().enumerate() {
        q["sesion"] = json!(sesiones[i]);
        let Some(se) = &sesiones[i] else { continue };
        let otras: Vec<String> = cuentas.iter().zip(&sesiones).filter(|(c, s2)| *c != &cuentas[i] && s2.as_deref() == Some(se.as_str())).map(|(c, _)| c.clone()).collect();
        if otras.is_empty() { continue }
        q["comparte"] = json!(otras);
        if !compartidas.iter().any(|(s2, _)| s2 == se) {
            compartidas.push((se.clone(), cuentas.iter().zip(&sesiones).filter(|(_, s2)| s2.as_deref() == Some(se.as_str())).map(|(c, _)| c.clone()).collect()));
        }
    }
    let mut por_area: HashMap<String, usize> = HashMap::new();
    for s in &ss {
        let id = format!("s{}", s.pid);
        let jefe_de = ars.iter().find(|a| a.jefe.as_deref() == Some(s.nombre.as_str()));
        let vigia = matches!(s.nombre.as_str(), "signal" | "telegram");
        let area = jefe_de.or_else(|| ars.iter().find(|a| a.canal.as_deref() == Some(s.nombre.as_str())))
            .or_else(|| ars.iter().filter(|a| a.id != "sin-area").find(|a| de_area(&s.carpeta, a)));
        let (capa, papel) = if jefe_de.is_some() { ("jefes", "jefe") } else if vigia { ("vigias", "vigía") } else { ("trabajo", "trabajo") };
        let (ultima, pide, de) = transcripcion(&s.id);
        let quieta = ultima.map(|u| t - u).unwrap_or(t - s.desde);
        let carpeta = s.carpeta.replace(&casa().to_string_lossy().to_string(), "~");
        let r = rama(&s.carpeta);
        let estado = match s.estado.as_str() { "busy" => "trabajando", "idle" => "esperando", "shell" => "en la terminal", e => e };
        let mut p = json!({"id": id, "nombre": s.nombre, "tipo": "agente", "capa": capa,
            "que": format!("{}{}", carpeta, r.as_ref().map(|r| format!(" · rama {r}")).unwrap_or_default()),
            "agente": {"papel": papel, "estado": estado, "ultima": hace(quieta), "quieta_min": (quieta / 60.0).floor(), "cuenta": s.cuenta, "abierta": hace(t - s.desde),
                       "carpeta": carpeta, "rama": r, "pide": pide, "interactiva": s.interactiva},
            "estado": {"salud": if s.estado == "busy" { "ok" } else if quieta > 86400.0 { "parada" } else { "quieta" },
                       "detalle": format!("{estado}, última actividad {}", hace(quieta)), "fuente": "sesiones"},
            "origen": "traza"});
        if let Some(a) = area {
            if papel == "trabajo" {
                p["padre"] = json!(format!("area-{}", a.id));
                *por_area.entry(a.id.clone()).or_default() += 1;
            }
            p["agente"]["area"] = json!(a.nombre);
        }
        if let Some((g, nsub)) = gasto(&s.id) {
            let h = (t / 3600.0).floor() as i64;
            let hora = g.por_hora.get(&h).copied().unwrap_or(0) + (g.por_hora.get(&(h - 1)).copied().unwrap_or(0) as f64 * ((3600.0 - t % 3600.0) / 3600.0)) as u64;
            let dia: u64 = (0..24).map(|k| g.por_hora.get(&(h - k)).copied().unwrap_or(0)).sum();
            p["agente"]["tokens"] = json!({"entrada": g.entrada, "salida": g.salida, "cache": g.cache, "mensajes": g.mensajes,
                "hora": hora, "dia": dia, "subagentes": nsub});
        }
        let capa_s = p["capa"].clone();
        piezas.push(p);
        conexiones.push(json!({"de": id, "a": format!("cuenta-{}", s.cuenta), "efecto": "gasta", "origen": "traza"}));
        // Sus subagentes de ahora, como piezas hijas de la sesión.
        for x in subagentes(&s.id) {
            let sid = format!("{id}-{}", x["id"].as_str().unwrap_or(""));
            let acabado = x["acabado"] == true;
            let estado = if acabado { "terminado" } else { "trabajando" };
            piezas.push(json!({"id": sid, "nombre": x["encargo"], "tipo": "subagente", "capa": capa_s, "padre": id,
                "que": format!("Subagente {} de {}: {}.", x["tipo"].as_str().unwrap_or(""), s.nombre, x["encargo"].as_str().unwrap_or("")),
                "agente": {"papel": "subagente", "estado": estado, "ultima": x["quieto"], "cuenta": s.cuenta, "tipo": x["tipo"],
                           "tokens": {"total": x["tokens"], "mensajes": x["mensajes"]}},
                "estado": {"salud": if acabado { "quieta" } else { "ok" }, "detalle": format!("{estado}, última actividad {}", x["quieto"].as_str().unwrap_or("")), "fuente": "sesiones"},
                "origen": "traza"}));
        }
        // Quién le ha escrito últimamente (mensajes entre sesiones).
        for n in de {
            if let Some(o) = ss.iter().find(|x| x.nombre == n) {
                conexiones.push(json!({"de": format!("s{}", o.pid), "a": id, "efecto": "escribe", "lleva": "mensajes entre sesiones", "origen": "traza"}));
            }
        }
        if papel == "jefe" {
            conexiones.push(json!({"de": "tu", "a": id, "efecto": "manda", "lleva": "encargos y permisos", "origen": "traza"}));
            if let Some(a) = jefe_de {
                conexiones.push(json!({"de": id, "a": format!("area-{}", a.id), "efecto": "reparte", "lleva": "sesiones de trabajo", "origen": "lectura"}));
            }
        } else if papel == "vigía" {
            if let Some(j) = area.and_then(|a| a.jefe.as_ref()).and_then(|j| ss.iter().find(|x| &x.nombre == j)) {
                conexiones.push(json!({"de": id, "a": format!("s{}", j.pid), "efecto": "avisa", "lleva": "mensajes del canal", "origen": "lectura"}));
            }
        } else if area.is_none() {
            conexiones.push(json!({"de": "tu", "a": id, "efecto": "manda", "origen": "traza"}));
        }
    }
    // La caché de gasto guarda solo las transcripciones de las sesiones vivas y de sus subagentes
    // (`projects/<carpeta>/<sesion>.jsonl` y `projects/<carpeta>/<sesion>/subagents/*.jsonl`).
    let vivas: std::collections::HashSet<&str> = ss.iter().map(|s| s.id.as_str()).filter(|i| !i.is_empty()).collect();
    if let Some(c) = GASTOS.lock().unwrap().as_mut() {
        c.retain(|f, _| {
            let nombre = |p: Option<&Path>| p.and_then(|p| p.file_stem()).and_then(|n| n.to_str()).is_some_and(|n| vivas.contains(n));
            nombre(Some(f)) || nombre(f.parent().and_then(Path::parent))
        });
    }
    // Un área sin sesiones abiertas no se pinta.
    piezas.retain(|p| !p["id"].as_str().unwrap_or("").starts_with("area-") || por_area.contains_key(p["id"].as_str().unwrap_or("").trim_start_matches("area-")));
    let ids: std::collections::HashSet<String> = piezas.iter().filter_map(|p| p["id"].as_str().map(String::from)).collect();
    conexiones.retain(|c| ids.contains(c["de"].as_str().unwrap_or("")) && ids.contains(c["a"].as_str().unwrap_or("")));
    let max = cfg["maxSesiones"].as_u64().unwrap_or(3);
    let mut hallazgos = Vec::new();
    for (a, n) in &por_area {
        if *n as u64 > max {
            hallazgos.push(json!({"tipo": "otro", "gravedad": "media", "frase": format!("El área {a} tiene {n} sesiones de trabajo abiertas; el tope es {max}."),
                "piezas": [format!("area-{a}")], "origen": "traza", "verificado": true}));
        }
    }
    let viejas: Vec<String> = piezas.iter().filter(|p| p["agente"]["quieta_min"].as_f64().is_some_and(|q| q > 1440.0) && p["agente"]["papel"] == "trabajo")
        .filter_map(|p| p["id"].as_str().map(String::from)).collect();
    for (se, cs) in &compartidas {
        let lista = cs.join(" y ");
        hallazgos.push(json!({"tipo": "otro", "gravedad": "media",
            "frase": format!("Las cuentas {lista} tienen iniciada la misma sesión ({se}): son una sola cuota contada {} veces, y repartir áreas o consolas entre ellas no reparte el gasto.", cs.len()),
            "piezas": cs.iter().map(|c| format!("cuenta-{c}")).collect::<Vec<_>>(), "origen": "traza", "verificado": true,
            "arreglo": format!("Inicia en cada una la sesión que le toca: en una shell, {} y luego /login con su correo.",
                cs.iter().map(|c| if c == "desarrollo" { "claude (desarrollo)".to_string() } else { format!("CLAUDE_CONFIG_DIR=~/.claude-{c} claude ({c})") }).collect::<Vec<_>>().join(" o "))}));
    }
    if !viejas.is_empty() {
        hallazgos.push(json!({"tipo": "otro", "gravedad": "baja", "frase": format!("{} sesiones de trabajo llevan más de un día sin hacer nada: se pueden cerrar.", viejas.len()),
            "piezas": viejas, "origen": "traza", "verificado": true, "arreglo": "Escribe /exit en cada una, o pide al jefe de su área que pase /limpieza."}));
    }
    json!({"version": 0, "sistema": {"id": "agentes", "nombre": "Agentes de esta máquina", "orden": 1, "vivo": true,
            "que": format!("{} sesiones de Claude abiertas, quién manda a quién y lo que gasta cada cuenta. Se lee en vivo de esta máquina; no se guarda.", ss.len())},
        "capas": [{"id": "tu", "nombre": "Tú"}, {"id": "jefes", "nombre": "Jefes de área"}, {"id": "vigias", "nombre": "Vigías de canal"},
                  {"id": "trabajo", "nombre": "Sesiones de trabajo"}, {"id": "cuentas", "nombre": "Cuentas y cuota"}],
        "piezas": piezas, "conexiones": conexiones, "hallazgos": hallazgos,
        // Las áreas de ~/Projects/areas.md, también las que no tienen nada abierto: para abrir una sesión de trabajo.
        "areas": ars.iter().filter(|a| a.id != "sin-area").map(|a| json!({"id": a.id, "nombre": a.nombre, "cuenta": a.cuenta, "jefe": a.jefe,
            "jefe_abierto": a.jefe.as_ref().is_some_and(|j| ss.iter().any(|s| &s.nombre == j)), "abiertas": por_area.get(&a.id).copied().unwrap_or(0),
            "carpetas": a.repos.iter().map(|r| r.trim_end_matches("/*")).filter(|r| !r.contains('*')).map(|r| format!("~/Projects/{r}")).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "sesiones": ss.iter().map(|s| s.nombre.clone()).collect::<Vec<_>>(),
        "cuota": {"cuentas": cuotas, "mandos": cfg, "panel": "https://claude.ai/artifact/VXS3Quvk1XBrEfbwpCLqBs"}})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cronometra modelo() con las sesiones reales de esta máquina (lo que el servidor rehace cada 5 s).
    /// cargo test -p pactocode --release -- --ignored cronometra_modelo --nocapture
    #[test]
    fn las_imagenes_pegadas_se_casan_con_su_numero() {
        let mut p = Pegadas::default();
        // Un mensaje normal: los números en una línea y las rutas en la que lo acompaña.
        p.leer(r##"{"type":"user","promptId":"a","imagePasteIds":[8,9],"message":{"content":"[Image #8] [Image #9] mira"}}"##);
        assert!(p.rutas.is_empty());
        // La de otro mensaje no vale, ni la que cita el texto sin ser la que acompaña.
        p.leer(r#"{"type":"user","promptId":"b","isMeta":true,"message":{"content":[{"type":"text","text":"[Image: source: /z.png]"}]}}"#);
        p.leer(r#"{"type":"user","promptId":"a","message":{"content":[{"type":"text","text":"[Image: source: /z.png]"},{"type":"text","text":"[Image: source: /z.png]"}]}}"#);
        assert!(p.rutas.is_empty());
        p.leer(r#"{"type":"user","promptId":"a","isMeta":true,"message":{"content":[{"type":"text","text":"[Image: source: /uno.png]"},{"type":"text","text":"[Image: source: /dos.png]"}]}}"#);
        // Uno enviado mientras trabaja: todo en la misma línea.
        p.leer(r#"{"type":"attachment","attachment":{"imagePasteIds":[13],"inlinedImagePaths":["/tres.png"]}}"#);
        assert_eq!(p.rutas.into_iter().collect::<Vec<_>>(), [(8, "/uno.png".into()), (9, "/dos.png".into()), (13, "/tres.png".to_string())]);
    }

    #[test]
    #[ignore]
    fn cronometra_modelo() {
        let n = 60;
        let _ = modelo(); // la primera lee los ficheros en frío
        let mut ms: Vec<f64> = (0..n).map(|_| { let t = std::time::Instant::now(); std::hint::black_box(modelo()); t.elapsed().as_secs_f64() * 1000.0 }).collect();
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let m = modelo();
        println!("muestras={n} p50_ms={:.1} p95_ms={:.1} max_ms={:.1} piezas={} sesiones={}", ms[n / 2], ms[n * 95 / 100], ms[n - 1],
            m["piezas"].as_array().map_or(0, |a| a.len()), m["sesiones"].as_array().map_or(0, |a| a.len()));
    }

    #[test]
    fn varias_sesiones_de_una_vez() {
        let s = |pid: u64, nombre: &str, estado: &str| Sesion { pid, nombre: nombre.into(), estado: estado.into(), carpeta: "/p".into(), cuenta: "desarrollo".into(),
            id: String::new(), desde: 0.0, interactiva: true, arranque: None };
        let v = elegir(vec![s(7, "a", "busy"), s(8, "b", "idle"), s(9, "c", "shell")], &[9, 7, 5]);
        assert_eq!(v.len(), 2, "ni la que no se pide ni la que no está: {v:?}");
        assert_eq!(v[&7], json!({"pid": 7, "nombre": "a", "estado": "trabajando", "carpeta": "/p"}));
        assert_eq!(v[&9]["estado"], "en la terminal");
    }

    #[test]
    fn lee_fechas() {
        assert_eq!(epoch("1970-01-02T00:00:00Z"), Some(86400.0));
        assert_eq!(epoch("2026-12-15T18:28:42.5Z"), Some(1797359322.5));
    }

    #[test]
    fn lee_areas() {
        let t = "# Áreas\n\n## parques (Empresa Ejemplo S.L.)\n\n- Cuenta: personal (`~/.claude-personal`), desde ayer\n- Jefe: sesión `jefe-parques`, en `~/Projects/parques`\n- Canal: Signal (sesión `signal`)\n- Repos: `parques/*`, `trainalong-*-wt`\n\n## Sin área (personales)\n";
        let a = areas(t);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].id, "parques");
        assert_eq!(a[0].jefe.as_deref(), Some("jefe-parques"));
        assert_eq!(a[0].canal.as_deref(), Some("signal"));
        assert_eq!(a[0].cuenta, "personal");
        assert_eq!(a[0].repos, ["parques/*", "trainalong-*-wt"]);
    }

    #[test]
    fn lee_repos_en_varias_lineas() {
        let t = "## dash (DashOS)\n\n- Cuenta: desarrollo\n- Repos: `dash`, `dashos`,\n  `RelevoJIT`, `webs-freemem`,\n\t`amiberry`, `AmiCachy`, `wifipi`\n- Jefe: sesión `jefe-dash`\n  `no-es-repo`\n\n## otra\n- Repos: `x`\n`fuera`\n";
        let a = areas(t);
        assert_eq!(a[0].repos, ["dash", "dashos", "RelevoJIT", "webs-freemem", "amiberry", "AmiCachy", "wifipi"]);
        assert_eq!(a[0].jefe.as_deref(), Some("jefe-dash"));
        assert_eq!(a[1].repos, ["x"]);
    }

    /// El área dash tal cual está en el areas.md de shiva: la lista de repos sigue en una segunda línea sangrada, y
    /// `- Tablero:` es un campo que el lector no conoce y se salta sin cortar nada.
    #[test]
    fn lee_area_dash_de_shiva() {
        let t = "## dash world\n\n- Cuenta: personal (`~/.claude-personal`)\n- Jefe: sesión `jefe-dash`, en `~/Projects/FreeMEMLang`\n- Canal: Telegram (sesión `telegram`)\n- Tablero: `~/Projects/dash-coordinacion.md`\n- Repos: `FreeMEMLang` (Dash), `dashos`, `dashgit`, `tachyon`, `forja`, `fragua`, `inferencia`, `lorraine`, `trasfondo`,\n  `RelevoJIT`, `webs-freemem`, `amiberry`, `AmiCachy`, `wifipi`\n";
        let a = areas(t);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, "dash");
        assert_eq!(a[0].cuenta, "personal");
        assert_eq!(a[0].jefe.as_deref(), Some("jefe-dash"));
        assert_eq!(a[0].canal.as_deref(), Some("telegram"));
        assert_eq!(a[0].repos, ["FreeMEMLang", "dashos", "dashgit", "tachyon", "forja", "fragua", "inferencia", "lorraine", "trasfondo",
            "RelevoJIT", "webs-freemem", "amiberry", "AmiCachy", "wifipi"]);
    }

    #[test]
    fn sin_reloj_quita_lo_del_reloj() {
        let a = json!({"cuota": {"cuentas": [{"cuenta": "x", "nivel": "VERDE", "ahora": 1.0, "toca": 2.0, "por_dia": 3.0, "dias": 4.0}]}});
        let b = json!({"cuota": {"cuentas": [{"cuenta": "x", "nivel": "VERDE", "ahora": 9.0, "toca": 8.0, "por_dia": 7.0, "dias": 6.0}]}});
        assert_eq!(sin_reloj(&a), sin_reloj(&b));
        assert_ne!(sin_reloj(&a), sin_reloj(&json!({"cuota": {"cuentas": [{"cuenta": "x", "nivel": "ROJO"}]}})));
    }
}
