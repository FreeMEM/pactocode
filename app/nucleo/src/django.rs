//! Saca de un proyecto Django la parte del modelo del sistema que se puede obtener sin leer a mano. Es la versión
//! en Rust de `extraer_django.py`, y da lo mismo leyendo el Python línea a línea (sin ejecutarlo):
//! - apps y sus modelos con campos (y si parecen de solo añadir o de borrado lógico),
//! - rutas de la API (path/re_path y routers de DRF) y la vista a la que llevan,
//! - tareas de Celery y órdenes de gestión (management commands),
//! - llamadas que salen fuera: HTTP (requests, httpx, urllib), correo (send_mail, EmailMessage, smtplib), push,
//! - ajustes de infraestructura: base de datos, Redis, caché, broker de Celery, correo.
//!
//! Todo lleva origen "analisis" y su fichero:línea. Lo que no puede saber (qué hace cada paso, qué promete el
//! sistema) queda para la lectura humana o de un agente.

use regex::Regex;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const SALIDAS: &[(&str, &str, &str)] = &[
    ("requests", "net.send", "HTTP"), ("httpx", "net.send", "HTTP"), ("urlopen", "net.send", "HTTP"),
    ("send_mail", "mail.send", "SMTP"), ("send_mass_mail", "mail.send", "SMTP"), ("EmailMessage", "mail.send", "SMTP"),
    ("EmailMultiAlternatives", "mail.send", "SMTP"), ("SMTP", "mail.send", "SMTP"), ("SMTP_SSL", "mail.send", "SMTP"),
    ("webpush", "push.send", "Web Push"), ("messaging", "push.send", "FCM"),
];
const AJUSTES: &[&str] = &["DATABASES", "CACHES", "CELERY_BROKER_URL", "CELERY_RESULT_BACKEND", "EMAIL_BACKEND", "EMAIL_HOST",
    "SESSION_ENGINE", "REDIS_URL", "CHANNEL_LAYERS"];
const FUERA: &[&str] = &["migrations", "tests", ".venv", "node_modules", "__pycache__"];

static CLASE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)class\s+(\w+)\s*(?:\(([^)]*)\))?").unwrap());
static CAMPO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s+(\w+)\s*(?::[^=]+)?=\s*([\w.]+)\s*\(").unwrap());
static METODO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s+(?:async\s+)?def\s+(\w+)").unwrap());
// El primer argumento puede ser varios textos seguidos ("a" "b"), que Python junta en uno.
static RUTA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:^|[^\w.])(?:\w+\.)?(?:path|re_path)\(\s*((?:r?(?:"[^"]*"|'[^']*')\s*)+),"#).unwrap());
static REGISTRO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:^|[^\w])(?:\w+\.)?register\(\s*((?:r?(?:"[^"]*"|'[^']*')\s*)+),"#).unwrap());
static LITERAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]*)"|'([^']*)'"#).unwrap());
static DECORADOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*@(?:[\w.]+\.)?(shared_task|task|periodic_task)\b").unwrap());
static FUNCION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:async\s+)?def\s+(\w+)").unwrap());
static LLAMADA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^\w.])((?:\w+\.)*\w+)\s*\(").unwrap());
static TEXTO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'"#).unwrap());
static AJUSTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\w+)\s*=\s*(.*)$").unwrap());

fn sangria(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// El texto desde `desde` hasta que se cierran los paréntesis/corchetes abiertos, juntando líneas si hace falta.
fn hasta_cerrar(lineas: &[&str], i: usize, desde: &str) -> String {
    let mut out = String::new();
    let mut nivel = 0i32;
    let mut cad: Option<char> = None;
    let mut primera = true;
    for l in lineas.iter().skip(i).take(40) {
        let t = if primera { desde } else { l.trim() };
        primera = false;
        for c in t.chars() {
            match cad {
                Some(q) => { if c == q { cad = None; } }
                None => match c {
                    '"' | '\'' => cad = Some(c),
                    '(' | '[' | '{' => nivel += 1,
                    ')' | ']' | '}' => nivel -= 1,
                    '#' => break,
                    _ => {}
                },
            }
            if nivel < 0 {
                return out.trim().to_string();
            }
            out.push(c);
            if nivel == 0 && c == ',' && cad.is_none() {
                out.pop();
                return out.trim().to_string();
            }
        }
        if nivel == 0 && cad.is_none() {
            break;
        }
        out.push(' ');
    }
    out.trim().to_string()
}

/// Qué líneas son texto de una cadena de triple comilla (docstrings): lo que hay dentro no es código. La línea que
/// abre la cadena cuenta como texto si empieza por ella; la que la cierra, también.
fn dentro_de_cadena(lineas: &[&str]) -> Vec<bool> {
    let mut out = vec![false; lineas.len()];
    let mut abierta: Option<&str> = None;
    for (i, l) in lineas.iter().enumerate() {
        let t = l.trim_start();
        match abierta {
            Some(q) => {
                out[i] = true;
                if t.contains(q) {
                    abierta = None;
                }
            }
            None => {
                for q in ["\"\"\"", "'''"] {
                    if t.matches(q).count() % 2 == 1 {
                        abierta = Some(q);
                        out[i] = t.starts_with(q) || t.starts_with(&format!("r{q}"));
                    } else if t.starts_with(q) {
                        out[i] = true;
                    }
                }
            }
        }
    }
    out
}

/// Como lo escribe Python al reimprimir código: textos entre comillas simples.
fn comillas(s: &str) -> String {
    Regex::new(r#""([^"']*)""#).unwrap().replace_all(s, "'$1'").into_owned()
}

fn corto(s: &str, n: usize) -> String {
    let s = Regex::new(r"\s+").unwrap().replace_all(s, " ").replace("( ", "(").replace(" )", ")").replace("{ ", "{").replace(" }", "}")
        .replace("[ ", "[").replace(" ]", "]");
    let s = Regex::new(r",\s*([)}\]])").unwrap().replace_all(&s, "$1");
    s.chars().take(n).collect()
}

fn ficheros(base: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pila = vec![base.to_path_buf()];
    while let Some(d) = pila.pop() {
        let Ok(it) = fs::read_dir(&d) else { continue };
        for e in it.filter_map(Result::ok) {
            let p = e.path();
            let n = e.file_name().to_string_lossy().into_owned();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if !FUERA.contains(&n.as_str()) && !n.starts_with('.') {
                    pila.push(p);
                }
            } else if n.ends_with(".py") && !n.starts_with("test") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Analiza la carpeta del backend Django (la que tiene manage.py o apps/). Las rutas salen relativas a su padre.
pub fn analizar(base: &Path) -> Value {
    let base = base.canonicalize().unwrap_or(base.to_path_buf());
    let padre = base.parent().unwrap_or(&base).to_path_buf();
    let mut apps: Map<String, Value> = Map::new();
    let (mut rutas, mut tareas, mut salidas, mut ajustes) = (vec![], vec![], vec![], vec![]);
    for f in ficheros(&base) {
        let Ok(texto) = fs::read_to_string(&f) else { continue };
        let partes: Vec<String> = f.strip_prefix(&base).unwrap().components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let r = f.strip_prefix(&padre).unwrap().to_string_lossy().replace('\\', "/");
        let codigo = |l: usize| json!([{"ruta": r, "linea": l}]);
        // La app de Django: la carpeta más cercana con apps.py (dpms/compos, apps/punches…); si no hay, apps/<x>.
        let app = f.ancestors().skip(1).take_while(|d| *d != base).find(|d| d.join("apps.py").is_file())
            .and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned())
            .or_else(|| (partes.len() > 2 && partes[0] == "apps").then(|| partes[1].clone()));
        let nombre = f.file_name().unwrap().to_string_lossy().into_owned();
        let stem = nombre.trim_end_matches(".py").to_string();
        let es_orden = partes.iter().any(|p| p == "management") && partes.iter().any(|p| p == "commands");
        let es_ajustes = partes.iter().any(|p| p == "settings") || nombre == "settings.py";
        let lineas: Vec<&str> = texto.lines().collect();
        let texto_largo = dentro_de_cadena(&lineas);
        for (i, l) in lineas.iter().enumerate() {
            let n = i + 1;
            let t = l.trim_start();
            if texto_largo[i] || t.starts_with('#') {
                continue;
            }
            // Modelos: clases de models.py con campos XField/XKey en su cuerpo.
            if let Some(c) = CLASE.captures(l) {
                let (ind, clase) = (c[1].len(), c[2].to_string());
                // De qué hereda (sin metaclass=… ni otros argumentos con nombre).
                let hereda: Vec<String> = c.get(3).map(|b| b.as_str().split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty() && !x.contains('=')).collect()).unwrap_or_default();
                if nombre == "models.py" || partes.len() > 1 && partes[partes.len() - 2] == "models" {
                    let mut campos = vec![];
                    let mut metodos = vec![];
                    let mut cuerpo: Option<usize> = None;
                    for (j, b) in lineas.iter().enumerate().skip(i + 1) {
                        if texto_largo[j] || b.trim().is_empty() || b.trim_start().starts_with('#') {
                            continue;
                        }
                        let s = sangria(b);
                        if s <= ind {
                            break;
                        }
                        let cu = *cuerpo.get_or_insert(s);
                        if s != cu {
                            continue;
                        }
                        if let Some(m) = CAMPO.captures(b) {
                            let tipo = m[2].rsplit('.').next().unwrap_or("").to_string();
                            if tipo.ends_with("Field") || tipo.ends_with("Key") {
                                campos.push(json!({"nombre": &m[1], "tipo": tipo, "linea": j + 1}));
                            }
                        } else if let Some(m) = METODO.captures(b) {
                            metodos.push(m[1].to_string());
                        }
                    }
                    if !campos.is_empty() {
                        let nombres: Vec<&str> = campos.iter().filter_map(|c| c["nombre"].as_str()).collect();
                        let logico = ["deleted_at", "is_deleted", "deleted", "voided_at", "anulado"].iter().any(|x| nombres.contains(x));
                        let lista = apps.entry(app.clone().unwrap_or(partes[0].clone())).or_insert(json!([]));
                        lista.as_array_mut().unwrap().push(json!({"modelo": clase, "hereda": hereda, "campos": campos, "codigo": codigo(n),
                            "borrado_logico": logico, "bloquea_borrar": metodos.iter().any(|m| m == "delete"),
                            "bloquea_cambiar": metodos.iter().any(|m| m == "save")}));
                    }
                }
                if clase == "Command" && es_orden {
                    tareas.push(json!({"tarea": stem, "tipo": "orden", "codigo": codigo(n)}));
                }
                continue;
            }
            // Tareas de Celery: el decorador y la función que decora (unas líneas más abajo).
            if DECORADOR.is_match(l) {
                if let Some((j, m)) = lineas.iter().enumerate().skip(i + 1).take(30).find_map(|(j, b)| FUNCION.captures(b).map(|m| (j, m))) {
                    tareas.push(json!({"tarea": &m[1], "tipo": "celery", "codigo": codigo(j + 1)}));
                }
                continue;
            }
            if t.starts_with("def ") || t.starts_with("async def ") || t.starts_with("import ") || t.starts_with("from ") || t.starts_with('@') {
                continue;
            }
            // Rutas de la API. La llamada puede repartirse en varias líneas: se juntan y cuenta la que la abre.
            if t.contains("path(") || t.contains("register(") {
                let unido = lineas[i..(i + 10).min(lineas.len())].iter().filter(|x| !x.trim_start().starts_with('#')).map(|x| x.trim()).collect::<Vec<_>>().join(" ");
                let primera = t.trim_end().len();
                for (re, sufijo) in [(&*RUTA, ""), (&*REGISTRO, "/")] {
                    for c in re.captures_iter(&unido) {
                        if c.get(0).unwrap().start() >= primera {
                            break;
                        }
                        let patron: String = LITERAL.captures_iter(&c[1]).map(|x| x.get(1).or(x.get(2)).unwrap().as_str().to_string()).collect();
                        let resto = &unido[c.get(0).unwrap().end()..];
                        let vista = hasta_cerrar(&[resto], 0, resto.trim_start());
                        rutas.push(json!({"ruta": format!("{patron}{sufijo}"), "vista": corto(&comillas(&vista), 80), "codigo": codigo(n)}));
                    }
                }
            }
            // Llamadas que salen fuera (sin mirar dentro de los textos entre comillas).
            let sin_textos = TEXTO.replace_all(l, "''");
            for c in LLAMADA.captures_iter(&sin_textos) {
                let func = &c[1];
                let mut trozos = func.rsplitn(2, '.');
                let q = trozos.next().unwrap_or("");
                let modulo = trozos.next().map(|m| m.rsplit('.').next().unwrap_or(m)).unwrap_or("");
                let directo = !func.contains('.') || func.matches('.').count() == 1;
                let clave = if directo && ["requests", "httpx", "smtplib", "messaging"].contains(&modulo) { modulo } else { q };
                let s = SALIDAS.iter().find(|s| s.0 == clave).or_else(|| SALIDAS.iter().find(|s| s.0 == q));
                if let Some((_, efecto, proto)) = s {
                    salidas.push(json!({"llamada": corto(func, 60), "efecto": efecto, "protocolo": proto, "app": app, "codigo": codigo(n)}));
                }
            }
            // Ajustes de infraestructura.
            if es_ajustes {
                if let Some(c) = AJUSTE.captures(l) {
                    if AJUSTES.contains(&&c[1]) {
                        let valor = hasta_cerrar(&lineas, i, c[2].trim());
                        ajustes.push(json!({"ajuste": &c[1], "valor": corto(&comillas(&valor), 120), "codigo": codigo(n)}));
                    }
                }
            }
        }
    }
    json!({"apps": apps, "rutas": rutas, "tareas": tareas, "salidas": salidas, "ajustes": ajustes, "origen": "analisis",
        "sistema": {"repo": padre.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()}})
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_un_django_pequeno() {
        let d = std::env::temp_dir().join(format!("pc-django-{}", std::process::id()));
        let b = d.join("backend");
        fs::create_dir_all(b.join("apps/fichajes/management/commands")).unwrap();
        fs::create_dir_all(b.join("config/settings")).unwrap();
        fs::write(b.join("apps/fichajes/models.py"), "from django.db import models\n\n\nclass Fichaje(models.Model):\n    \"\"\"Un fichaje.\n    nombre = models.CharField()\n    \"\"\"\n    persona = models.ForeignKey(\n        'Persona', on_delete=models.PROTECT)\n    deleted_at = models.DateTimeField(null=True)\n\n    class Meta:\n        ordering = ['-id']\n\n    def delete(self, *a):\n        raise ValueError\n").unwrap();
        fs::write(b.join("apps/fichajes/urls.py"), "from django.urls import path\nurlpatterns = [\n    path('fichar/', views.Fichar.as_view(), name='fichar'),\n]\nrouter.register(r'fichajes', FichajeViewSet)\n").unwrap();
        fs::write(b.join("apps/fichajes/tasks.py"), "import requests\n\n@shared_task(bind=True)\ndef avisar(self):\n    requests.post(URL, json={})\n    send_mail('a', 'b', 'c', ['d'])\n").unwrap();
        fs::write(b.join("apps/fichajes/management/commands/limpiar.py"), "class Command(BaseCommand):\n    pass\n").unwrap();
        fs::write(b.join("config/settings/base.py"), "CACHES = {\n    'default': {'BACKEND': 'redis'},\n}\nDEBUG = False\n").unwrap();
        let a = analizar(&b);
        // Lo mismo que la versión de referencia en Python, si hay python3.
        let guion = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extraer_django.py");
        if let Ok(o) = std::process::Command::new("python3").arg("-I").arg(&guion).arg(&b).output() {
            if o.status.success() {
                let py: Value = serde_json::from_slice(&o.stdout).unwrap();
                // Python recorre el árbol por niveles: el orden cambia, lo que sale no.
                let orden = |v: &Value| { let mut l: Vec<String> = v.as_array().map(|x| x.iter().map(|y| y.to_string()).collect()).unwrap_or_default(); l.sort(); l };
                assert_eq!(a["apps"], py["apps"], "apps distinto de extraer_django.py");
                for k in ["rutas", "tareas", "salidas", "ajustes"] {
                    assert_eq!(orden(&a[k]), orden(&py[k]), "{k} distinto de extraer_django.py");
                }
            }
        }
        fs::remove_dir_all(&d).ok();
        let m = &a["apps"]["fichajes"][0];
        assert_eq!(m["modelo"], "Fichaje");
        assert_eq!(m["campos"].as_array().unwrap().len(), 2, "{m}");
        assert_eq!(m["borrado_logico"], true);
        assert_eq!(m["bloquea_borrar"], true);
        assert_eq!(a["rutas"][0]["ruta"], "fichar/");
        assert_eq!(a["rutas"][0]["vista"], "views.Fichar.as_view()");
        assert_eq!(a["rutas"][1]["ruta"], "fichajes/");
        let t: Vec<&str> = a["tareas"].as_array().unwrap().iter().filter_map(|t| t["tarea"].as_str()).collect();
        assert!(t.contains(&"avisar") && t.contains(&"limpiar"), "{t:?}");
        let s: Vec<&str> = a["salidas"].as_array().unwrap().iter().filter_map(|t| t["efecto"].as_str()).collect();
        assert_eq!(s, ["net.send", "mail.send"]);
        assert_eq!(a["ajustes"][0]["ajuste"], "CACHES");
        assert_eq!(a["ajustes"].as_array().unwrap().len(), 1);
    }
}
