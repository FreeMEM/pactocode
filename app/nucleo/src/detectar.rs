//! Saca el esqueleto del modelo de un proyecto cualquiera, sin ejecutar nada y en segundos.
//!
//! Reconoce: ficheros de contenedores (compose), paquetes de JavaScript (React, Next, Vue, Express…), Flutter, Django
//! (la pieza; sus módulos los saca `extraer_django.py`), crates de Rust, módulos de Dash (`import "…"`), inventarios de
//! Ansible, recursos de Terraform y manifiestos de Kubernetes. Si no reconoce nada, usa las carpetas con código.
//!
//! Todo lo que produce lleva `origen: "analisis"` y el fichero:línea donde lo encontró. Lo demás (qué hace cada
//! pieza, recorridos, promesas) lo añade Claude al estudiar el proyecto.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

pub(crate) const SALTAR: [&str; 26] = [
    "node_modules", ".git", "target", "build", "dist", ".venv", "venv", "__pycache__", ".next", "migrations",
    ".dart_tool", "third_party", "vendor", ".idea", ".vscode", "coverage", "e2e-report", "test-results", ".gradle",
    "backups", "archivo", ".playwright-mcp", "site-packages", ".cache", "tmp", ".pytest_cache",
];
const CODIGO: [&str; 18] =
    ["rs", "py", "js", "ts", "jsx", "tsx", "go", "java", "kt", "dart", "c", "h", "cpp", "dash", "swift", "rb", "php", "vue"];
const MAX_FICHEROS: usize = 40_000;
const CAPAS: [(&str, &str); 6] = [
    ("cliente", "Quien lo usa"),
    ("servidor", "Servidor"),
    ("codigo", "Código"),
    ("datos", "Datos"),
    ("infra", "Máquinas"),
    ("fuera", "Fuera"),
];

pub struct Proyecto {
    raiz: PathBuf,
    ficheros: Vec<PathBuf>,
    piezas: Vec<Value>,
    ids: HashSet<String>,
    conexiones: Vec<Value>,
    pares: HashSet<(String, String)>,
    pub notas: Vec<String>,
    pub django: Vec<(PathBuf, String)>,
    /// Cada servicio de compose con las carpetas que construye (su contexto y lo que copia su Dockerfile).
    construye: Vec<(String, Vec<String>)>,
}

pub fn slug(s: &str) -> String {
    let mut r = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            r.push(c);
        } else if !r.ends_with('-') {
            r.push('-');
        }
    }
    r.trim_matches('-').to_string()
}

/// Pruebas, documentación y ejemplos: se ven desde el nivel medio.
fn es_secundaria(ruta: &str) -> bool {
    ruta.split('/').any(|t| {
        matches!(t, "docs" | "doc" | "examples" | "ejemplos" | "benches" | "bench" | "fixtures" | "samples" | "demo" | "demos" | "tutorial"
            | "tools" | "scripts" | "herramientas")
            || t.starts_with("test") || t.starts_with("prueba")
    })
}

/// La primera frase del comentario con que empieza un fichero: `# …` (Dash, Python, shell), `//! …` y `// …`
/// (Rust, JavaScript), `-- …` o un docstring de Python. Es lo que el autor dice que hace el módulo: vale más que
/// "Módulo de Dash". Se salta el shebang, las líneas vacías y las de licencia; corta en el primer punto y seguido
/// o a las 200 letras.
pub(crate) fn cabecera(texto: &str) -> Option<String> {
    let mut parrafo = String::new();
    let mut en_doc = false;
    for l in texto.lines().take(40) {
        let t = l.trim();
        if t.starts_with("#!") && parrafo.is_empty() {
            continue;
        }
        let quitar = |t: &str| -> Option<String> {
            // `#include`, `#define`, `#[derive]`: código, no comentario. Un comentario con # lleva espacio o nada detrás.
            if t.starts_with('#') && t[1..].starts_with(|c: char| c.is_alphanumeric() || c == '[' || c == '!') {
                return None;
            }
            // Un bloque de C: `/* … */` o `/** … */`, y las líneas de en medio que empiezan por `*`.
            if let Some(r) = t.strip_prefix("/**").or_else(|| t.strip_prefix("/*")) {
                return Some(r.trim_end_matches("*/").trim().to_string());
            }
            if let Some(r) = t.strip_prefix('*') {
                if !t.starts_with("*/") {
                    return Some(r.trim_end_matches("*/").trim().to_string());
                }
                return Some(String::new());
            }
            for m in ["//!", "///", "//", "#", "--", ";;"] {
                if let Some(r) = t.strip_prefix(m) {
                    return Some(r.trim().to_string());
                }
            }
            None
        };
        let linea = if en_doc {
            if let Some(i) = t.find("\"\"\"") { en_doc = false; Some(t[..i].trim().to_string()) } else { Some(t.to_string()) }
        } else if let Some(r) = t.strip_prefix("\"\"\"").or_else(|| t.strip_prefix("r\"\"\"")) {
            if let Some(i) = r.find("\"\"\"") { Some(r[..i].trim().to_string()) } else { en_doc = true; Some(r.trim().to_string()) }
        } else if t.is_empty() && parrafo.is_empty() {
            continue;
        } else {
            quitar(t)
        };
        let Some(linea) = linea else { break };
        let bajo = linea.to_lowercase();
        if parrafo.is_empty() && (bajo.contains("copyright") || bajo.contains("license") || bajo.contains("licencia") || bajo.starts_with("-*-")
            || bajo.starts_with("spdx") || linea.chars().all(|c| !c.is_alphanumeric())) {
            continue;
        }
        if linea.is_empty() {
            if parrafo.is_empty() { continue } else { break }
        }
        // Un título sin punto ("Dash Language Semantic Analyzer") y luego la frase: se unen con dos puntos.
        let titulo = !parrafo.is_empty() && parrafo.len() <= 60
            && !parrafo.ends_with(['.', ',', ';', ':', ')']) && linea.starts_with(|c: char| c.is_uppercase());
        if titulo {
            let mut c = linea.chars();
            let resto: String = c.next().map(|x| x.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default();
            parrafo.push_str(": ");
            parrafo.push_str(&resto);
        } else {
            if !parrafo.is_empty() {
                parrafo.push(' ');
            }
            parrafo.push_str(&linea);
        }
        if parrafo.contains(". ") || parrafo.len() > 220 || (!en_doc && parrafo.ends_with('.')) {
            break;
        }
    }
    let p = parrafo.trim();
    if p.len() < 8 {
        return None;
    }
    let mut frase = match p.find(". ") { Some(i) => p[..=i].to_string(), None => p.to_string() };
    if frase.chars().count() > 200 {
        let corte: String = frase.chars().take(200).collect();
        frase = format!("{}…", corte.rsplit_once(' ').map_or(corte.as_str(), |(a, _)| a));
    }
    let mut c = frase.chars();
    Some(c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default())
}

/// La primera frase del primer párrafo de un README, sin títulos, insignias, enlaces de idioma ni marcas de Markdown.
pub(crate) fn frase_de_readme(texto: &str) -> Option<String> {
    let mut parrafo = String::new();
    for l in texto.lines().take(60) {
        let t = l.trim();
        let adorno = t.starts_with(['#', '[', '!', '<', '>', '|', '-', '=']) || t.starts_with("```") || t.contains(" | ") || (t.starts_with('*') && t.ends_with('*'));
        if t.is_empty() || (adorno && parrafo.is_empty()) {
            if parrafo.is_empty() { continue } else { break }
        }
        if adorno {
            break;
        }
        if !parrafo.is_empty() {
            parrafo.push(' ');
        }
        parrafo.push_str(t);
    }
    let limpio = regex::Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap().replace_all(&parrafo, "$1").replace(['`', '*'], "");
    cabecera(&format!("# {limpio}"))
}

fn linea_de(texto: &str, aguja: &str) -> usize {
    texto.lines().position(|l| l.contains(aguja)).map_or(1, |n| n + 1)
}

/// Los ficheros de `raiz` que miran los análisis automáticos del sistema `m`: todos menos los de las carpetas de
/// `sistema.fuente.fuera` (relativas a `raiz`), que tienen su propio mapa.
pub(crate) fn recorrer_sistema(raiz: &Path, m: &serde_json::Value) -> Vec<PathBuf> {
    let fuera: Vec<PathBuf> = m["sistema"]["fuente"]["fuera"].as_array().into_iter().flatten()
        .filter_map(serde_json::Value::as_str)
        .map(|c| c.trim_start_matches("./").trim_end_matches('/'))
        .filter(|c| !c.is_empty())
        .map(|c| raiz.join(c))
        .collect();
    let mut v = recorrer(raiz);
    v.retain(|f| !fuera.iter().any(|c| f.starts_with(c)));
    v
}

pub(crate) fn recorrer(raiz: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    let mut pila = vec![(raiz.to_path_buf(), 0)];
    while let Some((dir, prof)) = pila.pop() {
        let Ok(it) = fs::read_dir(&dir) else { continue };
        let mut hijos: Vec<_> = it.filter_map(Result::ok).collect();
        hijos.sort_by_key(|e| e.file_name());
        for e in hijos {
            let nombre = e.file_name().to_string_lossy().into_owned();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                let copia_de_trabajo = e.path().join(".git").is_file();
                if prof < 7 && !copia_de_trabajo && !SALTAR.contains(&nombre.as_str()) && !(nombre.starts_with('.') && nombre != ".github") {
                    pila.push((e.path(), prof + 1));
                }
            } else if t.is_file() {
                v.push(e.path());
                if v.len() >= MAX_FICHEROS {
                    return v;
                }
            }
        }
    }
    v.sort();
    v
}

impl Proyecto {
    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.raiz).unwrap_or(p).to_string_lossy().replace('\\', "/")
    }

    fn codigo(&self, p: &Path, linea: usize) -> Value {
        json!([{"ruta": self.rel(p), "linea": linea}])
    }

    #[allow(clippy::too_many_arguments)]
    fn pieza(&mut self, id: &str, nombre: &str, tipo: &str, capa: &str, nivel: u8, padre: Option<&str>, que: &str,
             fichero: &Path, linea: usize) -> String {
        let id = id.to_string();
        if self.ids.insert(id.clone()) {
            let mut p = json!({"id": id, "nombre": nombre, "tipo": tipo, "capa": capa, "nivel": nivel, "que": que,
                "codigo": self.codigo(fichero, linea), "origen": "analisis"});
            if let Some(padre) = padre {
                p["padre"] = json!(padre);
            }
            self.piezas.push(p);
        }
        id
    }

    fn tipo(&self, id: &str) -> String {
        self.piezas.iter().find(|p| p["id"] == id).and_then(|p| p["tipo"].as_str()).unwrap_or("").to_string()
    }

    fn conectar(&mut self, de: &str, a: &str, efecto: &str, lleva: &str, fichero: &Path, linea: usize) {
        if de == a || !self.pares.insert((de.to_string(), a.to_string())) {
            return;
        }
        self.conexiones.push(json!({"de": de, "a": a, "efecto": efecto, "lleva": lleva,
            "codigo": self.codigo(fichero, linea), "origen": "analisis"}));
    }

    fn efecto_hacia(&self, id: &str) -> &'static str {
        match self.tipo(id).as_str() {
            "db" => "db.write",
            "cache" => "cache.write",
            "cola" => "queue.push",
            "ficheros" => "fs.write",
            _ => "net.call",
        }
    }

    fn con_nombre(&self, nombres: &[&str]) -> Vec<PathBuf> {
        self.ficheros.iter().filter(|f| f.file_name().and_then(|n| n.to_str()).is_some_and(|n| nombres.contains(&n))).cloned().collect()
    }

    // ---------- contenedores ----------
    fn compose(&mut self) {
        let es_compose = |n: &str| {
            (n.starts_with("compose") || n.starts_with("docker-compose") || n.starts_with("podman-compose"))
                && (n.ends_with(".yml") || n.ends_with(".yaml"))
        };
        // Con nombre de compose, hasta tres carpetas de hondo; con otro nombre (`local.yml`, `production.yml`, como en
        // cookiecutter-django), solo en la raíz o una carpeta, y si de verdad lo es: `services` con `image` o `build`.
        let yaml = |n: &str| n.ends_with(".yml") || n.ends_with(".yaml");
        let mut ficheros: Vec<PathBuf> = self.ficheros.iter()
            .filter(|f| f.file_name().and_then(|n| n.to_str()).is_some_and(es_compose))
            .filter(|f| self.rel(f).matches('/').count() <= 3).cloned().collect();
        ficheros.extend(self.ficheros.iter()
            .filter(|f| f.file_name().and_then(|n| n.to_str()).is_some_and(|n| yaml(n) && !es_compose(n) && !n.starts_with('.')))
            .filter(|f| self.rel(f).matches('/').count() <= 1 && !self.rel(f).starts_with('.')).cloned());
        for f in ficheros {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            let Ok(docs) = YamlLoader::load_from_str(&texto) else { continue };
            let Some(Yaml::Hash(servicios)) = docs.first().map(|d| d["services"].clone()) else { continue };
            let es_servicio = |v: &Yaml| !v["image"].is_badvalue() || !v["build"].is_badvalue();
            if servicios.is_empty() || !servicios.values().any(es_servicio) { continue }
            let nombres: Vec<String> = servicios.keys().filter_map(|k| k.as_str().map(String::from)).collect();
            let grupo = slug(&self.rel(f.parent().unwrap_or(&self.raiz)));
            let id_de = |n: &str| if grupo.is_empty() { format!("svc-{}", slug(n)) } else { format!("svc-{grupo}-{}", slug(n)) };
            let base_compose = f.parent().unwrap_or(&self.raiz).to_path_buf();
            for (k, s) in &servicios {
                let Some(n) = k.as_str() else { continue };
                let dirs = self.carpetas_de_build(&base_compose, &s["build"]);
                if !dirs.is_empty() {
                    self.construye.push((id_de(n), dirs));
                }
                let imagen = s["image"].as_str().unwrap_or("").to_lowercase();
                let orden = match &s["command"] {
                    Yaml::String(c) => c.to_lowercase(),
                    Yaml::Array(a) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ").to_lowercase(),
                    _ => String::new(),
                };
                let todo = format!("{} {imagen} {orden}", n.to_lowercase());
                let tiene = |xs: &[&str]| xs.iter().any(|x| todo.contains(x));
                let (tipo, capa) = if tiene(&["postgres", "postgis", "mysql", "mariadb", "mongo", "timescale", "clickhouse"]) {
                    ("db", "datos")
                } else if tiene(&["redis", "valkey", "memcache", "keydb", "dragonfly"]) {
                    ("cache", "datos")
                } else if tiene(&["rabbitmq", "kafka", "nats", "mosquitto", "emqx"]) {
                    ("cola", "datos")
                } else if tiene(&["minio", "seaweed", "s3"]) {
                    ("ficheros", "datos")
                } else if tiene(&["beat", "cron", "scheduler"]) {
                    ("planificador", "servidor")
                } else if tiene(&["worker", "celery", "consumer"]) {
                    ("trabajador", "servidor")
                } else if tiene(&["nginx", "caddy", "haproxy", "traefik", "envoy"]) {
                    ("api", "servidor")
                } else if tiene(&["grafana", "prometheus", "loki", "tempo", "alloy", "otel"]) {
                    ("trabajador", "infra")
                } else if tiene(&["vite", "next", "react", "frontend", "web", "portal", "nuxt"]) {
                    ("pantalla", "cliente")
                } else {
                    ("api", "servidor")
                };
                let que = if imagen.is_empty() { "Contenedor construido desde el proyecto.".to_string() } else { format!("Contenedor con la imagen {imagen}.") };
                let l = linea_de(&texto, &format!("  {n}:"));
                self.pieza(&id_de(n), n, tipo, capa, 1, None, &que, &f, l);
            }
            for (k, s) in &servicios {
                let Some(n) = k.as_str() else { continue };
                let deps: Vec<String> = match &s["depends_on"] {
                    Yaml::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                    Yaml::Hash(h) => h.keys().filter_map(|x| x.as_str().map(String::from)).collect(),
                    _ => vec![],
                };
                let l = linea_de(&texto, &format!("  {n}:"));
                for d in deps {
                    let (a, b) = (id_de(n), id_de(&d));
                    let ef = self.efecto_hacia(&b);
                    self.conectar(&a, &b, ef, "depende de", &f, l);
                }
                let entorno: Vec<String> = match &s["environment"] {
                    Yaml::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                    Yaml::Hash(h) => h.iter().map(|(k, v)| format!("{}={}", k.as_str().unwrap_or(""), v.as_str().unwrap_or(""))).collect(),
                    _ => vec![],
                };
                for e in entorno {
                    for otro in &nombres {
                        if otro != n && (e.contains(&format!("//{otro}:")) || e.contains(&format!("@{otro}:")) || e.contains(&format!("//{otro}/"))) {
                            let (a, b) = (id_de(n), id_de(otro));
                            let ef = self.efecto_hacia(&b);
                            let lleva = e.split('=').next().unwrap_or("").to_string();
                            self.conectar(&a, &b, ef, &lleva, &f, linea_de(&texto, &e));
                        }
                    }
                }
            }
            self.notas.push(format!("{} servicios en {}", servicios.len(), self.rel(&f)));
        }
    }

    /// Las carpetas del proyecto que construye un `build:` de compose: el contexto, si no es la raíz, y la primera
    /// carpeta de cada COPY/ADD de su Dockerfile (`COPY web/package.json ./` da "web").
    fn carpetas_de_build(&self, base: &Path, b: &Yaml) -> Vec<String> {
        let (ctx, df) = match b {
            Yaml::String(c) => (c.clone(), "Dockerfile".to_string()),
            Yaml::Hash(_) => (b["context"].as_str().unwrap_or(".").to_string(), b["dockerfile"].as_str().unwrap_or("Dockerfile").to_string()),
            _ => return vec![],
        };
        let ctx = base.join(&ctx);
        let ctx = ctx.canonicalize().unwrap_or(ctx);
        let mut v = Vec::new();
        let r = self.rel(&ctx);
        if ctx.starts_with(&self.raiz) && !r.is_empty() && ctx != self.raiz {
            v.push(r);
        }
        let copia = regex::Regex::new(r"(?mi)^\s*(?:COPY|ADD)\s+((?:--\S+\s+)*)(.+)$").unwrap();
        if let Ok(t) = fs::read_to_string(ctx.join(&df)) {
            for c in copia.captures_iter(&t) {
                if c[1].contains("--from") {
                    continue;
                }
                let partes: Vec<&str> = c[2].split_whitespace().collect();
                for src in partes.iter().take(partes.len().saturating_sub(1)) {
                    let primera = src.trim_start_matches("./").split('/').next().unwrap_or("");
                    if primera.is_empty() || primera == "." || primera.contains(['*', '$']) || !src.contains('/') {
                        continue;
                    }
                    let d = ctx.join(primera);
                    if d.is_dir() && d.starts_with(&self.raiz) {
                        let rr = self.rel(&d);
                        if !v.contains(&rr) {
                            v.push(rr);
                        }
                    }
                }
            }
        }
        v
    }

    /// Una pieza que vive en la carpeta que construye un servicio de compose es ese servicio por dentro (el servicio
    /// "web" y la carpeta web): va dentro, en vez de salir dos veces.
    fn anidar_construidos(&mut self) {
        for (svc, dirs) in self.construye.clone() {
            if !self.ids.contains(&svc) {
                continue;
            }
            let dentro: Vec<usize> = self.piezas.iter().enumerate().filter(|(_, p)| {
                p["padre"].is_null() && p["id"].as_str().is_some_and(|i| i != svc && !i.starts_with("svc-"))
                    && p["codigo"].as_array().into_iter().flatten().filter_map(|c| c["ruta"].as_str())
                        .any(|r| dirs.iter().any(|d| r == d || r.starts_with(&format!("{d}/"))))
            }).map(|(i, _)| i).collect();
            if let [i] = dentro[..] {
                let capa = self.piezas.iter().find(|p| p["id"] == svc.as_str()).and_then(|p| p["capa"].as_str().map(String::from));
                let p = &mut self.piezas[i];
                p["padre"] = json!(svc);
                p["nivel"] = json!(2);
                if let Some(c) = capa {
                    p["capa"] = json!(c);
                }
            }
        }
    }

    // ---------- JavaScript ----------
    fn javascript(&mut self) {
        for f in self.con_nombre(&["package.json"]) {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&texto) else { continue };
            let mut deps: HashSet<String> = HashSet::new();
            for k in ["dependencies", "devDependencies"] {
                if let Some(o) = v[k].as_object() {
                    deps.extend(o.keys().cloned());
                }
            }
            let dir = f.parent().unwrap_or(&self.raiz).to_path_buf();
            let rel = self.rel(&dir);
            let nombre = v["name"].as_str().map(String::from).unwrap_or_else(|| if rel.is_empty() { "web".into() } else { rel.clone() });
            let tiene = |x: &str| deps.contains(x);
            let movil = tiene("react-native") || tiene("expo");
            let (tipo, capa, que) = if movil {
                ("pantalla", "cliente", if tiene("expo") { "App móvil con React Native y Expo (Android e iOS)." } else { "App móvil con React Native (Android e iOS)." })
            } else if tiene("next") {
                ("pantalla", "cliente", "Web con Next.js: páginas pintadas en el servidor y en el navegador.")
            } else if tiene("react") || tiene("vue") || tiene("svelte") || tiene("@angular/core") || tiene("solid-js") || tiene("preact") {
                ("pantalla", "cliente", "Web que corre en el navegador.")
            } else if tiene("express") || tiene("fastify") || tiene("@nestjs/core") || tiene("koa") || tiene("hono") {
                ("api", "servidor", "Servidor en JavaScript.")
            } else {
                continue;
            };
            let mut que = que.to_string();
            if tiene("@capacitor/core") {
                que.push_str(" También se empaqueta como app móvil (Capacitor).");
            }
            let id = format!("js-{}", if rel.is_empty() { slug(&nombre) } else { slug(&rel) });
            self.pieza(&id, &nombre, tipo, capa, 1, None, &que, &f, linea_de(&texto, "\"name\""));
            self.notas.push(format!("{} en {}", if movil { "app móvil" } else { "web" }, if rel.is_empty() { "." } else { &rel }));
        }
    }

    fn flutter(&mut self) {
        for f in self.con_nombre(&["pubspec.yaml"]) {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            if !texto.contains("flutter") {
                continue;
            }
            let nombre = texto.lines().find_map(|l| l.strip_prefix("name:")).map(|s| s.trim().to_string()).unwrap_or("app".into());
            let rel = self.rel(f.parent().unwrap_or(&self.raiz));
            self.pieza(&format!("flutter-{}", slug(&rel)), &nombre, "app", "cliente", 1, None, "App de Flutter (móvil o escritorio).", &f, 1);
            self.notas.push(format!("app Flutter en {rel}"));
        }
    }

    fn django(&mut self) {
        for f in self.con_nombre(&["manage.py"]) {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            if !texto.contains("django") {
                continue;
            }
            let dir = f.parent().unwrap_or(&self.raiz).to_path_buf();
            let rel = self.rel(&dir);
            let id = format!("dj-{}", slug(if rel.is_empty() { "backend" } else { &rel }));
            self.pieza(&id, "Backend Django", "api", "servidor", 1, None, "Servidor en Python con Django.", &f, 1);
            self.django.push((dir, id));
            self.notas.push(format!("Django en {}", if rel.is_empty() { "." } else { &rel }));
        }
    }

    // ---------- Python ----------
    fn python(&mut self) {
        let django: Vec<PathBuf> = self.django.iter().map(|(d, _)| d.clone()).collect();
        let es_paquete = |d: &Path| d.join("__init__.py").is_file();
        let mut raices: Vec<PathBuf> = self.ficheros.iter()
            .filter(|f| f.file_name().is_some_and(|n| n == "__init__.py"))
            .filter_map(|f| f.parent().map(Path::to_path_buf))
            .filter(|d| !d.parent().is_some_and(es_paquete))
            .filter(|d| !django.iter().any(|dj| d.starts_with(dj)))
            .filter(|d| !d.components().any(|c| c.as_os_str() == "tests" || c.as_os_str() == "test"))
            .collect();
        raices.sort();
        raices.dedup();
        if raices.is_empty() || raices.len() > 40 {
            return;
        }
        let mut modulos: HashMap<String, String> = HashMap::new();
        let mut por_fichero: Vec<(PathBuf, String, String)> = Vec::new();
        for r in &raices {
            let base = r.parent().unwrap_or(&self.raiz).to_path_buf();
            let rid = format!("py-{}", slug(&self.rel(r)));
            let fichs: Vec<PathBuf> = self.ficheros.iter().filter(|f| f.starts_with(r) && f.extension().is_some_and(|e| e == "py")).cloned().collect();
            let nombre = r.file_name().unwrap().to_string_lossy().into_owned();
            let ini = r.join("__init__.py");
            let dice = fs::read_to_string(&ini).ok().and_then(|t| cabecera(&t));
            let que = match dice {
                Some(d) => format!("{} ({} módulos de Python.)", d.trim_end_matches('.'), fichs.len()).replace(".)", ")"),
                None => format!("Paquete de Python con {} módulos.", fichs.len()),
            };
            self.pieza(&rid, &nombre, "modulo", "codigo", 1, None, &que, &ini, 1);
            for f in fichs {
                let rel = f.strip_prefix(&base).unwrap().with_extension("");
                let mut punto: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                if punto.last().is_some_and(|x| x == "__init__") {
                    punto.pop();
                    modulos.insert(punto.join("."), rid.clone());
                    por_fichero.push((f.clone(), punto.join("."), rid.clone()));
                    continue;
                }
                let mid = format!("py-{}", slug(&self.rel(&f.with_extension(""))));
                let nombre = f.file_name().unwrap().to_string_lossy().into_owned();
                let nivel = if self.ficheros.len() > 400 { 3 } else { 2 };
                let que = fs::read_to_string(&f).ok().and_then(|t| cabecera(&t)).unwrap_or_else(|| "Módulo de Python.".into());
                self.pieza(&mid, &nombre, "modulo", "codigo", nivel, Some(&rid), &que, &f, 1);
                modulos.insert(punto.join("."), mid.clone());
                por_fichero.push((f.clone(), punto.join("."), mid));
            }
        }
        for (f, punto, id) in por_fichero {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            let paquete: Vec<&str> = if f.file_name().is_some_and(|n| n == "__init__.py") { punto.split('.').collect() }
                else { let v: Vec<&str> = punto.split('.').collect(); v[..v.len() - 1].to_vec() };
            let lineas: Vec<&str> = texto.lines().collect();
            for (n, l) in lineas.iter().enumerate() {
                let t = l.trim_start();
                let nombre = if let Some(r) = t.strip_prefix("from ") { r.split_whitespace().next() }
                    else if let Some(r) = t.strip_prefix("import ") { r.split([' ', ',']).next() } else { None };
                let Some(nombre) = nombre else { continue };
                // "from paquete import a, b": también pueden ser módulos (paquete.a, paquete.b); sigue los paréntesis.
                let mut importados: Vec<String> = Vec::new();
                if t.starts_with("from ") {
                    if let Some((_, resto)) = t.split_once(" import ") {
                        let mut txt = resto.to_string();
                        if txt.contains('(') && !txt.contains(')') {
                            for siguiente in lineas.iter().skip(n + 1).take(60) {
                                txt.push(' ');
                                txt.push_str(siguiente);
                                if siguiente.contains(')') { break; }
                            }
                        }
                        importados = txt.replace(['(', ')', '\\'], " ").split(',')
                            .filter_map(|x| x.split_whitespace().next().map(String::from))
                            .filter(|x| x.chars().all(|c| c.is_alphanumeric() || c == '_')).collect();
                    }
                }
                let absoluto = if nombre.starts_with('.') {
                    let puntos = nombre.chars().take_while(|c| *c == '.').count();
                    if puntos > paquete.len() + 1 { continue; }
                    let mut v: Vec<&str> = paquete[..paquete.len() + 1 - puntos].to_vec();
                    let resto = &nombre[puntos..];
                    if !resto.is_empty() { v.extend(resto.split('.')); }
                    v.join(".")
                } else { nombre.to_string() };
                for nombre in &importados {
                    let completo = if absoluto.is_empty() { nombre.clone() } else { format!("{absoluto}.{nombre}") };
                    if let Some(b) = modulos.get(&completo) {
                        let b = b.clone();
                        self.conectar(&id, &b, "usa", &completo, &f, n + 1);
                    }
                }
                let mut partes: Vec<&str> = absoluto.split('.').collect();
                while !partes.is_empty() {
                    if let Some(b) = modulos.get(&partes.join(".")) {
                        let b = b.clone();
                        self.conectar(&id, &b, "usa", &absoluto, &f, n + 1);
                        break;
                    }
                    partes.pop();
                }
            }
        }
        self.notas.push(if raices.len() == 1 { "1 paquete de Python".to_string() } else { format!("{} paquetes de Python", raices.len()) });
    }

    // ---------- Rust ----------
    fn rust(&mut self) {
        let mut crates: BTreeMap<PathBuf, (String, toml::Value, PathBuf)> = BTreeMap::new();
        for f in self.con_nombre(&["Cargo.toml"]) {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            let Ok(v) = texto.parse::<toml::Table>() else { continue };
            let Some(nombre) = v.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str()) else { continue };
            let dir = f.parent().unwrap_or(&self.raiz).to_path_buf();
            crates.insert(dir, (nombre.to_string(), toml::Value::Table(v), f.clone()));
        }
        if crates.is_empty() {
            return;
        }
        let ids: HashMap<PathBuf, String> = crates.iter().map(|(d, (n, _, _))| (d.clone(), format!("rs-{}", slug(n)))).collect();
        let raiz_crate = |d: &Path| -> Option<PathBuf> {
            crates.keys().filter(|k| *k != d && d.starts_with(k)).max_by_key(|k| k.components().count()).cloned()
        };
        for (dir, (nombre, v, f)) in &crates {
            let que = v.get("package").and_then(|p| p.get("description")).and_then(|d| d.as_str()).unwrap_or("Crate de Rust.");
            let padre = raiz_crate(dir).and_then(|p| ids.get(&p).cloned());
            let nivel = if padre.is_some() || crates.len() > 14 && self.rel(dir).matches('/').count() > 0 { 2 } else { 1 };
            let texto = fs::read_to_string(f).unwrap_or_default();
            self.pieza(&ids[dir], nombre, "modulo", "codigo", nivel, padre.as_deref(), que, f, linea_de(&texto, "name"));
        }
        for (dir, (_, v, f)) in &crates {
            let texto = fs::read_to_string(f).unwrap_or_default();
            for seccion in ["dependencies", "build-dependencies"] {
                let Some(deps) = v.get(seccion).and_then(|d| d.as_table()) else { continue };
                for (dep, val) in deps {
                    let Some(ruta) = val.get("path").and_then(|p| p.as_str()) else { continue };
                    let destino = dir.join(ruta);
                    let destino = destino.canonicalize().unwrap_or(destino);
                    if let Some(b) = ids.iter().find(|(d, _)| d.canonicalize().ok().as_ref() == Some(&destino)).map(|(_, b)| b.clone()) {
                        self.conectar(&ids[dir], &b, "usa", dep, f, linea_de(&texto, dep));
                    }
                }
            }
        }
        // Un servidor (Axum, Actix…) de pocos crates: sus módulos como piezas, quién usa a quién (crate::x), y su base
        // de datos y lo que llama fuera, como se hace con Django.
        let mut extra = 0;
        if crates.len() <= 3 {
            for (dir, (_, v, _)) in &crates {
                let deps: HashSet<String> = ["dependencies"].iter().filter_map(|k| v.get(*k).and_then(|d| d.as_table())).flat_map(|t| t.keys().cloned()).collect();
                let tiene = |xs: &[&str]| xs.iter().any(|x| deps.contains(*x));
                let web = tiene(&["axum", "actix-web", "rocket", "warp", "poem", "tide"]) && dir.join("src/main.rs").exists();
                if !web {
                    // Una aplicación o biblioteca de un crate (escritorio, terminal): sus módulos como piezas, si tiene
                    // al menos tres; si no, el crate solo ya lo cuenta todo.
                    let n_mods = fs::read_dir(dir.join("src")).into_iter().flatten().flatten()
                        .filter(|e| { let p = e.path(); let n = p.file_stem().and_then(|x| x.to_str()).unwrap_or("");
                            n != "main" && n != "lib" && n != "bin" && (p.extension().is_some_and(|x| x == "rs") || p.is_dir()) }).count();
                    if n_mods >= 3 && (dir.join("src/main.rs").exists() || dir.join("src/lib.rs").exists()) {
                        let cid = ids[dir].clone();
                        extra += self.modulos_rust(dir, &cid, 2, false, "codigo");
                    }
                    continue;
                }
                let cid = ids[dir].clone();
                // El mismo servidor como servicio de compose ("api" y el crate "trainalong-api"): el crate va dentro.
                let nombre = crates[dir].0.to_lowercase();
                let partes: Vec<&str> = nombre.split(['-', '_']).collect();
                let contenedor = self.piezas.iter().find(|p| p["id"].as_str().is_some_and(|i| i.starts_with("svc-")) && p["tipo"] == "api"
                    && p["nombre"].as_str().is_some_and(|n| partes.contains(&n.to_lowercase().as_str()) || n.eq_ignore_ascii_case(&nombre)))
                    .and_then(|p| p["id"].as_str().map(String::from));
                let mut nivel_mod = 2;
                if let Some(p) = self.piezas.iter_mut().find(|p| p["id"] == cid.as_str()) {
                    p["tipo"] = json!("api");
                    p["capa"] = json!("servidor");
                    if let Some(c) = &contenedor {
                        p["padre"] = json!(c);
                        p["nivel"] = json!(2);
                        nivel_mod = 3;
                    }
                }
                extra += self.modulos_rust(dir, &cid, nivel_mod, tiene(&["sqlx", "diesel", "tokio-postgres", "sea-orm", "postgres", "rusqlite"]), "servidor");
            }
        }
        self.notas.push(format!("{} de Rust{}", if crates.len() == 1 { "1 crate".to_string() } else { format!("{} crates", crates.len()) }, if extra > 0 { format!(" con {extra} módulos") } else { String::new() }));
    }

    /// Los módulos de primer nivel de `src/` de un servidor en Rust, unidos entre sí y con la base de datos, el correo y
    /// lo que llaman fuera. Devuelve cuántos módulos salieron.
    fn modulos_rust(&mut self, dir: &Path, cid: &str, nivel: u8, con_bd: bool, capa: &str) -> usize {
        let src = dir.join("src");
        let mut mods: Vec<(String, PathBuf, Vec<PathBuf>)> = Vec::new(); // (nombre, fichero principal, ficheros)
        for e in fs::read_dir(&src).into_iter().flatten().flatten() {
            let p = e.path();
            let Some(n) = p.file_stem().and_then(|x| x.to_str()).map(String::from) else { continue };
            if p.is_file() && p.extension().is_some_and(|x| x == "rs") && n != "main" && n != "lib" && n != "build" {
                mods.push((n, p.clone(), vec![p]));
            } else if p.is_dir() && n != "bin" {
                let fs_: Vec<PathBuf> = self.ficheros.iter().filter(|f| f.starts_with(&p) && f.extension().is_some_and(|x| x == "rs")).cloned().collect();
                if fs_.is_empty() {
                    continue;
                }
                let principal = [p.join("mod.rs"), src.join(format!("{n}.rs"))].into_iter().find(|x| x.exists()).unwrap_or_else(|| fs_[0].clone());
                mods.push((n, principal, fs_));
            }
        }
        mods.sort_by(|a, b| a.0.cmp(&b.0));
        mods.dedup_by(|a, b| a.0 == b.0);
        let id_de = |n: &str| format!("{cid}.{}", slug(n));
        for (n, principal, _) in &mods {
            let t = fs::read_to_string(principal).unwrap_or_default();
            let que = cabecera(&t).unwrap_or_else(|| "Módulo de Rust.".into());
            self.pieza(&id_de(n), n, "modulo", capa, nivel, Some(cid), &que, principal, 1);
        }
        // Una carpeta de módulos con tres o más ficheros (ui/ con chat.rs, map.rs…): cada fichero, una pieza dentro.
        let mut hijos: Vec<(String, String, PathBuf)> = Vec::new(); // (módulo padre, hijo, fichero)
        for (n, principal, fs_) in &mods {
            let sueltos: Vec<&PathBuf> = fs_.iter().filter(|f| *f != principal && f.parent() == Some(src.join(n).as_path())).collect();
            if sueltos.len() < 3 {
                continue;
            }
            for f in sueltos {
                let h = f.file_stem().and_then(|x| x.to_str()).unwrap_or("").to_string();
                let t = fs::read_to_string(f).unwrap_or_default();
                let que = cabecera(&t).unwrap_or_else(|| "Módulo de Rust.".into());
                self.pieza(&format!("{}.{}", id_de(n), slug(&h)), &h, "modulo", capa, nivel + 1, Some(&id_de(n)), &que, f, 1);
                hijos.push((n.clone(), h, f.clone()));
            }
        }
        let hijo_de = |f: &Path| hijos.iter().find(|x| x.2 == f).map(|x| format!("{}.{}", id_de(&x.0), slug(&x.1)));
        let usa = regex::Regex::new(r"\bcrate::(\w+)").unwrap();
        let bd = if con_bd {
            Some(self.piezas.iter().find(|p| p["tipo"] == "db").and_then(|p| p["id"].as_str().map(String::from))
                .unwrap_or_else(|| self.pieza("db", "Base de datos", "db", "datos", 1, None, "La base de datos del servidor.", &dir.join("Cargo.toml"), 1)))
        } else { None };
        let mut toca_bd = false;
        for (n, _, fs_) in &mods {
            for f in fs_ {
                let Ok(t) = fs::read_to_string(f) else { continue };
                let desde = hijo_de(f).unwrap_or_else(|| id_de(n));
                for c in usa.captures_iter(&t) {
                    if c[1] != *n && mods.iter().any(|m| m.0 == c[1]) {
                        let l = t[..c.get(0).unwrap().start()].matches('\n').count() + 1;
                        self.conectar(&desde, &id_de(&c[1]), "usa", "", f, l);
                    }
                }
                // Entre hermanos de una carpeta: super::chat, crate::ui::chat, o el padre (mod.rs) que usa chat::.
                for (pn, h, _) in hijos.iter().filter(|x| x.0 == *n) {
                    let destino = format!("{}.{}", id_de(pn), slug(h));
                    if destino == desde {
                        continue;
                    }
                    let agujas = [format!("super::{h}::"), format!("super::{h}}}"), format!("crate::{pn}::{h}::"), format!("{h}::")];
                    let principal = desde == id_de(n);
                    if let Some(i) = agujas.iter().take(if principal { 4 } else { 3 }).filter_map(|a| {
                        t.match_indices(a.as_str()).map(|(i, _)| i).find(|&i| i == 0 || !t.as_bytes()[i - 1].is_ascii_alphanumeric() && t.as_bytes()[i - 1] != b'_' && t.as_bytes()[i - 1] != b':')
                            .or_else(|| if a.starts_with("super::") || a.starts_with("crate::") { t.find(a.as_str()) } else { None })
                    }).min() {
                        self.conectar(&desde, &destino, "usa", "", f, t[..i].matches('\n').count() + 1);
                    }
                }
                if let Some(b) = &bd {
                    if let Some(i) = ["sqlx::query", "query!(", "query_as!(", "query_scalar", "diesel::", ".execute(&"].iter().filter_map(|x| t.find(x)).min() {
                        self.conectar(&id_de(n), b, "db.write", "SQL", f, t[..i].matches('\n').count() + 1);
                        toca_bd = true;
                    }
                }
                for (aguja, id, nombre, efecto) in [("lettre::", "correo", "Correo", "mail.send"), ("reqwest::", "http-fuera", "Servicios HTTP de fuera", "net.send"),
                    ("fs::write(", "ficheros", "Ficheros del equipo", "fs.write"), ("File::create(", "ficheros", "Ficheros del equipo", "fs.write")] {
                    if let Some(i) = t.find(aguja) {
                        let (cap, tipo) = if id == "ficheros" { ("datos", "ficheros") } else { ("fuera", "externo") };
                        if !self.ids.contains(id) {
                            self.ids.insert(id.to_string());
                            self.piezas.push(json!({"id": id, "nombre": nombre, "tipo": tipo, "capa": cap, "nivel": 1, "origen": "analisis",
                                "que": if id == "ficheros" { "Lo que el programa guarda en el disco de quien lo usa." } else { "Un servicio de fuera al que llama el programa." }}));
                        }
                        self.conectar(&desde, id, efecto, "", f, t[..i].matches('\n').count() + 1);
                    }
                }
            }
        }
        if let (Some(b), false) = (&bd, toca_bd) {
            self.conectar(cid, b, "db.write", "SQL", &dir.join("Cargo.toml"), 1);
        }
        mods.len()
    }

    // ---------- Dash ----------
    fn dash(&mut self) {
        let ficheros: Vec<PathBuf> = self.ficheros.iter()
            .filter(|f| f.extension().is_some_and(|e| e == "dash" || e == "dashui")).cloned().collect();
        if ficheros.is_empty() {
            return;
        }
        // El límite de una pieza por fichero cuenta el programa, no sus pruebas: FreeMEMLang tiene 927 módulos, 768 de
        // ellos pruebas. Las carpetas de apoyo nunca se abren por fichero.
        let propios = ficheros.iter().filter(|f| !es_secundaria(&self.rel(f))).count();
        let por_fichero = propios <= 300;
        let dir_id = |s: &Proyecto, f: &Path| -> (String, String) {
            let d = s.rel(f.parent().unwrap_or(&s.raiz));
            let d = if d.is_empty() { ".".to_string() } else { d };
            (format!("dash-dir-{}", slug(&d)), d)
        };
        for f in &ficheros {
            let (did, d) = dir_id(self, f);
            let carpeta = f.parent().unwrap_or(&self.raiz).to_path_buf();
            // Pruebas, documentación y herramientas rodean al programa, no son el programa: solo en Avanzado.
            let apoyo = es_secundaria(&d);
            let que = if apoyo { "Carpeta de apoyo en Dash (pruebas, documentación o herramientas)." } else { "Carpeta de módulos en Dash." };
            self.pieza(&did, &d, "modulo", "codigo", if apoyo { 3 } else { 1 }, None, que, &carpeta, 1);
            if por_fichero && !apoyo {
                let nombre = f.file_name().unwrap().to_string_lossy().into_owned();
                let id = format!("dash-{}", slug(&self.rel(f)));
                let nivel = if propios > 40 { 3 } else { 2 };
                let que = fs::read_to_string(f).ok().and_then(|t| cabecera(&t)).unwrap_or_else(|| "Módulo de Dash.".into());
                self.pieza(&id, &nombre, "modulo", "codigo", nivel, Some(&did), &que, f, 1);
            }
        }
        let conocidos: HashSet<PathBuf> = ficheros.iter().filter_map(|f| f.canonicalize().ok()).collect();
        for f in &ficheros {
            let Ok(texto) = fs::read_to_string(f) else { continue };
            for (n, l) in texto.lines().enumerate() {
                let t = l.trim_start();
                let Some(resto) = t.strip_prefix("import \"") else { continue };
                let Some(ruta) = resto.split('"').next() else { continue };
                let Ok(destino) = f.parent().unwrap().join(ruta).canonicalize() else { continue };
                if !conocidos.contains(&destino) {
                    continue;
                }
                let pieza_de = |s: &Proyecto, x: &Path| {
                    let id = format!("dash-{}", slug(&s.rel(x)));
                    if por_fichero && s.ids.contains(&id) { id } else { dir_id(s, x).0 }
                };
                let (a, b) = (pieza_de(self, f), pieza_de(self, &destino));
                self.conectar(&a, &b, "usa", ruta, f, n + 1);
            }
        }
        self.notas.push(format!("{} módulos de Dash", ficheros.len()));
    }

    // ---------- C ----------
    /// Cada carpeta con código C es una pieza; un `#include "x.h"` de otra carpeta, una conexión. Las bibliotecas de
    /// terceros copiadas dentro (zlib, libwebp, brotli…: una carpeta con su LICENSE o COPYING, o un nombre conocido)
    /// son una sola pieza cada una, solo en Avanzado: el programa las usa, no las escribe.
    fn c(&mut self) {
        let es_c = |f: &Path| f.extension().is_some_and(|e| e == "c" || e == "h" || e == "cpp" || e == "cc" || e == "hpp");
        let ficheros: Vec<PathBuf> = self.ficheros.iter().filter(|f| es_c(f)).cloned().collect();
        let fuentes = ficheros.iter().filter(|f| f.extension().is_some_and(|e| e != "h" && e != "hpp")).count();
        if fuentes < 2 {
            return;
        }
        const CONOCIDAS: [&str; 22] = ["zlib", "libwebp", "brotli", "fdlibm", "ryu", "lua", "sqlite", "quickjs", "hubbub", "libpng",
            "libjpeg", "freetype", "stb", "miniz", "zstd", "lz4", "mbedtls", "openssl", "cjson", "expat", "libcss", "duktape"];
        // La carpeta de terceros que contiene un fichero, si la hay: la más alta con licencia propia o nombre conocido.
        let mut tercero: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let mut de_tercero = |s: &Proyecto, dir: &Path| -> Option<PathBuf> {
            let mut d = dir.to_path_buf();
            let mut hallado = None;
            while d.starts_with(&s.raiz) && d != s.raiz {
                let r = tercero.entry(d.clone()).or_insert_with(|| {
                    let n = d.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
                    let lic = fs::read_dir(&d).ok().into_iter().flatten().filter_map(Result::ok).any(|e| {
                        let x = e.file_name().to_string_lossy().to_uppercase();
                        x.starts_with("LICENSE") || x.starts_with("COPYING") || x.starts_with("LICENCE")
                    });
                    (lic || CONOCIDAS.iter().any(|k| n == *k || n.starts_with(&format!("{k}-")))).then(|| d.clone())
                });
                if r.is_some() {
                    hallado = r.clone();
                }
                d = match d.parent() { Some(p) => p.to_path_buf(), None => break };
            }
            hallado
        };
        // Pieza de cada fichero: su biblioteca de terceros o su carpeta.
        let mut pieza_de: HashMap<PathBuf, String> = HashMap::new();
        let mut por_pieza: Vec<(String, String, bool, PathBuf, usize)> = Vec::new(); // id, nombre, de terceros, carpeta, fuentes
        for f in &ficheros {
            let dir = f.parent().unwrap_or(&self.raiz).to_path_buf();
            let (id, nombre, fuera, carpeta) = match de_tercero(self, &dir) {
                Some(t) => (format!("c-{}", slug(&self.rel(&t))), t.file_name().unwrap().to_string_lossy().into_owned(), true, t),
                None => {
                    let r = self.rel(&dir);
                    (format!("c-{}", slug(if r.is_empty() { "raiz" } else { &r })), if r.is_empty() { ".".into() } else { r }, false, dir.clone())
                }
            };
            if !por_pieza.iter().any(|x| x.0 == id) {
                por_pieza.push((id.clone(), nombre, fuera, carpeta, 0));
            }
            if f.extension().is_some_and(|e| e != "h" && e != "hpp") {
                por_pieza.iter_mut().find(|x| x.0 == id).unwrap().4 += 1;
            }
            pieza_de.insert(f.canonicalize().unwrap_or(f.clone()), id);
        }
        // Una carpeta que ya es pieza por su Dash (dashc/runtime, lib) no sale dos veces: su C va en la misma pieza.
        let mut alias: HashMap<String, String> = HashMap::new();
        for (id, _, fuera, carpeta, _) in &por_pieza {
            let r = self.rel(carpeta);
            let did = format!("dash-dir-{}", slug(if r.is_empty() { "." } else { &r }));
            if !fuera && self.ids.contains(&did) {
                alias.insert(id.clone(), did.clone());
                if let Some(p) = self.piezas.iter_mut().find(|p| p["id"] == did.as_str()) {
                    if p["que"].as_str().is_some_and(|q| q.starts_with("Carpeta de módulos en Dash")) {
                        p["que"] = json!("Carpeta de módulos en Dash y en C.");
                    }
                }
            }
        }
        let mut propias = 0;
        for (id, nombre, fuera, carpeta, n) in &por_pieza {
            if alias.contains_key(id) {
                continue;
            }
            // Solo cabeceras, o un fichero suelto en la raíz (un output.c olvidado): cuentan para las conexiones, no son pieza.
            if !fuera && (*n == 0 || (*n == 1 && carpeta == &self.raiz)) {
                continue;
            }
            let que = if *fuera {
                format!("Biblioteca de terceros copiada en el proyecto ({nombre}, {n} ficheros de C).")
            } else {
                // `dashc/src`: el README y el nombre son los de dashc.
                let arriba = if carpeta.file_name().is_some_and(|n| n == "src") && carpeta != &self.raiz { carpeta.parent().unwrap_or(carpeta) } else { carpeta };
                let lee = [carpeta, arriba].iter().find_map(|c| ["README.md", "README", "LEEME.md"].iter().find_map(|r| fs::read_to_string(c.join(r)).ok()));
                let principal = ["main.c", &format!("{}.c", nombre.rsplit('/').next().unwrap_or(""))].iter()
                    .find_map(|m| fs::read_to_string(carpeta.join(m)).ok()).and_then(|t| cabecera(&t));
                principal.or_else(|| lee.and_then(|t| frase_de_readme(&t)))
                    .unwrap_or_else(|| format!("Código en C ({}).", if *n == 1 { "1 fichero".to_string() } else { format!("{n} ficheros") }))
            };
            let nivel = if *fuera || es_secundaria(nombre) { 3 } else { 1 };
            if !*fuera && nivel == 1 {
                propias += 1;
            }
            let visible = match nombre.strip_suffix("/src") { Some(n) if !*fuera => n.to_string(), _ => nombre.clone() };
            // Dentro de la carpeta de C más cercana que la contiene: runtime/anfitrion/amiga va en runtime/anfitrion.
            let padre = por_pieza.iter().filter(|x| x.0 != *id && !x.2 && x.4 > 0 && carpeta.starts_with(&x.3) && x.3 != self.raiz)
                .max_by_key(|x| x.3.components().count()).map(|x| alias.get(&x.0).cloned().unwrap_or_else(|| x.0.clone()));
            let nivel = if padre.is_some() && nivel == 1 { 2 } else { nivel };
            self.pieza(id, &visible, "modulo", "codigo", nivel, padre.as_deref(), &que, carpeta, 1);
        }
        let incluye = regex::Regex::new(r#"(?m)^\s*#\s*include\s+"([^"]+)""#).unwrap();
        for v in pieza_de.values_mut() {
            if let Some(a) = alias.get(v) {
                *v = a.clone();
            }
        }
        for f in &ficheros {
            let Some(a) = pieza_de.get(&f.canonicalize().unwrap_or(f.clone())).cloned() else { continue };
            if !self.ids.contains(&a) {
                continue;
            }
            let Ok(t) = fs::read_to_string(f) else { continue };
            for c in incluye.captures_iter(&t) {
                let Ok(destino) = f.parent().unwrap().join(&c[1]).canonicalize() else { continue };
                if let Some(b) = pieza_de.get(&destino) {
                    if self.ids.contains(b) {
                        let b = b.clone();
                        self.conectar(&a, &b, "usa", &c[1], f, t[..c.get(0).unwrap().start()].matches('\n').count() + 1);
                    }
                }
            }
        }
        let terceros = por_pieza.iter().filter(|x| x.2).count();
        let pl = |n: usize, a: &str, b: &str| if n == 1 { format!("1 {a}") } else { format!("{n} {b}") };
        self.notas.push(format!("{}{}", pl(propias, "carpeta de C", "carpetas de C"),
            if terceros > 0 { format!(" y {}", pl(terceros, "biblioteca de terceros", "bibliotecas de terceros")) } else { String::new() }));
    }

    // ---------- infraestructura ----------
    fn ansible(&mut self) {
        let ficheros: Vec<PathBuf> = self.ficheros.iter().filter(|f| {
            let n = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
            n.starts_with("inventory") && (n.ends_with(".yml") || n.ends_with(".yaml"))
        }).cloned().collect();
        for f in ficheros {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            let Ok(docs) = YamlLoader::load_from_str(&texto) else { continue };
            let Some(doc) = docs.first() else { continue };
            let inv = slug(f.file_stem().unwrap().to_str().unwrap_or("inv"));
            let mut n = 0;
            let Yaml::Hash(raiz) = doc else { continue };
            let mut pila: Vec<(String, Yaml)> = raiz.iter().filter_map(|(k, v)| Some((k.as_str()?.to_string(), v.clone()))).collect();
            while let Some((grupo, nodo)) = pila.pop() {
                if let Yaml::Hash(h) = &nodo["hosts"] {
                    let gid = format!("grp-{inv}-{}", slug(&grupo));
                    self.pieza(&gid, &grupo, "maquina", "infra", 1, None, &format!("Grupo de máquinas del inventario {inv}."), &f, linea_de(&texto, &format!("{grupo}:")));
                    for k in h.keys().filter_map(|k| k.as_str()) {
                        let hid = format!("host-{}", slug(k));
                        let ip = h.get(&Yaml::String(k.into())).and_then(|v| v["ansible_host"].as_str()).unwrap_or("");
                        let que = if ip.is_empty() { "Máquina.".to_string() } else { format!("Máquina en {ip}.") };
                        self.pieza(&hid, k, "maquina", "infra", 2, Some(&gid), &que, &f, linea_de(&texto, &format!("{k}:")));
                        n += 1;
                    }
                }
                if let Yaml::Hash(h) = &nodo["children"] {
                    for (k, v) in h {
                        if let Some(k) = k.as_str() {
                            pila.push((k.to_string(), v.clone()));
                        }
                    }
                }
            }
            if n > 0 {
                self.notas.push(format!("{n} máquinas en {}", self.rel(&f)));
            }
        }
    }

    fn terraform(&mut self) {
        let ficheros: Vec<PathBuf> = self.ficheros.iter().filter(|f| f.extension().is_some_and(|e| e == "tf")).cloned().collect();
        let mut n = 0;
        for f in ficheros {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            for (i, l) in texto.lines().enumerate() {
                let t = l.trim_start();
                let Some(resto) = t.strip_prefix("resource \"") else { continue };
                let partes: Vec<&str> = resto.split('"').collect();
                if partes.len() < 3 {
                    continue;
                }
                let (tipo_tf, nombre) = (partes[0], partes[2]);
                let padre = self.pieza("tf", "Terraform", "maquina", "infra", 1, None, "Recursos declarados con Terraform.", &f, 1);
                let tipo = if ["disk", "volume", "bucket", "storage"].iter().any(|x| tipo_tf.contains(x)) { "ficheros" } else { "maquina" };
                self.pieza(&format!("tf-{}-{}", slug(tipo_tf), slug(nombre)), nombre, tipo, "infra", 2, Some(&padre), &format!("Recurso {tipo_tf}."), &f, i + 1);
                n += 1;
            }
        }
        if n > 0 {
            self.notas.push(format!("{n} recursos de Terraform"));
        }
    }

    fn kubernetes(&mut self) {
        let ficheros: Vec<PathBuf> = self.ficheros.iter().filter(|f| {
            let r = self.rel(f);
            (r.contains("k8s") || r.contains("kubernetes") || r.contains("manifests"))
                && f.extension().is_some_and(|e| e == "yml" || e == "yaml")
        }).cloned().collect();
        // Primero se reúne todo; luego se une: Ingress → Service → carga (por sus etiquetas), y cada carga con los
        // servicios que nombran sus variables (las suyas y las de sus ConfigMap: POSTGRES_HOST=postgis-rw).
        struct Carga { id: String, ns: String, etiquetas: Vec<(String, String)>, entorno: Vec<(String, String)>, mapas: Vec<String>, f: PathBuf, l: usize }
        let mut cargas: Vec<Carga> = Vec::new();
        let mut servicios: Vec<(String, String, Vec<(String, String)>)> = Vec::new();
        let mut mapas: HashMap<(String, String), Vec<(String, String)>> = HashMap::new();
        let mut entradas: Vec<(String, Vec<String>, PathBuf, usize)> = Vec::new();
        let mut propios: HashMap<(String, String), String> = HashMap::new(); // servicio → pieza que lo da sin Service (CloudNativePG)
        let pares = |y: &Yaml| -> Vec<(String, String)> {
            y.as_hash().into_iter().flatten().filter_map(|(k, v)| Some((k.as_str()?.to_string(), match v { Yaml::String(x) => x.clone(), Yaml::Integer(i) => i.to_string(), Yaml::Boolean(b) => b.to_string(), _ => return None }))).collect()
        };
        let mut n = 0;
        for f in ficheros {
            let Ok(texto) = fs::read_to_string(&f) else { continue };
            if texto.contains("{{") {
                continue;
            }
            let Ok(docs) = YamlLoader::load_from_str(&texto) else { continue };
            for d in docs {
                let kind = d["kind"].as_str().unwrap_or("");
                let Some(nombre) = d["metadata"]["name"].as_str() else { continue };
                let ns = d["metadata"]["namespace"].as_str().unwrap_or("default").to_string();
                let l = linea_de(&texto, &format!("name: {nombre}"));
                match kind {
                    "Service" => servicios.push((ns, nombre.to_string(), pares(&d["spec"]["selector"]))),
                    "ConfigMap" => { mapas.insert((ns, nombre.to_string()), pares(&d["data"])); }
                    "Ingress" => {
                        let mut a: Vec<String> = Vec::new();
                        a.extend(d["spec"]["defaultBackend"]["service"]["name"].as_str().map(String::from));
                        for r in d["spec"]["rules"].as_vec().into_iter().flatten() {
                            for p in r["http"]["paths"].as_vec().into_iter().flatten() {
                                a.extend(p["backend"]["service"]["name"].as_str().map(String::from));
                            }
                        }
                        let hosts: Vec<&str> = d["spec"]["rules"].as_vec().into_iter().flatten().filter_map(|r| r["host"].as_str()).collect();
                        let id = self.pieza(&format!("k8s-{}-entrada-{}", slug(&ns), slug(nombre)), &format!("Entrada {nombre}"), "api", "servidor", 1, None,
                            &format!("Ingress de Kubernetes en {ns}: la puerta desde fuera{}.", if hosts.is_empty() { String::new() } else { format!(" ({})", hosts.join(", ")) }), &f, l);
                        a.sort();
                        a.dedup();
                        entradas.push((id, a.into_iter().map(|x| format!("{ns}/{x}")).collect(), f.clone(), l));
                    }
                    "Cluster" if d["apiVersion"].as_str().is_some_and(|v| v.contains("cnpg")) => {
                        // CloudNativePG: un PostgreSQL con sus servicios <nombre>-rw, -ro y -r.
                        let id = self.pieza(&format!("k8s-{}-{}", slug(&ns), slug(nombre)), nombre, "db", "datos", 1, None, &format!("PostgreSQL de CloudNativePG, en {ns}."), &f, l);
                        for suf in ["rw", "ro", "r"] {
                            propios.insert((ns.clone(), format!("{nombre}-{suf}")), id.clone());
                        }
                        n += 1;
                    }
                    "Deployment" | "StatefulSet" | "DaemonSet" | "CronJob" | "Job" => {
                        let plantilla = if kind == "CronJob" { &d["spec"]["jobTemplate"]["spec"]["template"] } else { &d["spec"]["template"] };
                        let conts: Vec<&Yaml> = plantilla["spec"]["containers"].as_vec().into_iter().flatten().collect();
                        let imagenes: String = conts.iter().filter_map(|c| c["image"].as_str()).collect::<Vec<_>>().join(" ");
                        let todo = format!("{} {}", nombre, imagenes).to_lowercase();
                        let tiene = |xs: &[&str]| xs.iter().any(|x| todo.contains(x));
                        let tipo = if matches!(kind, "CronJob" | "Job") || tiene(&["beat", "cron", "scheduler"]) { "planificador" }
                            else if tiene(&["postgres", "postgis", "mysql", "mariadb", "mongo", "timescale", "clickhouse"]) { "db" }
                            else if tiene(&["redis", "valkey", "memcache", "keydb", "dragonfly"]) { "cache" }
                            else if tiene(&["rabbitmq", "kafka", "nats", "mosquitto", "emqx"]) { "cola" }
                            else if tiene(&["minio", "seaweed", "s3", "bucket"]) { "ficheros" }
                            else if tiene(&["worker", "celery", "consumer"]) { "trabajador" }
                            else { "contenedor" };
                        // Por capas, como los contenedores: lo que guarda datos abajo, lo demás en servidor.
                        let capa = if matches!(tipo, "db" | "cache" | "cola" | "ficheros") { "datos" } else { "servidor" };
                        let id = self.pieza(&format!("k8s-{}-{}", slug(&ns), slug(nombre)), nombre, tipo, capa, 1, None, &format!("{kind} de Kubernetes, en {ns}."), &f, l);
                        let mut entorno = Vec::new();
                        let mut refs = Vec::new();
                        for c in &conts {
                            for e in c["env"].as_vec().into_iter().flatten() {
                                if let (Some(k), Some(v)) = (e["name"].as_str(), e["value"].as_str()) {
                                    entorno.push((k.to_string(), v.to_string()));
                                }
                            }
                            for e in c["envFrom"].as_vec().into_iter().flatten() {
                                refs.extend(e["configMapRef"]["name"].as_str().map(String::from));
                            }
                        }
                        cargas.push(Carga { id, ns, etiquetas: pares(&plantilla["metadata"]["labels"]), entorno, mapas: refs, f: f.clone(), l });
                        n += 1;
                    }
                    _ => {}
                }
            }
        }
        // Qué carga atiende cada servicio: la que lleva todas las etiquetas de su selector.
        let mut atiende: HashMap<(String, String), Vec<String>> = HashMap::new();
        for (ns, s, sel) in &servicios {
            if sel.is_empty() {
                continue;
            }
            let v: Vec<String> = cargas.iter().filter(|c| &c.ns == ns && sel.iter().all(|e| c.etiquetas.contains(e))).map(|c| c.id.clone()).collect();
            atiende.insert((ns.clone(), s.clone()), v);
        }
        for (k, id) in &propios {
            atiende.entry(k.clone()).or_default().push(id.clone());
        }
        let mut unidas = 0;
        for (id, destinos, f, l) in &entradas {
            for d in destinos {
                let (ns, s) = d.split_once('/').unwrap_or(("", d));
                for b in atiende.get(&(ns.to_string(), s.to_string())).into_iter().flatten() {
                    let ef = self.efecto_hacia(b);
                    self.conectar(id, b, ef, "HTTP", f, *l);
                    unidas += 1;
                }
            }
        }
        // Un valor nombra a un servicio si es su nombre o lo lleva como máquina: postgis-rw, redis://redis-0.redis:6379,
        // http://django.green-prod.svc:8000.
        let nombra = |v: &str, s: &str| {
            let v = v.to_lowercase();
            v == s || [format!("//{s}:"), format!("//{s}/"), format!("//{s}."), format!("@{s}:"), format!(".{s}:"), format!(".{s}."), format!("{s}.svc")]
                .iter().any(|p| v.contains(p.as_str())) || v.starts_with(&format!("{s}:")) || v.ends_with(&format!("//{s}"))
        };
        for c in &cargas {
            let mut todo = c.entorno.clone();
            for m in &c.mapas {
                todo.extend(mapas.get(&(c.ns.clone(), m.clone())).cloned().unwrap_or_default());
            }
            for ((ns, s), bs) in &atiende {
                if ns != &c.ns {
                    continue;
                }
                let Some((k, _)) = todo.iter().find(|(_, v)| nombra(v, s)) else { continue };
                for b in bs {
                    if b != &c.id {
                        let ef = self.efecto_hacia(b);
                        self.conectar(&c.id, b, ef, k, &c.f, c.l);
                        unidas += 1;
                    }
                }
            }
        }
        // El mismo nombre en dos espacios (celery-worker en el laboratorio y en producción): se les añade el espacio.
        let ns_de = |id: &str| cargas.iter().find(|c| c.id == id).map(|c| c.ns.clone())
            .or_else(|| entradas.iter().find(|e| e.0 == id).and_then(|e| e.1.first()).and_then(|d| d.split_once('/')).map(|x| x.0.to_string()));
        let mut cuenta: HashMap<String, usize> = HashMap::new();
        for p in self.piezas.iter().filter(|p| p["id"].as_str().is_some_and(|i| i.starts_with("k8s-"))) {
            *cuenta.entry(p["nombre"].as_str().unwrap_or("").to_string()).or_default() += 1;
        }
        for p in self.piezas.iter_mut().filter(|p| p["id"].as_str().is_some_and(|i| i.starts_with("k8s-"))) {
            let nombre = p["nombre"].as_str().unwrap_or("").to_string();
            if cuenta.get(&nombre).is_some_and(|n| *n > 1) {
                if let Some(ns) = ns_de(p["id"].as_str().unwrap_or("")) {
                    p["nombre"] = json!(format!("{nombre} ({ns})"));
                }
            }
        }
        if n > 0 {
            self.notas.push(format!("{n} cargas de Kubernetes{}", if unidas > 0 { format!(" con {unidas} conexiones") } else { String::new() }));
        }
    }

    fn carpetas(&mut self) {
        let mut cuenta: BTreeMap<String, usize> = BTreeMap::new();
        for f in &self.ficheros {
            if !f.extension().and_then(|e| e.to_str()).is_some_and(|e| CODIGO.contains(&e)) {
                continue;
            }
            let r = self.rel(f);
            let primera = r.split('/').next().unwrap_or("").to_string();
            if r.contains('/') {
                *cuenta.entry(primera).or_default() += 1;
            }
        }
        for (d, n) in cuenta {
            let raiz = self.raiz.join(&d);
            self.pieza(&format!("dir-{}", slug(&d)), &d, "modulo", "codigo", 1, None, &format!("{n} ficheros de código."), &raiz, 1);
        }
        self.notas.push("sin tecnologías reconocidas: carpetas con código".into());
    }
}

/// Los repositorios hermanos del mismo sistema: junto a `parques-backend`, `parques-frontend` (o -web, -app, -api…).
/// Así se cruzan las llamadas del frontend con las rutas del backend aunque vivan en carpetas distintas.
pub fn hermanos(raiz: &Path) -> Vec<PathBuf> {
    const PAPELES: [&str; 9] = ["frontend", "backend", "web", "api", "server", "app", "ui", "client", "front"];
    let Some(nombre) = raiz.file_name().and_then(|n| n.to_str()) else { return vec![] };
    let Some((tronco, papel)) = nombre.rsplit_once(['-', '_']) else { return vec![] };
    if !PAPELES.contains(&papel.to_lowercase().as_str()) || tronco.is_empty() {
        return vec![];
    }
    let Some(padre) = raiz.parent() else { return vec![] };
    let mut v: Vec<PathBuf> = std::fs::read_dir(padre).into_iter().flatten().flatten().map(|d| d.path())
        .filter(|p| p.is_dir() && p.as_path() != raiz)
        .filter(|p| p.file_name().and_then(|n| n.to_str()).and_then(|n| n.rsplit_once(['-', '_']))
            .is_some_and(|(t, r)| t == tronco && PAPELES.contains(&r.to_lowercase().as_str())))
        .collect();
    v.sort();
    v
}

/// El esqueleto del modelo de la carpeta `raiz`, con el id dado.
pub fn esqueleto(raiz: &Path, id: &str) -> (Value, Proyecto) {
    let raiz = raiz.canonicalize().unwrap_or_else(|_| raiz.to_path_buf());
    // Una carpeta de worktrees (una por tarea) no es un sistema: es trabajo en curso de otros repositorios.
    let ahora = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    if let Some(m) = crate::trabajo::worktrees(&raiz, id, ahora) {
        let p = Proyecto { raiz: raiz.clone(), ficheros: vec![], piezas: vec![], ids: HashSet::new(), conexiones: vec![],
            pares: HashSet::new(), notas: vec![], django: vec![], construye: vec![] };
        return (m, p);
    }
    let ficheros = recorrer(&raiz);
    let mut p = Proyecto { raiz: raiz.clone(), ficheros, piezas: vec![], ids: HashSet::new(), conexiones: vec![],
        pares: HashSet::new(), notas: vec![], django: vec![], construye: vec![] };
    p.compose();
    p.javascript();
    p.flutter();
    p.django();
    p.python();
    p.rust();
    p.dash();
    p.c();
    p.ansible();
    p.terraform();
    p.kubernetes();
    p.anidar_construidos();
    if p.piezas.is_empty() {
        p.carpetas();
    }
    let usadas: HashSet<&str> = p.piezas.iter().filter_map(|x| x["capa"].as_str()).collect();
    let capas: Vec<Value> = CAPAS.iter().filter(|(c, _)| usadas.contains(c)).map(|(c, n)| json!({"id": c, "nombre": n})).collect();
    let nombre = raiz.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| id.to_string());
    let que = format!("Esqueleto sacado automáticamente: {}. Aún no tiene recorridos, datos ni promesas: falta que el agente lo estudie.",
        if p.notas.is_empty() { "nada reconocido".to_string() } else { p.notas.join(", ") });
    let m = json!({
        "version": 0,
        "sistema": {"id": id, "nombre": nombre, "que": que, "esqueleto": true,
                    "fuente": {"ruta": raiz.to_string_lossy(), "repo": nombre}, "ficheros": p.ficheros.len()},
        "capas": capas, "piezas": p.piezas, "conexiones": p.conexiones,
        "datos": [], "promesas": [], "roles": [], "recorridos": [], "cambios": [], "hallazgos": []
    });
    (m, Proyecto { piezas: vec![], conexiones: vec![], ficheros: vec![], ..p })
}

/// Añade a un esqueleto lo que sacó `extraer_django.py` de una carpeta Django, para que `fusionar` lo use.
/// Las rutas del análisis se reescriben para que cuelguen de la raíz del proyecto.
pub fn con_django(modelo: &mut Value, pieza: &str, prefijo: &str, analisis: &mut Value, nombre_analisis: &str) {
    fn reescribir(v: &mut Value, prefijo: &str) {
        match v {
            Value::Object(o) => {
                if let Some(Value::String(r)) = o.get_mut("ruta") {
                    if !prefijo.is_empty() {
                        *r = format!("{prefijo}/{r}");
                    }
                }
                o.values_mut().for_each(|x| reescribir(x, prefijo));
            }
            Value::Array(a) => a.iter_mut().for_each(|x| reescribir(x, prefijo)),
            _ => {}
        }
    }
    reescribir(analisis, prefijo);
    let capa_datos = !modelo["capas"].as_array().unwrap().iter().any(|c| c["id"] == "datos");
    let capa_fuera = !modelo["capas"].as_array().unwrap().iter().any(|c| c["id"] == "fuera");
    let piezas = modelo["piezas"].as_array_mut().unwrap();
    let db = base_de_django(piezas);
    let db = db.unwrap_or_else(|| {
        piezas.push(json!({"id": "db", "nombre": "Base de datos", "tipo": "db", "capa": "datos", "nivel": 1,
            "que": "La base de datos de Django.", "origen": "analisis"}));
        "db".into()
    });
    let mut salidas = serde_json::Map::new();
    let efectos: HashSet<&str> = analisis["salidas"].as_array().map(|a| a.iter().filter_map(|s| s["efecto"].as_str()).collect()).unwrap_or_default();
    for (efecto, id, nombre) in [("mail.send", "correo", "Correo"), ("push.send", "push", "Avisos push"), ("net.send", "http-fuera", "Servicios HTTP de fuera")] {
        if efectos.contains(efecto) {
            if !piezas.iter().any(|p| p["id"] == id) {
                piezas.push(json!({"id": id, "nombre": nombre, "tipo": "externo", "capa": "fuera", "nivel": 1, "origen": "analisis"}));
            }
            salidas.insert(efecto.into(), json!(id));
        }
    }
    let necesita_fuera = !salidas.is_empty();
    let capas = modelo["capas"].as_array_mut().unwrap();
    if capa_datos {
        capas.push(json!({"id": "datos", "nombre": "Datos"}));
    }
    if capa_fuera && necesita_fuera {
        capas.push(json!({"id": "fuera", "nombre": "Fuera"}));
    }
    let orden: Vec<&str> = CAPAS.iter().map(|c| c.0).collect();
    capas.sort_by_key(|c| orden.iter().position(|o| c["id"] == *o).unwrap_or(99));
    let datos = datos_personales(analisis, &db);
    if !datos.is_empty() {
        if let Some(q) = modelo["sistema"]["que"].as_str().map(String::from) {
            modelo["sistema"]["que"] = json!(q.replace("Aún no tiene recorridos, datos ni promesas",
                &format!("Tiene {} datos personales sacados de sus modelos; aún no tiene recorridos ni promesas", datos.len())));
        }
    }
    modelo["datos"] = json!(datos);
    modelo["apps"] = json!({"padre": pieza, "db": db, "salidas": salidas});
    modelo["sistema"]["analisis"] = json!(nombre_analisis);
}

/// Los modelos de Django que guardan datos de personas: por el nombre de sus campos (email, teléfono, contraseña,
/// dirección, ubicación, documento, cuenta…) o porque heredan del usuario de Django (que trae email y contraseña).
/// Cada uno es un dato del mapa, para seguir su vida en Investigar. Si su app manda algo fuera, se dice, sin afirmar
/// que lo lleve: eso queda por comprobar.
pub fn datos_personales(analisis: &Value, db: &str) -> Vec<Value> {
    static R: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(
        r"(?i)^(?:.*_)?(e?mail|correo|phone|tel[eé]fono|telefono|mobile|m[oó]vil|movil|password|contrase[nñ]a|dni|nif|nie|cif|passport|pasaporte|iban|bank_account|cuenta_bancaria|address|direcci[oó]n|direccion|postal_code|codigo_postal|birth_date|birthdate|date_of_birth|fecha_nacimiento|nacimiento|latitude|longitude|lat|lng|lon|location|ubicaci[oó]n|ubicacion|gps|ip_address|ip|first_name|last_name|full_name|nombre_completo|apellidos?|salary|salario|nomina|health|salud|signature|firma|photo|foto|avatar)(?:_.*)?$").unwrap());
    const USUARIO: &[&str] = &["AbstractUser", "AbstractBaseUser", "User"];
    let mut sale: HashMap<String, Vec<String>> = HashMap::new();
    for s in analisis["salidas"].as_array().into_iter().flatten() {
        if let Some(app) = s["app"].as_str() {
            let que = match s["efecto"].as_str().unwrap_or("") { "mail.send" => "manda correo", "push.send" => "manda avisos push", _ => "hace llamadas HTTP a fuera" };
            let l = sale.entry(app.to_string()).or_default();
            if !l.iter().any(|x| x == que) {
                l.push(que.to_string());
            }
        }
    }
    let mut out = Vec::new();
    let mut vistos = HashSet::new();
    for (app, modelos) in analisis["apps"].as_object().into_iter().flatten() {
        for m in modelos.as_array().into_iter().flatten() {
            // Fuera: claves a otras tablas, banderas de sí o no, contadores, fechas (salvo la de nacimiento) y nombres
            // que hablan del campo y no de la persona (email_enabled, center_lat, foto_object_id…).
            let personal = |c: &&Value| {
                let (n, t) = (c["nombre"].as_str().unwrap_or(""), c["tipo"].as_str().unwrap_or(""));
                let nacer = n.contains("birth") || n.contains("nacimiento");
                R.is_match(n) && !t.ends_with("Key") && !t.contains("Boolean") && !t.contains("Integer")
                    && !(t.starts_with("Date") && !nacer)
                    && !["_id", "_enabled", "_allowed", "_claim", "_allowlist", "_count", "_at", "_is_temporary"].iter().any(|x| n.ends_with(x))
                    && !n.starts_with("center_") && !n.starts_with("is_")
            };
            let campos: Vec<&str> = m["campos"].as_array().into_iter().flatten().filter(personal).filter_map(|c| c["nombre"].as_str()).collect();
            let usuario = m["hereda"].as_array().into_iter().flatten().filter_map(|h| h.as_str())
                .any(|h| USUARIO.contains(&h.rsplit('.').next().unwrap_or(h)));
            if campos.is_empty() && !usuario {
                continue;
            }
            let nombre = m["modelo"].as_str().unwrap_or("?");
            let mut id = slug(&format!("{app}-{nombre}"));
            if !vistos.insert(id.clone()) {
                id = format!("{id}-{}", vistos.len());
            }
            let mut que = if campos.is_empty() { String::new() } else { format!("Guarda {}", campos.join(", ")) };
            if usuario {
                que = if que.is_empty() { "Usuario de Django: email y contraseña".into() } else { format!("{que}; es un usuario de Django (email y contraseña)") };
            }
            let mut d = json!({"id": id, "nombre": format!("{nombre} ({app})"), "sensible": true, "que": format!("{que}."),
                "donde": [db], "ven": [], "codigo": m["codigo"].clone(), "origen": "analisis"});
            if let Some(l) = sale.get(app) {
                d["sale_fuera"] = json!(format!("Su app {}: falta comprobar si lo lleva.", l.join(" y ")));
            }
            out.push(d);
        }
    }
    out
}

/// La base de datos de Django: con varios composes (la app y, por ejemplo, ChirpStack con su propia Postgres), la del
/// compose con más contenedores construidos desde el proyecto, que es el que corre el código. Si empatan, la primera.
fn base_de_django(piezas: &[Value]) -> Option<String> {
    let fichero = |p: &Value| p["codigo"][0]["ruta"].as_str().map(String::from);
    let propios = |f: &Option<String>| piezas.iter()
        .filter(|p| p["tipo"] != "db" && fichero(p) == *f && p["que"].as_str().is_some_and(|q| q.starts_with("Contenedor construido desde el proyecto")))
        .count();
    let mut mejor: Option<(&Value, usize)> = None;
    for p in piezas.iter().filter(|p| p["tipo"] == "db") {
        let n = propios(&fichero(p));
        if mejor.is_none_or(|(_, m)| n > m) {
            mejor = Some((p, n));
        }
    }
    mejor.and_then(|(p, _)| p["id"].as_str().map(String::from))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn compose_con_otro_nombre() {
        let dir = std::env::temp_dir().join("pactocode-compose-otro");
        let _ = fs::remove_dir_all(&dir);
        let es = |r: &str, t: &str| { let f = dir.join(r); fs::create_dir_all(f.parent().unwrap()).unwrap(); fs::write(f, t).unwrap(); };
        es("local.yml", "services:\n  web:\n    build: .\n  db:\n    image: postgres:16\n");
        es("mkdocs.yml", "site_name: x\nnav: []\n");
        es("ansible/play.yml", "- hosts: all\n");
        let (m, _) = esqueleto(&dir, "x");
        let ids: Vec<&str> = m["piezas"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        assert!(ids.contains(&"svc-web") && ids.contains(&"svc-db"), "{ids:?}");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn django_usa_la_base_de_su_compose() {
        let c = |id: &str, tipo: &str, f: &str, que: &str| json!({"id": id, "tipo": tipo, "que": que, "codigo": [{"ruta": f, "linea": 1}]});
        let (a, b) = ("docker/chirpstack/compose.yml", "docker/demo/compose.yml");
        let piezas = vec![
            c("cs-db", "db", a, "Contenedor con la imagen postgres:14."), c("cs-sim", "api", a, "Contenedor construido desde el proyecto."),
            c("demo-db", "db", b, "Contenedor con la imagen postgis."), c("api", "api", b, "Contenedor construido desde el proyecto."),
            c("worker", "trabajador", b, "Contenedor construido desde el proyecto.")];
        assert_eq!(base_de_django(&piezas).as_deref(), Some("demo-db"));
        assert_eq!(base_de_django(&piezas[..2]).as_deref(), Some("cs-db"));
        assert_eq!(base_de_django(&[]), None);
    }

    #[test]
    fn pactocode_se_ve_a_si_mismo() {
        let raiz = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (m, _) = esqueleto(&raiz, "pactocode");
        let ids: Vec<&str> = m["piezas"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        assert!(ids.contains(&"rs-pactocode"), "{ids:?}");
        assert!(ids.contains(&"rs-pactocode-nucleo"), "{ids:?}");
        let usa = m["conexiones"].as_array().unwrap().iter().any(|c| c["de"] == "rs-pactocode" && c["a"] == "rs-pactocode-nucleo");
        assert!(usa, "falta la dependencia escritorio → núcleo");
        assert!(crate::validar(&m).is_empty(), "{:?}", crate::validar(&m));
    }

    #[test]
    fn une_kubernetes() {
        let d = std::env::temp_dir().join(format!("pc-k8s-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("kubernetes")).unwrap();
        std::fs::write(d.join("kubernetes/app.yaml"), "kind: ConfigMap\nmetadata: {name: cfg, namespace: p}\ndata:\n  POSTGRES_HOST: \"pg-rw\"\n  REDIS_URL: \"redis://redis-0.redis:6379/0\"\n---\napiVersion: postgresql.cnpg.io/v1\nkind: Cluster\nmetadata: {name: pg, namespace: p}\n---\nkind: StatefulSet\nmetadata: {name: redis, namespace: p}\nspec:\n  template:\n    metadata: {labels: {app: redis}}\n    spec: {containers: [{name: r, image: redis:7}]}\n---\nkind: Service\nmetadata: {name: redis, namespace: p}\nspec: {selector: {app: redis}}\n---\nkind: Deployment\nmetadata: {name: web, namespace: p}\nspec:\n  template:\n    metadata: {labels: {app: web}}\n    spec: {containers: [{name: w, image: x, envFrom: [{configMapRef: {name: cfg}}]}]}\n---\nkind: Service\nmetadata: {name: web, namespace: p}\nspec: {selector: {app: web}}\n---\nkind: Ingress\nmetadata: {name: puerta, namespace: p}\nspec:\n  rules: [{host: a.b, http: {paths: [{path: /, backend: {service: {name: web}}}]}}]\n").unwrap();
        let (m, _) = esqueleto(&d, "k");
        let mut c: Vec<String> = m["conexiones"].as_array().unwrap().iter().map(|c| format!("{}>{}:{}", c["de"].as_str().unwrap(), c["a"].as_str().unwrap(), c["efecto"].as_str().unwrap())).collect();
        c.sort();
        assert_eq!(c, ["k8s-p-entrada-puerta>k8s-p-web:net.call", "k8s-p-web>k8s-p-pg:db.write", "k8s-p-web>k8s-p-redis:cache.write"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn encuentra_el_repositorio_hermano() {
        let d = std::env::temp_dir().join(format!("pc-hermanos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for n in ["tienda-backend", "tienda-frontend", "tienda-docs", "otra-web"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        assert_eq!(hermanos(&d.join("tienda-backend")), [d.join("tienda-frontend")]);
        assert!(hermanos(&d.join("tienda-docs")).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn primera_frase_de_la_cabecera() {
        assert_eq!(cabecera("# Maquetación: del árbol con estilo a una lista de dibujo.\n#\n#   p = maquetar(doc)\n").as_deref(),
            Some("Maquetación: del árbol con estilo a una lista de dibujo."));
        assert_eq!(cabecera("#!/usr/bin/env python3\n# Copyright 2024 X\n\"\"\"Lee los fichajes. Y más cosas.\"\"\"\n").as_deref(),
            Some("Lee los fichajes."));
        assert_eq!(cabecera("//! conexiones TCP con lectura por líneas y por\n//! trozos. Toda la red va aparte.\nuse x;").as_deref(),
            Some("Conexiones TCP con lectura por líneas y por trozos."));
        assert_eq!(cabecera("import \"a.dash\"\nfn f()\n"), None);
        assert_eq!(frase_de_readme("# dashc: prueba\n\n[English](README.en.md)\n\n`dashc` compila un `.dash` a un ejecutable\nsin compilador de C. Lo enlaza.\n").as_deref(),
            Some("Dashc compila un .dash a un ejecutable sin compilador de C."));
        assert_eq!(cabecera("\"\"\"\nDash Language Semantic Analyzer\nPerforms semantic analysis, builds symbol table.\n\"\"\"\n").as_deref(),
            Some("Dash Language Semantic Analyzer: performs semantic analysis, builds symbol table."));
        assert_eq!(cabecera("#include <stdio.h>\n#include \"dashc.h\"\nint main() {}\n"), None);
        assert_eq!(cabecera("/*\n * Copyright (c) 2020\n *\n * Lexer de Dash: de texto a fichas.\n */\n").as_deref(), Some("Lexer de Dash: de texto a fichas."));
        let largo = format!("# {}", "palabra ".repeat(60));
        assert!(cabecera(&largo).unwrap().ends_with('…'));
    }

    #[test]
    fn la_carpeta_que_construye_un_servicio_va_dentro() {
        let d = std::env::temp_dir().join(format!("pc-construye-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let es = |r: &str, t: &str| {
            let f = d.join(r);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        };
        es("infra/docker-compose.yml", "services:\n  web:\n    build:\n      context: ..\n      dockerfile: infra/web.Dockerfile\n    image: tienda-web\n  db:\n    image: postgres:16\n");
        es("infra/web.Dockerfile", "FROM node:22\nWORKDIR /app\nCOPY web/package.json web/package-lock.json ./\n");
        es("web/package.json", r#"{"name": "web", "dependencies": {"next": "15"}}"#);
        es("web/app/page.tsx", "export default function P() { return null }\n");
        es("movil/package.json", r#"{"name": "movil", "dependencies": {"expo": "53", "react-native": "0.80"}}"#);
        let (m, _) = esqueleto(&d, "tienda");
        let p = |id: &str| m["piezas"].as_array().unwrap().iter().find(|x| x["id"] == id).cloned().unwrap_or_else(|| panic!("falta {id}"));
        let web = m["piezas"].as_array().unwrap().iter().find(|x| x["id"] != "svc-infra-web" && x["codigo"][0]["ruta"].as_str().is_some_and(|r| r.starts_with("web/"))).unwrap();
        assert_eq!(web["padre"], "svc-infra-web", "{web}");
        assert!(p("svc-infra-web")["padre"].is_null());
        let movil = m["piezas"].as_array().unwrap().iter().find(|x| x["codigo"][0]["ruta"].as_str().is_some_and(|r| r == "movil" || r.starts_with("movil/"))).unwrap();
        assert!(movil["padre"].is_null(), "{movil}");
        assert!(movil["que"].as_str().unwrap().starts_with("App móvil"), "{movil}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn datos_personales_de_django() {
        let an = json!({"apps": {"users": [
            {"modelo": "User", "hereda": ["AbstractUser"], "campos": [{"nombre": "bio", "tipo": "TextField"}], "codigo": []},
            {"modelo": "Perfil", "hereda": ["models.Model"], "campos": [{"nombre": "phone_number", "tipo": "CharField"}, {"nombre": "user", "tipo": "ForeignKey"}], "codigo": []},
            {"modelo": "Ajuste", "hereda": ["models.Model"], "campos": [{"nombre": "tema", "tipo": "CharField"}], "codigo": []}]},
            "salidas": [{"app": "users", "efecto": "mail.send"}]});
        let d = datos_personales(&an, "db");
        let ids: Vec<&str> = d.iter().filter_map(|x| x["id"].as_str()).collect();
        assert_eq!(ids, ["users-user", "users-perfil"]);
        assert!(d[1]["que"].as_str().unwrap().contains("phone_number"));
        assert!(d[0]["sale_fuera"].as_str().unwrap().contains("correo"));
    }

    #[test]
    fn slug_sencillo() {
        assert_eq!(slug("Visor3d Ciudad/src"), "visor3d-ciudad-src");
    }
}
