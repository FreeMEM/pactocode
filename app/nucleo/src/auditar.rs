//! Análisis automáticos que buscan problemas en un proyecto sin ejecutarlo: código que nadie usa y secretos escritos
//! en el código. Cada problema sale como un hallazgo con `auto: true`, `origen: "analisis"` y `verificado: false`;
//! Claude o la persona lo confirman después.
//!
//! Nunca se copia un secreto en el hallazgo: solo el nombre de la variable y el fichero:línea.

use crate::detectar::recorrer;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const MAX_BYTES: u64 = 512 * 1024;
const TEXTO: [&str; 24] = [
    "py", "js", "ts", "jsx", "tsx", "mjs", "cjs", "rs", "dash", "go", "java", "kt", "dart", "rb", "php", "yml", "yaml",
    "json", "toml", "ini", "cfg", "conf", "sh", "tf",
];

fn rel(raiz: &Path, p: &Path) -> String {
    p.strip_prefix(raiz).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn es_prueba(r: &str) -> bool {
    r.split('/').any(|t| {
        t.starts_with("test") || t.starts_with("prueba") || t == "fixtures" || t == "e2e" || t == "__tests__" || t == "mocks"
            || t == "examples" || t == "ejemplos" || t == "docs" || t == "demo" || t == "demos" || t.starts_with("seed")
            || t == "locales" || t == "locale" || t == "i18n" || t == "lang" || t == "translations" || t == "l10n"
    }) || r.ends_with("_test.py") || r.ends_with(".test.js") || r.ends_with(".spec.js") || r.ends_with(".test.ts") || r.ends_with(".spec.ts")
}

/// A qué pieza pertenece cada fichero: la de ruta exacta o, si no, la de la carpeta más larga que lo contiene.
pub(crate) struct Mapa {
    exactos: HashMap<String, String>,
    carpetas: Vec<(String, String)>,
}

impl Mapa {
    pub(crate) fn nuevo(raiz: &Path, m: &Value) -> Self {
        let mut exactos = HashMap::new();
        // (carpeta, prioridad, pieza): si varias piezas citan ficheros de la misma carpeta, es dueña la que cita la
        // carpeta (0), luego la que cita su README o su fichero central (1), luego cualquiera (2).
        let mut carpetas: Vec<(String, u8, String)> = Vec::new();
        for p in m["piezas"].as_array().into_iter().flatten() {
            let Some(id) = p["id"].as_str() else { continue };
            // Una persona, un grupo o un servicio de fuera no son dueños de ficheros, aunque su ficha cite uno.
            if matches!(p["tipo"].as_str(), Some("persona" | "agente" | "externo" | "grupo")) {
                continue;
            }
            for c in p["codigo"].as_array().into_iter().flatten() {
                let Some(r) = c["ruta"].as_str() else { continue };
                if raiz.join(r).is_dir() {
                    carpetas.push((format!("{}/", r.trim_end_matches('/')), 0, id.to_string()));
                } else {
                    exactos.entry(r.to_string()).or_insert_with(|| id.to_string());
                    if let Some((d, f)) = r.rsplit_once('/') {
                        // El README o el fichero central de la carpeta (models.py, __init__.py, mod.rs, index.js) dicen más
                        // de quién es la carpeta que un fichero cualquiera de ella.
                        let fl = f.to_lowercase();
                        let central = fl.starts_with("readme") || matches!(fl.as_str(), "models.py" | "__init__.py" | "mod.rs" | "lib.rs" | "main.rs" | "index.js" | "index.ts" | "index.jsx" | "index.tsx");
                        let prio = if central { 1 } else { 2 };
                        // Un fichero en `app/models/x.py` (Django con los modelos en carpeta): la pieza es la de toda la app.
                        if let Some((app, _)) = d.rsplit_once("/models").filter(|(_, resto)| resto.is_empty() || resto.starts_with('/')) {
                            carpetas.push((format!("{app}/"), 1, id.to_string()));
                        }
                        carpetas.push((format!("{d}/"), prio, id.to_string()));
                    }
                }
            }
        }
        carpetas.sort_by_key(|(d, prio, _)| (std::cmp::Reverse(d.len()), *prio));
        Mapa { exactos, carpetas: carpetas.into_iter().map(|(d, _, id)| (d, id)).collect() }
    }

    pub(crate) fn pieza(&self, r: &str) -> Option<String> {
        self.exactos.get(r).cloned().or_else(|| self.carpetas.iter().find(|(d, _)| r.starts_with(d.as_str())).map(|(_, id)| id.clone()))
    }
}

/// A qué piezas del modelo pertenecen unos ficheros (rutas relativas a `raiz`), sin repetir.
pub fn piezas_de(raiz: &Path, m: &Value, ficheros: &[String]) -> Vec<String> {
    let mapa = Mapa::nuevo(raiz, m);
    let mut v: Vec<String> = Vec::new();
    for f in ficheros {
        if let Some(p) = mapa.pieza(f) {
            if !v.contains(&p) {
                v.push(p);
            }
        }
    }
    v
}

/// Qué ficheros sigue git, repositorio a repositorio (una carpeta puede tener varios dentro). Un .env que git ignora
/// no es un problema; uno que sigue, sí.
struct Git {
    repos: HashMap<PathBuf, Option<HashSet<String>>>,
}

impl Git {
    fn raiz_de(f: &Path) -> Option<PathBuf> {
        f.ancestors().skip(1).find(|d| d.join(".git").exists()).map(Path::to_path_buf)
    }

    /// ¿Lo sigue git? Si no está en ningún repositorio, se considera que sí (se va a compartir tal cual).
    fn sigue(&mut self, f: &Path) -> bool {
        let Some(r) = Self::raiz_de(f) else { return true };
        let lista = self.repos.entry(r.clone()).or_insert_with(|| {
            let out = crate::orden("git").arg("-C").arg(&r).args(["ls-files", "-z"]).output().ok()?;
            out.status.success().then(|| out.stdout.split(|b| *b == 0).filter(|x| !x.is_empty()).map(|x| String::from_utf8_lossy(x).into_owned()).collect())
        });
        match lista {
            Some(l) => f.strip_prefix(&r).map(|x| l.contains(&x.to_string_lossy().replace('\\', "/"))).unwrap_or(true),
            None => true,
        }
    }
}

// ---------- secretos ----------

/// Las credenciales con forma conocida: la lista común de `secretos` (sin los datos personales: en el código suelen ser
/// datos de prueba, y se tapan al enseñarlos, pero no son un secreto escrito).
fn conocidos(l: &str) -> Vec<(String, &'static str)> {
    crate::secretos::buscar(l, false).into_iter().map(|h| (h.patron.que.to_string(), h.patron.grave)).collect()
}

fn asignacion() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r#"(?i)\b([A-Z0-9_]*(?:PASSWORD|PASSWD|SECRET|API_?KEY|TOKEN|ACCESS_KEY|PRIVATE_KEY|CLIENT_SECRET)[A-Z0-9_]*)\b["']?\s*[:=]\s*["']([^"'\s]{8,})["']"#).unwrap()
    })
}

fn entorno() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)^\s*(?:export\s+)?([A-Z0-9_]*(?:PASSWORD|PASSWD|SECRET|API_?KEY|TOKEN|ACCESS_KEY|PRIVATE_KEY)[A-Z0-9_]*)\s*=\s*(\S{8,})").unwrap())
}

fn parece_relleno(v: &str) -> bool {
    let l = v.to_lowercase();
    // Una dirección no es un secreto, salvo que lleve usuario y contraseña dentro (https://u:clave@host).
    if (l.starts_with("http://") || l.starts_with("https://") || l.starts_with("redis://") || l.starts_with("postgres")) && !Regex::new(r"://[^/@\s]+:[^/@\s]+@").unwrap().is_match(v) {
        return true;
    }
    // Una expresión regular (para buscar secretos, por ejemplo) tampoco.
    if v.starts_with('^') || v.ends_with('$') || v.contains("\\w") || v.contains("[A-") {
        return true;
    }
    // Un secreto de verdad parece aleatorio: letras y cifras mezcladas. "auth_token" es el nombre de una clave, no su valor.
    let letras = v.chars().any(|c| c.is_ascii_alphabetic());
    let cifras = v.chars().any(|c| c.is_ascii_digit());
    let mayus_minus = v.chars().any(|c| c.is_ascii_uppercase()) && v.chars().any(|c| c.is_ascii_lowercase());
    // Sin cifras y con forma de nombre (ott.appToken, miApp:sesion, refreshTokenKey) es una clave de almacenamiento.
    if !cifras && (v.contains(['.', ':', '/']) && v.chars().all(|c| c.is_ascii_alphabetic() || ".:_-/".contains(c))
        || Regex::new(r"^[a-z]+(?:[A-Z][a-z]+)+$").unwrap().is_match(v)) {
        return true;
    }
    if !(letras && cifras) && !(mayus_minus && v.len() >= 16) {
        return true;
    }
    ["change", "example", "xxx", "your", "dummy", "fake", "placeholder", "****", "<", "${", "{{", "%(", "env(", "getenv", "environ",
     "todo", "replace", "secret_here", "insecure", "sample", "test", "redacted", "none", "null", "false", "true", "dev-", "local"]
        .iter().any(|x| l.contains(x))
        || v.chars().all(|c| c == v.chars().next().unwrap_or('x'))
}

fn secretos(raiz: &Path, ficheros: &[PathBuf], mapa: &Mapa, git: &mut Git) -> Vec<Value> {
    let mut por_fichero: BTreeMap<String, Vec<(usize, String, &'static str)>> = BTreeMap::new();
    for f in ficheros {
        let r = rel(raiz, f);
        let nombre = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let es_env = nombre.starts_with(".env") && !nombre.ends_with(".example") && !nombre.ends_with(".sample") && !nombre.ends_with(".template");
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !(es_env || TEXTO.contains(&ext)) || es_prueba(&r) || nombre.ends_with(".lock") || nombre == "package-lock.json" {
            continue;
        }
        if !git.sigue(f) {
            continue;
        }
        if fs::metadata(f).map(|m| m.len() > MAX_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(texto) = crate::leer_codigo(f) else { continue };
        for (n, l) in texto.lines().enumerate() {
            // En Rust las pruebas van en el mismo fichero: desde #[cfg(test)] solo hay valores inventados.
            if ext == "rs" && l.trim_start().starts_with("#[cfg(test)]") {
                break;
            }
            if l.len() > 2000 {
                continue;
            }
            let vistos = conocidos(l);
            let hay = !vistos.is_empty();
            for (que, grave) in vistos {
                por_fichero.entry(r.clone()).or_default().push((n + 1, que, grave));
            }
            // Si la línea ya tiene una credencial con forma conocida, no se cuenta otra vez por su nombre.
            let re = if es_env { entorno() } else { asignacion() };
            if let Some(c) = re.captures(l).filter(|_| !hay) {
                let (k, v) = (c.get(1).unwrap().as_str(), c.get(2).unwrap().as_str().trim_matches(|x| x == '"' || x == '\''));
                if !parece_relleno(v) && !v.starts_with('$') {
                    por_fichero.entry(r.clone()).or_default().push((n + 1, k.to_string(), "media"));
                }
            }
        }
    }
    por_fichero.into_iter().map(|(r, v)| {
        let grave = if v.iter().any(|x| x.2 == "alta") { "alta" } else { "media" };
        let nombres: Vec<String> = { let mut s: Vec<String> = v.iter().map(|x| x.1.clone()).collect(); s.dedup(); s };
        let frase = if v.len() == 1 {
            format!("Hay un secreto escrito en {r} ({}). Quien lea el repositorio lo tiene.", nombres[0])
        } else {
            format!("Hay {} secretos escritos en {r} ({}). Quien lea el repositorio los tiene.", v.len(), nombres.join(", "))
        };
        let mut h = json!({"tipo": "seguridad", "gravedad": grave, "frase": frase, "auto": true, "origen": "analisis", "verificado": false,
            "codigo": v.iter().map(|x| json!({"ruta": r, "linea": x.0})).collect::<Vec<_>>(),
            "arreglo": "Sacar el valor a una variable de entorno o a un gestor de secretos, y cambiarlo: el viejo sigue en la historia de git."});
        if let Some(p) = mapa.pieza(&r) {
            h["piezas"] = json!([p]);
        }
        h
    }).collect()
}

// ---------- código que nadie usa ----------

fn es_entrada(f: &Path, texto: &str) -> bool {
    let n = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match f.extension().and_then(|e| e.to_str()) {
        Some("dash") => texto.lines().any(|l| {
            let w = l.split_whitespace().next().unwrap_or("");
            matches!(w, "Main" | "Window" | "Screen" | "Program") && !l.starts_with(' ') && !l.starts_with('\t')
        }) || texto.contains("fn main(") || texto.contains("func main("),
        Some("py") => {
            // Un guion: hace algo al cargarse (un bucle, una llamada o sys.exit sin sangría), o empieza con #!.
            // Lo que va entre comillas triples (documentación) no cuenta.
            let mut en_texto = false;
            let guion = texto.starts_with("#!") || texto.lines().any(|l| {
                let antes = en_texto;
                if (l.matches("\"\"\"").count() + l.matches("\'\'\'").count()) % 2 == 1 {
                    en_texto = !en_texto;
                }
                !antes && !l.starts_with([' ', '\t', '#', '@', ')', ']', '}']) && (["for ", "while ", "with ", "try:"].iter().any(|x| l.starts_with(x))
                    || (l.contains('(') && !l.contains('=') && !["def ", "class ", "import ", "from ", "async def ", "\"", "'"].iter().any(|x| l.starts_with(x)))
                    || l.starts_with("sys.exit("))
            });
            guion || texto.contains("__name__") || matches!(n, "__init__.py" | "__main__.py" | "manage.py" | "setup.py" | "conftest.py" | "wsgi.py" | "asgi.py")
                || n.starts_with("settings") || ["@app.", "@mcp.", "@router.", "@server.", "@shared_task", "@celery", "click.command", "@pytest"]
                    .iter().any(|x| texto.contains(x))
        }
        _ => true,
    }
}

fn muertos(raiz: &Path, m: &Value) -> Vec<Value> {
    let piezas = m["piezas"].as_array().cloned().unwrap_or_default();
    let usados: HashSet<&str> = m["conexiones"].as_array().into_iter().flatten()
        .filter(|c| c["efecto"] == "usa").filter_map(|c| c["a"].as_str()).collect();
    // Sin grafo de importaciones (un modelo escrito a mano) no se puede saber qué no usa nadie.
    if usados.is_empty() {
        return Vec::new();
    }
    let mut por_carpeta: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
    for p in &piezas {
        let (Some(id), Some(r)) = (p["id"].as_str(), p["codigo"][0]["ruta"].as_str()) else { continue };
        if p["tipo"] != "modulo" || usados.contains(id) || es_prueba(r) {
            continue;
        }
        let f = raiz.join(r);
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext != "dash" && ext != "py" {
            continue;
        }
        let Ok(texto) = crate::leer_codigo(&f) else { continue };
        // Una app de Django se carga por su nombre en INSTALLED_APPS, no con import.
        if f.parent().is_some_and(|d| d.join("apps.py").exists()) || f.file_name().is_some_and(|n| n == "apps.py") {
            continue;
        }
        if es_entrada(&f, &texto) {
            continue;
        }
        let carpeta = r.rsplit_once('/').map(|x| x.0).unwrap_or(".").to_string();
        let nombre = p["nombre"].as_str().unwrap_or(id).to_string();
        por_carpeta.entry(carpeta).or_default().push((id.to_string(), nombre, r.to_string()));
    }
    let mut out = Vec::new();
    for (d, v) in por_carpeta {
        let nombres: Vec<&str> = v.iter().map(|x| x.1.as_str()).collect();
        let frase = if v.len() == 1 {
            format!("Nadie importa {} (en {d}) y no es un programa: puede ser código muerto.", nombres[0])
        } else {
            let lista = if nombres.len() > 6 { format!("{} y {} más", nombres[..6].join(", "), nombres.len() - 6) } else { nombres.join(", ") };
            format!("{} módulos de {d} que nadie importa y no son programas: {lista}. Pueden ser código muerto.", v.len())
        };
        out.push(json!({"tipo": "muerto", "gravedad": "baja", "frase": frase, "auto": true, "origen": "analisis", "verificado": false,
            "piezas": v.iter().map(|x| x.0.clone()).collect::<Vec<_>>(),
            "codigo": v.iter().map(|x| json!({"ruta": x.2, "linea": 1})).collect::<Vec<_>>(),
            "arreglo": "Comprobar que no se carga de otra forma (por nombre, desde fuera del proyecto o en pruebas) y, si no, borrarlo."}));
    }
    out
}

/// Todos los hallazgos automáticos de la carpeta `raiz` para el modelo `m` (cuyas rutas cuelgan de `raiz`).
pub fn auditar(raiz: &Path, m: &Value) -> Vec<Value> {
    let ficheros = crate::detectar::recorrer_sistema(raiz, m);
    let mapa = Mapa::nuevo(raiz, m);
    let mut git = Git { repos: HashMap::new() };
    let mut h = secretos(raiz, &ficheros, &mapa, &mut git);
    h.extend(muertos(raiz, m));
    // El frontend o el backend pueden vivir en otro repositorio (sistema.fuente.junto): se cruzan con él.
    let otros: Vec<(PathBuf, Vec<PathBuf>)> = m["sistema"]["fuente"]["junto"].as_array().into_iter().flatten()
        .filter_map(Value::as_str).map(PathBuf::from).filter(|p| p.is_dir()).map(|p| { let f = recorrer(&p); (p, f) }).collect();
    let mut raices: Vec<(&Path, &[PathBuf])> = vec![(raiz, &ficheros)];
    raices.extend(otros.iter().map(|(p, f)| (p.as_path(), f.as_slice())));
    h.extend(crate::rutas::cruzar_varios(&raices, &|r| mapa.pieza(r)));
    h.extend(crate::permisos::revisar(raiz, &ficheros, &|r| mapa.pieza(r)));
    h.extend(crate::consultas::revisar(raiz, &ficheros, &|r| mapa.pieza(r)));
    h
}

/// Las conexiones pantalla → servidor que salen de cruzar las llamadas del frontend con las rutas del backend
/// (también con los repositorios de `sistema.fuente.junto`). Solo las que el modelo aún no tiene.
pub fn conexiones_por_rutas(raiz: &Path, m: &Value) -> Vec<Value> {
    let ficheros = crate::detectar::recorrer_sistema(raiz, m);
    let mapa = Mapa::nuevo(raiz, m);
    let otros: Vec<(PathBuf, Vec<PathBuf>)> = m["sistema"]["fuente"]["junto"].as_array().into_iter().flatten()
        .filter_map(Value::as_str).map(PathBuf::from).filter(|p| p.is_dir()).map(|p| { let f = recorrer(&p); (p, f) }).collect();
    let mut raices: Vec<(&Path, &[PathBuf])> = vec![(raiz, &ficheros)];
    raices.extend(otros.iter().map(|(p, f)| (p.as_path(), f.as_slice())));
    let hay: HashSet<(String, String)> = m["conexiones"].as_array().into_iter().flatten()
        .map(|c| (c["de"].as_str().unwrap_or("").to_string(), c["a"].as_str().unwrap_or("").to_string())).collect();
    crate::rutas::conexiones(&raices, &|r| mapa.pieza(r)).into_iter()
        .filter(|c| !hay.contains(&(c["de"].as_str().unwrap_or("").to_string(), c["a"].as_str().unwrap_or("").to_string()))).collect()
}

/// El aviso automático de antes que es el mismo que `n`, sin repetir uno ya emparejado: por su `id` si los dos lo
/// tienen (la frase cambia con la cuenta: "8 consultas…" pasa a "9 consultas…"); si no, por la frase y las piezas (dos
/// piezas pueden dar la misma frase); y si no, por la frase sola cuando solo uno la tiene. `laxo` se usa en una segunda
/// pasada, para que lo parecido no quite a nadie el suyo exacto.
fn mismo_automatico(viejos: &[&Value], usados: &[bool], n: &Value, laxo: bool) -> Option<usize> {
    let libres = || viejos.iter().enumerate().filter(|(j, _)| !usados[*j]);
    if let Some(id) = n["id"].as_str() {
        if let Some((j, _)) = libres().find(|(_, v)| v["id"].as_str() == Some(id)) {
            return Some(j);
        }
    }
    let piezas = |x: &Value| { let mut p: Vec<String> = x["piezas"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect(); p.sort(); p };
    let misma_frase: Vec<usize> = libres().filter(|(_, v)| v["frase"] == n["frase"] && (v["id"].is_null() || n["id"].is_null())).map(|(j, _)| j).collect();
    if let Some(j) = misma_frase.iter().copied().find(|&j| piezas(viejos[j]) == piezas(n)).or_else(|| (misma_frase.len() == 1).then(|| misma_frase[0])) {
        return Some(j);
    }
    if !laxo {
        return None;
    }
    // Uno de antes de los id cuya cifra ha cambiado ("3 consultas…" ahora es "Una consulta…"): el del mismo tipo y las
    // mismas piezas, o con la misma frase sin cifras hasta los dos puntos ("# rutas del backend no las llama el
    // frontend"), si solo hay uno.
    n["id"].as_str()?;
    let forma = |x: &Value| {
        let f = x["frase"].as_str().unwrap_or("");
        let f = f.split_once(':').map_or(f, |(a, _)| a);
        f.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect::<String>().split('#').filter(|t| !t.is_empty()).collect::<Vec<_>>().join("#")
    };
    let candidatos: Vec<usize> = libres().filter(|(_, v)| v["id"].is_null() && v["tipo"] == n["tipo"])
        .filter(|(_, v)| (!piezas(n).is_empty() && piezas(v) == piezas(n)) || forma(v) == forma(n)).map(|(j, _)| j).collect();
    (candidatos.len() == 1).then(|| candidatos[0])
}

/// Lo que pasa de un aviso automático a su nueva versión: estado, nota y pruebas. Si alguien explicó su decisión en
/// `arreglo` (antes de existir `nota`), esa explicación se guarda como nota: el análisis reescribe `arreglo`. Si la frase
/// ha cambiado y el aviso cita ficheros que antes no citaba, uno aceptado vuelve a abrirse: hay sitios nuevos que mirar.
fn heredar(n: &mut Value, v: &Value) {
    for k in ["estado", "nota", "pruebas", "issue"] {
        if !v[k].is_null() {
            n[k] = v[k].clone();
        }
    }
    let decidido = !v["estado"].is_null() || v["verificado"] == true;
    let escrito = v["arreglo"].as_str().filter(|a| !a.trim().is_empty() && Some(*a) != n["arreglo"].as_str());
    if let (true, Some(a), true) = (decidido, escrito, n["nota"].as_str().is_none_or(|t| t.trim().is_empty())) {
        n["nota"] = json!(a);
    }
    if v["verificado"] == true {
        n["verificado"] = json!(true);
    }
    let rutas = |x: &Value| x["codigo"].as_array().into_iter().flatten().filter_map(|c| c["ruta"].as_str().map(String::from)).collect::<HashSet<_>>();
    if v["frase"] != n["frase"] && v["estado"] == "aceptado" && !rutas(n).is_subset(&rutas(v)) {
        n["estado"] = json!("abierto");
        let antes = format!("Reabierto por el análisis: cita sitios nuevos. Antes decía: \"{}\"", v["frase"].as_str().unwrap_or(""));
        n["nota"] = json!(match n["nota"].as_str().filter(|t| !t.trim().is_empty()) { Some(t) => format!("{antes}\n{t}"), None => antes });
    }
}

/// Cambia los hallazgos automáticos de un modelo por otros nuevos, sin tocar los que apuntaron Claude o la persona.
pub fn sustituir(m: &mut Value, mut nuevos: Vec<Value>) -> (usize, usize) {
    let lista = m["hallazgos"].as_array_mut().map(std::mem::take).unwrap_or_default();
    let antes = lista.iter().filter(|h| h["auto"] == true).count();
    let commit = crate::evidencias::commit_del(m);
    let hoy = crate::busqueda::fecha(crate::busqueda::hoy());
    // Lo que decidió la persona sobre un problema automático (aceptado, arreglado, su nota) y sus pruebas se conservan si
    // vuelve a salir; volver a verlo suma una prueba de `analizar`.
    let viejos: Vec<&Value> = lista.iter().filter(|h| h["auto"] == true).collect();
    let mut usados = vec![false; viejos.len()];
    let mut emparejado = vec![false; nuevos.len()];
    for laxo in [false, true] {
        for (i, n) in nuevos.iter_mut().enumerate() {
            if emparejado[i] { continue; }
            if let Some(j) = mismo_automatico(&viejos, &usados, n, laxo) {
                (usados[j], emparejado[i]) = (true, true);
                heredar(n, viejos[j]);
            }
        }
    }
    for n in nuevos.iter_mut() {
        crate::evidencias::anotar(n, "analizar", commit.as_deref(), &hoy);
    }
    let mut quedan: Vec<Value> = lista.into_iter().filter(|h| h["auto"] != true).collect();
    // Un aviso automático de una sola cita que ya cubre uno escrito a mano (mismo fichero, a tres líneas o menos) sobra:
    // el de mano está leído y explica más.
    let cubierto = |n: &Value| {
        let [c] = n["codigo"].as_array().map(Vec::as_slice).unwrap_or(&[]) else { return false };
        quedan.iter().flat_map(|h| h["codigo"].as_array().into_iter().flatten())
            .any(|x| x["ruta"] == c["ruta"] && (x["linea"].as_i64().unwrap_or(-99) - c["linea"].as_i64().unwrap_or(99)).abs() <= 3)
    };
    nuevos.retain(|n| !cubierto(n));
    let n = nuevos.len();
    quedan.extend(nuevos);
    m["hallazgos"] = Value::Array(quedan);
    (antes, n)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn el_de_mano_cubre_al_automatico() {
        let mut m = json!({"hallazgos": [{"id": "a-mano", "frase": "x", "codigo": [{"ruta": "v.py", "linea": 274}]}]});
        let nuevos = vec![json!({"auto": true, "frase": "cerca", "codigo": [{"ruta": "v.py", "linea": 273}]}),
            json!({"auto": true, "frase": "lejos", "codigo": [{"ruta": "v.py", "linea": 300}]}),
            json!({"auto": true, "frase": "varios", "codigo": [{"ruta": "v.py", "linea": 273}, {"ruta": "w.py", "linea": 1}]})];
        sustituir(&mut m, nuevos);
        let f: Vec<&str> = m["hallazgos"].as_array().unwrap().iter().map(|h| h["frase"].as_str().unwrap()).collect();
        assert_eq!(f, vec!["x", "lejos", "varios"]);
    }

    #[test]
    fn un_guion_es_un_programa() {
        let f = Path::new("probar.py");
        assert!(es_entrada(f, "import sys\nCASES = [\n  1,\n]\nfor c in CASES:\n    print(c)\n"));
        assert!(es_entrada(f, "import sys\nmain()\n"));
        assert!(es_entrada(f, "#!/usr/bin/env python3\nX = 1\n"));
        // Solo definiciones y constantes: un módulo que alguien debería importar.
        assert!(!es_entrada(Path::new("util.py"), "import os\nX = dict(a=1)\n\ndef f():\n    return os.getcwd()\n\nclass A:\n    pass\n"));
        assert!(!es_entrada(Path::new("doc.py"), "\"\"\"Hace (algo) útil.\"\"\"\ndef f():\n    pass\n"));
        assert!(!es_entrada(Path::new("doc.py"), "\"\"\"Primera línea.\nOtra (con paréntesis) sin sangría.\n\"\"\"\ndef f():\n    pass\n"));
    }

    #[test]
    fn encuentra_un_secreto_sin_copiarlo() {
        let dir = std::env::temp_dir().join(format!("pactocode-auditar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("app")).unwrap();
        fs::write(dir.join("app/config.py"), "DEBUG = True\nAPI_KEY = \"q8Zr2LmP0vX7tKw9\"\nOTRA = os.environ['X']\n").unwrap();
        fs::write(dir.join("app/vacio.py"), "PASSWORD = \"changeme-please\"\n").unwrap();
        let m = json!({"piezas": [{"id": "app", "tipo": "modulo", "codigo": [{"ruta": "app", "linea": 1}]}], "conexiones": []});
        let h = auditar(&dir, &m);
        let _ = fs::remove_dir_all(&dir);
        let s: Vec<&Value> = h.iter().filter(|x| x["tipo"] == "seguridad").collect();
        assert_eq!(s.len(), 1, "{h:?}");
        assert_eq!(s[0]["codigo"][0]["linea"], 2);
        assert_eq!(s[0]["piezas"][0], "app");
        assert!(!s[0].to_string().contains("q8Zr2LmP0vX7tKw9"), "el secreto no debe copiarse");
    }

    #[test]
    fn no_mira_las_carpetas_de_fuera() {
        // Una carpeta con su propio mapa (sistema.fuente.fuera) no da hallazgos a este sistema.
        let dir = std::env::temp_dir().join(format!("pactocode-auditar-fuera-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("app")).unwrap();
        fs::create_dir_all(dir.join("otro/src")).unwrap();
        fs::create_dir_all(dir.join("otrosistema")).unwrap();
        fs::write(dir.join("app/config.py"), "API_KEY = \"q8Zr2LmP0vX7tKw9\"\n").unwrap();
        fs::write(dir.join("otro/src/config.py"), "API_KEY = \"z7Yx6WvU5tSr4QpO\"\n").unwrap();
        fs::write(dir.join("otrosistema/config.py"), "API_KEY = \"m3Nb4Vc5Xz6Lk7Jh\"\n").unwrap();
        let m = json!({"sistema": {"fuente": {"fuera": ["otro/"]}},
            "piezas": [{"id": "app", "tipo": "modulo", "codigo": [{"ruta": "app", "linea": 1}]}], "conexiones": []});
        let h = auditar(&dir, &m);
        let _ = fs::remove_dir_all(&dir);
        let rutas: Vec<&str> = h.iter().filter(|x| x["tipo"] == "seguridad").map(|x| x["codigo"][0]["ruta"].as_str().unwrap()).collect();
        // «otro/» salta solo esa carpeta, no «otrosistema», que solo empieza igual.
        assert_eq!(rutas, vec!["app/config.py", "otrosistema/config.py"], "{h:?}");
    }

    #[test]
    fn no_mira_las_pruebas_de_rust() {
        let dir = std::env::temp_dir().join(format!("pactocode-auditar-rs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "const C: &str = \"API_KEY = 'q8Zr2LmP0vX7tKw9'\";\n\n#[cfg(test)]\nmod pruebas {\n    const C: &str = \"TOKEN = 'aB3dE5fG7hJ9kL1mN'\";\n}\n").unwrap();
        fs::write(dir.join("src/solo_pruebas.rs"), "pub fn f() {}\n\n#[cfg(test)]\nmod pruebas {\n    const C: &str = \"API_KEY = 'aB3dE5fG7hJ9kL1mN'\";\n}\n").unwrap();
        let m = json!({"piezas": [{"id": "src", "tipo": "modulo", "codigo": [{"ruta": "src", "linea": 1}]}], "conexiones": []});
        let h = auditar(&dir, &m);
        let _ = fs::remove_dir_all(&dir);
        let s: Vec<&Value> = h.iter().filter(|x| x["tipo"] == "seguridad").collect();
        assert_eq!(s.len(), 1, "solo el de fuera de las pruebas: {h:?}");
        assert_eq!(s[0]["codigo"].as_array().unwrap().len(), 1, "{s:?}");
        assert_eq!(s[0]["codigo"][0]["ruta"], "src/lib.rs");
        assert_eq!(s[0]["codigo"][0]["linea"], 1);
    }

    #[test]
    fn mira_lo_que_no_esta_en_utf8_y_no_los_binarios() {
        let dir = std::env::temp_dir().join(format!("pactocode-auditar-latin1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/viejo.php"), b"// conexi\xf3n\nAPI_KEY = \"q8Zr2LmP0vX7tKw9\"\n").unwrap();
        fs::write(dir.join("src/binario.php"), b"\0\xf3\nAPI_KEY = \"z7Yx6WvU5tSr4QpO\"\n").unwrap();
        let m = json!({"piezas": [{"id": "src", "tipo": "modulo", "codigo": [{"ruta": "src", "linea": 1}]}], "conexiones": []});
        let h = auditar(&dir, &m);
        let _ = fs::remove_dir_all(&dir);
        let s: Vec<&Value> = h.iter().filter(|x| x["tipo"] == "seguridad").collect();
        assert_eq!(s.len(), 1, "{h:?}");
        assert_eq!((&s[0]["codigo"][0]["ruta"], &s[0]["codigo"][0]["linea"]), (&json!("src/viejo.php"), &json!(2)));
    }

    #[test]
    fn sustituir_respeta_lo_manual() {
        let mut m = json!({"hallazgos": [{"frase": "a mano"}, {"frase": "viejo", "auto": true}, {"frase": "sigue", "auto": true, "estado": "aceptado"}]});
        let (antes, n) = sustituir(&mut m, vec![json!({"frase": "nuevo", "auto": true}), json!({"frase": "sigue", "auto": true})]);
        assert_eq!((antes, n), (2, 2));
        let f: Vec<&str> = m["hallazgos"].as_array().unwrap().iter().map(|h| h["frase"].as_str().unwrap()).collect();
        assert_eq!(f, ["a mano", "nuevo", "sigue"]);
        assert_eq!(m["hallazgos"][2]["estado"], "aceptado", "la decisión de la persona se conserva");
    }

    const CONSEJO: &str = "Si el bucle puede ser largo, traer todo de una vez.";
    fn aviso(id: Option<&str>, frase: &str, pieza: &str, ruta: &str) -> Value {
        let mut h = json!({"auto": true, "frase": frase, "piezas": [pieza], "codigo": [{"ruta": ruta, "linea": 1}], "arreglo": CONSEJO});
        if let Some(i) = id { h["id"] = json!(i); }
        h
    }

    #[test]
    fn la_misma_frase_en_dos_piezas_no_se_confunde() {
        // Antes de los id: dos avisos con la misma frase, uno real (abierto) y otro aceptado.
        let mut viejo_iot = aviso(None, "4 consultas (2 ficheros)", "iot", "iot/a.py");
        viejo_iot["estado"] = json!("aceptado");
        viejo_iot["nota"] = json!("Datos de demostración.");
        let mut viejo_rutas = aviso(None, "4 consultas (2 ficheros)", "routes", "routes/a.py");
        viejo_rutas["verificado"] = json!(true);
        let mut m = json!({"hallazgos": [viejo_iot, viejo_rutas]});
        sustituir(&mut m, vec![aviso(Some("c:routes"), "4 consultas (2 ficheros)", "routes", "routes/a.py"),
            aviso(Some("c:iot"), "4 consultas (2 ficheros)", "iot", "iot/a.py")]);
        let h = m["hallazgos"].as_array().unwrap();
        assert!(h[0]["estado"].is_null() && h[0]["nota"].is_null(), "el de routes no hereda lo del de iot: {:?}", h[0]);
        assert_eq!(h[0]["verificado"], true);
        assert_eq!((h[1]["estado"].as_str(), h[1]["nota"].as_str()), (Some("aceptado"), Some("Datos de demostración.")));
    }

    #[test]
    fn con_id_la_cuenta_puede_cambiar() {
        let mut v = aviso(Some("c:iot"), "4 consultas (2 ficheros)", "iot", "iot/a.py");
        v["estado"] = json!("aceptado");
        v["nota"] = json!("Datos de demostración.");
        let mut m = json!({"hallazgos": [v.clone()]});
        sustituir(&mut m, vec![aviso(Some("c:iot"), "5 consultas (2 ficheros)", "iot", "iot/a.py")]);
        assert_eq!(m["hallazgos"][0]["estado"], "aceptado", "mismos ficheros: sigue aceptado");
        assert_eq!(m["hallazgos"][0]["nota"], "Datos de demostración.");
        // Cita un fichero nuevo: se reabre, con la nota de antes y por qué.
        let mut m = json!({"hallazgos": [v]});
        let mut n = aviso(Some("c:iot"), "6 consultas (3 ficheros)", "iot", "iot/a.py");
        n["codigo"].as_array_mut().unwrap().push(json!({"ruta": "iot/nuevo.py", "linea": 9}));
        sustituir(&mut m, vec![n]);
        let h = &m["hallazgos"][0];
        assert_eq!(h["estado"], "abierto");
        let nota = h["nota"].as_str().unwrap();
        assert!(nota.contains("4 consultas (2 ficheros)") && nota.contains("Datos de demostración."), "{nota}");
    }

    #[test]
    fn uno_de_antes_de_los_id_con_otra_cifra_se_reconoce() {
        let mut v = aviso(None, "3 consultas (2 ficheros)", "portales", "p/a.py");
        v["tipo"] = json!("rendimiento");
        v["verificado"] = json!(true);
        v["arreglo"] = json!("Real: una consulta por planificación.");
        let mut otra = aviso(None, "317 rutas del backend no las llama el frontend: /a, /b.", "x", "x.py");
        otra["tipo"] = json!("muerto");
        otra["estado"] = json!("aceptado");
        let mut m = json!({"hallazgos": [v, otra]});
        let mut n1 = aviso(Some("c:portales"), "Una consulta (p/a.py)", "portales", "p/a.py");
        n1["tipo"] = json!("rendimiento");
        let mut n2 = aviso(Some("rutas"), "318 rutas del backend no las llama el frontend: /a, /c.", "y", "x.py");
        n2["tipo"] = json!("muerto");
        sustituir(&mut m, vec![n1, n2]);
        let h = m["hallazgos"].as_array().unwrap();
        assert_eq!((h[0]["nota"].as_str(), h[0]["verificado"].as_bool()), (Some("Real: una consulta por planificación."), Some(true)));
        assert_eq!(h[1]["estado"], "aceptado", "{:?}", h[1]);
    }

    #[test]
    fn la_explicacion_escrita_en_arreglo_pasa_a_nota() {
        let mut v = aviso(None, "Secreto en x.py", "a", "x.py");
        v["estado"] = json!("aceptado");
        v["arreglo"] = json!("Falso aviso: es el nombre de un límite.");
        let sin_mirar = aviso(None, "Secreto en y.py", "a", "y.py");
        let mut m = json!({"hallazgos": [v, sin_mirar]});
        sustituir(&mut m, vec![aviso(None, "Secreto en x.py", "a", "x.py"), aviso(None, "Secreto en y.py", "a", "y.py")]);
        let h = m["hallazgos"].as_array().unwrap();
        assert_eq!(h[0]["nota"], "Falso aviso: es el nombre de un límite.");
        assert_eq!(h[0]["arreglo"], CONSEJO, "arreglo vuelve a ser el consejo del análisis");
        assert!(h[1]["nota"].is_null(), "nadie lo miró: no hay nota que guardar");
    }
}
