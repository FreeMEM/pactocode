//! Un cambio de código (un diff unificado, como el de un pull request) contado en términos del mapa: qué piezas toca y
//! cuánto, qué dependencias nuevas aparecen entre piezas, y qué cambia en lo que se ve desde fuera: tablas nuevas,
//! rutas nuevas, servicios de fuera nuevos, configuración nueva y migraciones. Todo sale de las líneas añadidas o
//! quitadas, sin ejecutar nada: es lo que una persona revisaría si no quiere leer el diff.

use crate::auditar::Mapa;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

struct Fichero {
    ruta: String,
    mas: Vec<(usize, String)>,
    menos: Vec<String>,
    nuevo: bool,
}

/// Pasa una ruta del repo a una ruta de la carpeta del sistema. `pre` es lo que hay que poner delante (el repo es una
/// subcarpeta del sistema, "web/") o, si empieza por "-", lo que hay que quitar (el sistema es una subcarpeta del
/// repo, "-docker/"); los ficheros de fuera de esa subcarpeta no son del sistema y dan `None`.
pub fn a_la_raiz(pre: &str, f: &str) -> Option<String> {
    match pre.strip_prefix('-') {
        Some(sub) => f.strip_prefix(sub).map(str::to_string),
        None => Some(format!("{pre}{f}")),
    }
}

/// Parte un diff unificado en ficheros con sus líneas añadidas (con su número en el fichero nuevo) y quitadas.
fn partir(diff: &str, pre: &str) -> Vec<Fichero> {
    static HUNK: OnceLock<Regex> = OnceLock::new();
    let hunk = HUNK.get_or_init(|| Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)").unwrap());
    let mut v: Vec<Fichero> = Vec::new();
    let mut n = 0usize;
    for l in diff.lines() {
        if let Some(r) = l.strip_prefix("diff --git ") {
            let ruta = r.rsplit_once(" b/").map(|x| x.1).unwrap_or(r).to_string();
            v.push(Fichero { ruta, mas: Vec::new(), menos: Vec::new(), nuevo: false });
        } else if l.starts_with("new file mode") {
            if let Some(f) = v.last_mut() {
                f.nuevo = true;
            }
        } else if let Some(c) = hunk.captures(l) {
            n = c[1].parse().unwrap_or(1);
        } else if l.starts_with("+++") || l.starts_with("---") {
        } else if let Some(t) = l.strip_prefix('+') {
            if let Some(f) = v.last_mut() {
                f.mas.push((n, t.to_string()));
            }
            n += 1;
        } else if let Some(t) = l.strip_prefix('-') {
            if let Some(f) = v.last_mut() {
                f.menos.push(t.to_string());
            }
        } else if !l.starts_with('\\') {
            n += 1;
        }
    }
    v.into_iter().filter_map(|mut f| { f.ruta = a_la_raiz(pre, &f.ruta)?; Some(f) }).collect()
}

fn quita_ext(p: &str) -> &str {
    let nombre = p.rsplit('/').next().unwrap_or(p);
    match nombre.rsplit_once('.') {
        Some((_, e)) if ["py", "js", "jsx", "ts", "tsx", "mjs", "dash", "rs", "vue", "svelte"].contains(&e) => &p[..p.len() - e.len() - 1],
        _ => p,
    }
}

fn normaliza(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for s in p.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            x => out.push(x),
        }
    }
    out.join("/")
}

/// A qué fichero del proyecto apunta un import escrito en `desde` (ruta relativa a `raiz`).
fn resolver(raiz: &Path, desde: &str, destino: &str) -> Option<String> {
    let dir = desde.rsplit_once('/').map(|x| x.0).unwrap_or("");
    let existe = |r: &str| -> Option<String> {
        for ext in ["", ".py", "/__init__.py", ".js", ".jsx", ".ts", ".tsx", "/index.js", "/index.jsx", "/index.ts", ".dash", ".rs", "/mod.rs"] {
            let c = format!("{r}{ext}");
            if !c.is_empty() && raiz.join(&c).exists() {
                return Some(c);
            }
        }
        None
    };
    if destino.starts_with('.') && !destino.starts_with("..") && !destino.contains('/') && destino.len() > 1 {
        // Import relativo de Python: from .models import X (un punto por nivel).
        let puntos = destino.chars().take_while(|c| *c == '.').count();
        let mut base: Vec<&str> = if dir.is_empty() { vec![] } else { dir.split('/').collect() };
        for _ in 1..puntos {
            base.pop();
        }
        let resto = destino[puntos..].replace('.', "/");
        return existe(&normaliza(&format!("{}/{resto}", base.join("/"))));
    }
    if destino.starts_with("./") || destino.starts_with("../") {
        return existe(&normaliza(&format!("{dir}/{destino}")));
    }
    if let Some(r) = destino.strip_prefix("@/") {
        // Alias de Vite o Next: @/ es la carpeta src del paquete más cercano.
        let mut d = dir.to_string();
        loop {
            if let Some(x) = existe(&normaliza(&format!("{d}/src/{r}"))) {
                return Some(x);
            }
            match d.rsplit_once('/') {
                Some((a, _)) => d = a.to_string(),
                None if !d.is_empty() => d.clear(),
                None => return None,
            }
        }
    }
    if destino.contains('/') && destino.ends_with(".dash") {
        return existe(&normaliza(&format!("{dir}/{destino}")));
    }
    // Import absoluto de Python (apps.shifts.models): se busca desde cada carpeta de encima, como hace sys.path.
    if destino.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') && destino.contains('.') || destino.ends_with(".dash") {
        let rel = if destino.ends_with(".dash") { destino.to_string() } else { destino.replace('.', "/") };
        let mut d = dir.to_string();
        loop {
            let c = if d.is_empty() { rel.clone() } else { format!("{d}/{rel}") };
            if let Some(x) = existe(&c) {
                return Some(x);
            }
            match d.rsplit_once('/') {
                Some((a, _)) => d = a.to_string(),
                None if !d.is_empty() => d.clear(),
                None => return None,
            }
        }
    }
    None
}

fn imports(l: &str) -> Option<String> {
    static R: OnceLock<Vec<Regex>> = OnceLock::new();
    let rs = R.get_or_init(|| vec![
        Regex::new(r#"^\s*from\s+([\w.]+)\s+import\b"#).unwrap(),
        Regex::new(r#"^\s*import\s+([\w.]+)\s*$"#).unwrap(),
        Regex::new(r#"^\s*import\b.*?\bfrom\s+["']([^"']+)["']"#).unwrap(),
        Regex::new(r#"^\s*import\s+["']([^"']+)["']"#).unwrap(),
        Regex::new(r#"\brequire\(\s*["']([^"']+)["']\s*\)"#).unwrap(),
        Regex::new(r#"\bimport\(\s*["']([^"']+)["']\s*\)"#).unwrap(),
    ]);
    rs.iter().find_map(|r| r.captures(l).map(|c| quita_ext(&c[1]).to_string() + if c[1].ends_with(".dash") { ".dash" } else { "" }))
}

struct Patrones {
    modelo: Regex,
    ruta: Regex,
    url: Regex,
    env: Regex,
}

fn patrones() -> &'static Patrones {
    static P: OnceLock<Patrones> = OnceLock::new();
    P.get_or_init(|| Patrones {
        modelo: Regex::new(r"^\s*class\s+(\w+)\(\s*(?:models\.Model|[\w.]*Model)\b").unwrap(),
        ruta: Regex::new(r#"(?:\b(?:re_)?path\(\s*r?["']([^"']*)["']|router\.register\(\s*r?["']([^"']+)["']|@\w+\.(?:get|post|put|patch|delete|route)\(\s*["']([^"']+)["']|\.route\(\s*["']([^"']+)["'])"#).unwrap(),
        url: Regex::new(r#"https?://([a-zA-Z0-9.-]+\.[a-zA-Z]{2,})"#).unwrap(),
        env: Regex::new(r#"(?:os\.environ(?:\.get)?[\[(]\s*["']([A-Z][A-Z0-9_]+)["']|getenv\(\s*["']([A-Z][A-Z0-9_]+)["']|process\.env\.([A-Z][A-Z0-9_]+)|import\.meta\.env\.([A-Z][A-Z0-9_]+)|env\(\s*["']([A-Z][A-Z0-9_]+)["']|std::env::var\(\s*"([A-Z][A-Z0-9_]+)")"#).unwrap(),
    })
}

fn primera(c: &regex::Captures) -> Option<String> {
    c.iter().skip(1).flatten().next().map(|m| m.as_str().to_string())
}

const HOSTS_DE_JUGUETE: &[&str] = &["localhost", "example.com", "example.org", "www.w3.org", "schemas.android.com", "json-schema.org", "github.com"];

/// El diff contado en el mapa de `m` (rutas del diff relativas a `raiz`, con el prefijo `pre` si el repo es una
/// subcarpeta del proyecto).
pub fn en_el_mapa(raiz: &Path, m: &Value, diff: &str, pre: &str) -> Value {
    let mapa = Mapa::nuevo(raiz, m);
    let existentes: HashSet<(String, String)> = m["conexiones"].as_array().into_iter().flatten()
        .filter_map(|c| Some((c["de"].as_str()?.to_string(), c["a"].as_str()?.to_string()))).collect();
    let fs = partir(diff, pre);
    // Lo que cada pieza ya usa hoy en el código (lo de antes): se calcula solo para las piezas que el diff toca.
    let mut todos: Option<Vec<String>> = None;
    let mut antes: std::collections::HashMap<String, HashSet<String>> = std::collections::HashMap::new();
    let mut ya_usa = |de: &str, a: &str| -> bool {
        if existentes.contains(&(de.to_string(), a.to_string())) {
            return true;
        }
        if !antes.contains_key(de) {
            let t = todos.get_or_insert_with(|| crate::detectar::recorrer(raiz).iter()
                .filter_map(|f| f.strip_prefix(raiz).ok().map(|r| r.to_string_lossy().replace('\\', "/"))).collect());
            let mut usa = HashSet::new();
            for r in t.iter().filter(|r| mapa.pieza(r).as_deref() == Some(de)) {
                let Ok(texto) = std::fs::read_to_string(raiz.join(r)) else { continue };
                for l in texto.lines() {
                    if let Some(x) = imports(l).and_then(|i| resolver(raiz, r, &i)).and_then(|f| mapa.pieza(&f)) {
                        usa.insert(x);
                    }
                }
            }
            antes.insert(de.to_string(), usa);
        }
        antes[de].contains(a)
    };
    let p = patrones();
    let mut piezas: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut sin_pieza = Vec::new();
    let (mut nuevas, mut quitadas, mut datos, mut rutas, mut fuera, mut config) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut vistas: HashSet<String> = HashSet::new();
    let mut migraciones = 0;
    for f in &fs {
        let Some(de) = mapa.pieza(&f.ruta) else {
            sin_pieza.push(f.ruta.clone());
            continue;
        };
        let e = piezas.entry(de.clone()).or_default();
        e.0 += 1;
        e.1 += f.mas.len();
        e.2 += f.menos.len();
        if f.ruta.contains("/migrations/") && f.nuevo && f.ruta.ends_with(".py") && !f.ruta.ends_with("__init__.py") {
            migraciones += 1;
            continue;
        }
        let nombre = f.ruta.rsplit('/').next().unwrap_or("");
        let es_prueba = f.ruta.contains("/tests/") || f.ruta.contains("/test/") || f.ruta.contains("/androidTest/")
            || nombre.starts_with("test_") || nombre.contains(".test.") || nombre.contains(".spec.") || nombre.contains("Test.");
        // Ficheros generados o de herramientas: sus URLs y nombres no dicen nada del comportamiento.
        let generado = nombre.ends_with(".lock") || nombre.ends_with("-lock.json") || nombre.ends_with("-lock.yaml") || nombre.starts_with("gradlew")
            || [".pro", ".md", ".txt", ".svg", ".po", ".mo", ".map", ".min.js", ".properties", ".gradle", ".xml"].iter().any(|x| nombre.ends_with(x));
        let mut pares_mas: HashSet<String> = HashSet::new();
        for (n, l) in &f.mas {
            if es_prueba {
                continue;
            }
            let codigo = json!({"ruta": f.ruta, "linea": n});
            if let Some(i) = imports(l) {
                if let Some(a) = resolver(raiz, &f.ruta, &i).and_then(|r| mapa.pieza(&r)) {
                    pares_mas.insert(a.clone());
                    if a != de && !vistas.contains(&format!("u {de} {a}")) && !ya_usa(&de, &a) && vistas.insert(format!("u {de} {a}")) {
                        nuevas.push(json!({"de": de, "a": a, "lleva": i, "codigo": codigo}));
                    }
                }
                continue;
            }
            if let Some(c) = p.modelo.captures(l) {
                if vistas.insert(format!("d {}", &c[1])) {
                    datos.push(json!({"nombre": &c[1], "pieza": de, "codigo": codigo}));
                }
            }
            if let Some(r) = p.ruta.captures(l).and_then(|c| primera(&c)) {
                if vistas.insert(format!("r {de} {r}")) {
                    rutas.push(json!({"ruta": r, "pieza": de, "codigo": codigo}));
                }
            }
            let t = l.trim_start();
            let comentario = t.starts_with('#') || t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") || t.starts_with("<!--");
            for c in p.url.captures_iter(l).filter(|_| !comentario && !generado) {
                let h = c[1].to_lowercase();
                if !HOSTS_DE_JUGUETE.iter().any(|x| h == *x || h.ends_with(&format!(".{x}"))) && !h.starts_with("127.") && vistas.insert(format!("h {de} {h}")) {
                    fuera.push(json!({"host": h, "pieza": de, "codigo": codigo}));
                }
            }
            for c in p.env.captures_iter(l) {
                if let Some(v) = primera(&c).filter(|v| !["DEV", "PROD", "MODE", "SSR", "BASE_URL", "NODE_ENV"].contains(&v.as_str())) {
                    if vistas.insert(format!("e {v}")) {
                        config.push(json!({"variable": v, "pieza": de, "codigo": codigo}));
                    }
                }
            }
        }
        for l in f.menos.iter().filter(|_| !es_prueba) {
            if let Some(i) = imports(l) {
                if let Some(a) = resolver(raiz, &f.ruta, &i).and_then(|r| mapa.pieza(&r)) {
                    if a != de && !pares_mas.contains(&a) && vistas.insert(format!("q {de} {a}")) {
                        quitadas.push(json!({"de": de, "a": a, "lleva": i}));
                    }
                }
            }
        }
    }
    json!({
        "ficheros": fs.len(),
        "piezas": piezas.into_iter().map(|(id, (n, mas, menos))| json!({"id": id, "ficheros": n, "mas": mas, "menos": menos})).collect::<Vec<_>>(),
        "sin_pieza": sin_pieza, "nuevas": nuevas, "quitadas": quitadas, "datos": datos, "rutas": rutas,
        "fuera": fuera, "config": config, "migraciones": migraciones,
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn cuenta_un_diff_en_el_mapa() {
        let raiz = std::env::temp_dir().join(format!("pactocode-dif-{}", std::process::id()));
        for f in ["backend/apps/turnos/views.py", "backend/apps/turnos/models.py", "backend/apps/personas/models.py", "front/src/api.js", "front/src/pantalla.jsx"] {
            let p = raiz.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let m = json!({"piezas": [
            {"id": "turnos", "tipo": "modulo", "codigo": [{"ruta": "backend/apps/turnos"}]},
            {"id": "personas", "tipo": "modulo", "codigo": [{"ruta": "backend/apps/personas"}]},
            {"id": "web", "tipo": "pantalla", "codigo": [{"ruta": "front"}]}],
            "conexiones": [{"de": "web", "a": "turnos", "efecto": "net.call"}]});
        let diff = r#"diff --git a/backend/apps/turnos/views.py b/backend/apps/turnos/views.py
--- a/backend/apps/turnos/views.py
+++ b/backend/apps/turnos/views.py
@@ -1,3 +1,6 @@
 import os
-from apps.personas.models import Vieja
+from apps.personas.models import Persona
+from .models import Turno
+URL = "https://api.festivos.es/v1"
+CLAVE = os.environ.get("FESTIVOS_KEY")
 x = 1
diff --git a/backend/apps/turnos/models.py b/backend/apps/turnos/models.py
--- a/backend/apps/turnos/models.py
+++ b/backend/apps/turnos/models.py
@@ -10,2 +10,4 @@
 pass
+class Festivo(models.Model):
+    dia = models.DateField()
diff --git a/backend/apps/turnos/migrations/0002_festivo.py b/backend/apps/turnos/migrations/0002_festivo.py
new file mode 100644
--- /dev/null
+++ b/backend/apps/turnos/migrations/0002_festivo.py
@@ -0,0 +1,1 @@
+x = 1
diff --git a/front/src/pantalla.jsx b/front/src/pantalla.jsx
--- a/front/src/pantalla.jsx
+++ b/front/src/pantalla.jsx
@@ -1,1 +1,2 @@
+import { pedir } from './api'
 export default 1
"#;
        let v = en_el_mapa(&raiz, &m, diff, "");
        std::fs::remove_dir_all(&raiz).ok();
        assert_eq!(v["ficheros"], 4);
        assert_eq!(v["nuevas"].as_array().unwrap().iter().map(|x| (x["de"].as_str().unwrap(), x["a"].as_str().unwrap())).collect::<Vec<_>>(), [("turnos", "personas")]);
        assert_eq!(v["nuevas"][0]["codigo"]["linea"], 2);
        assert_eq!(v["quitadas"].as_array().unwrap().len(), 0);
        assert_eq!(v["datos"][0]["nombre"], "Festivo");
        assert_eq!(v["fuera"][0]["host"], "api.festivos.es");
        assert_eq!(v["config"][0]["variable"], "FESTIVOS_KEY");
        assert_eq!(v["migraciones"], 1);
        assert_eq!(v["piezas"][0]["id"], "turnos");
        assert_eq!(v["piezas"][0]["mas"], 7);
    }
}

#[cfg(test)]
mod prueba_raiz {
    use super::a_la_raiz;

    #[test]
    fn rutas_del_repo_a_la_carpeta() {
        assert_eq!(a_la_raiz("", "a/b.rs").as_deref(), Some("a/b.rs"));
        assert_eq!(a_la_raiz("web/", "src/x.js").as_deref(), Some("web/src/x.js"));
        assert_eq!(a_la_raiz("-docker/", "docker/compose.yml").as_deref(), Some("compose.yml"));
        assert_eq!(a_la_raiz("-docker/", "backend/views.py"), None);
    }
}
