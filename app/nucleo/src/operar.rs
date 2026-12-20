//! Lo que hace falta para operar un sistema en marcha, sacado de sus ficheros: tareas programadas (temporizadores de
//! systemd) y alertas (reglas de Grafana y de Prometheus). Cada una se une a las piezas que nombra.
//!
//! Salen con `auto: true` para poder regenerarlas sin pisar lo que haya escrito una persona o Claude.

use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

fn rel(raiz: &Path, p: &Path) -> String {
    p.strip_prefix(raiz).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn linea_de(texto: &str, aguja: &str) -> usize {
    texto.find(aguja).map_or(1, |i| texto[..i].matches('\n').count() + 1)
}

/// Las claves de una sección de un fichero de systemd.
fn unidad(texto: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for l in texto.lines() {
        let l = l.trim();
        if l.starts_with('#') || l.starts_with(';') || l.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            m.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
        }
    }
    m
}

/// "*-*-* 03:00:00" -> "cada día a las 03:00"; "10min" -> "cada 10 min".
pub fn cuando(t: &HashMap<String, String>) -> String {
    if let Some(c) = t.get("OnCalendar") {
        let c = c.trim();
        let hora = Regex::new(r"(\d{1,2}):(\d{2})(?::\d{2})?$").unwrap();
        let hm = hora.captures(c).map(|x| format!("{:0>2}:{}", &x[1], &x[2]));
        let semana = Regex::new(r"^(?i)(mon|tue|wed|thu|fri|sat|sun)\w*(?:,\w+)*\s+\*-\*-\*\s").unwrap();
        let cada_n = Regex::new(r"^\*-\*-\* (\d{1,2})/(\d{1,2}):(\d{2})").unwrap();
        if let Some(x) = cada_n.captures(c) {
            return format!("cada {} horas desde las {:0>2}:{}", &x[2], &x[1], &x[3]);
        }
        if let Some(h) = hm.as_ref().filter(|_| semana.is_match(c) && !c.contains("..")) {
            return format!("cada {} a las {}", dia(c), h);
        }
        return match c {
            "daily" => "cada día".into(),
            "weekly" => "cada semana".into(),
            "monthly" => "cada mes".into(),
            "hourly" => "cada hora".into(),
            _ if c.starts_with("*-*-* ") && hm.is_some() && !c.contains('/') => format!("cada día a las {}", hm.unwrap()),
            _ if Regex::new(r"^\*-\*-(\d{1,2}) ").unwrap().is_match(c) && hm.is_some() =>
                format!("el día {} de cada mes a las {}", Regex::new(r"^\*-\*-(\d{1,2})").unwrap().captures(c).unwrap()[1].trim_start_matches('0'), hm.unwrap()),
            _ if (c.contains("-1..7") || c.contains("-01..07")) && hm.is_some() => format!("primer {} de mes a las {}", dia(c), hm.unwrap()),
            _ if c.starts_with("*:") || c.contains("*:0/") => format!("cada hora o menos ({c})"),
            _ => c.to_string(),
        };
    }
    if let Some(v) = t.get("OnUnitActiveSec").or(t.get("OnUnitInactiveSec")) {
        return format!("cada {}", v.replace("min", " min").replace('h', " h").replace('s', " s").trim());
    }
    t.get("OnBootSec").map(|v| format!("al arrancar (+{v})")).unwrap_or_default()
}

fn dia(c: &str) -> &'static str {
    let c = c.to_lowercase();
    [("mon", "lunes"), ("tue", "martes"), ("wed", "miércoles"), ("thu", "jueves"), ("fri", "viernes"), ("sat", "sábado"), ("sun", "domingo")]
        .iter().find(|(k, _)| c.starts_with(k)).map_or("día", |x| x.1)
}

/// A qué piezas se refiere un texto: por id, por nombre o por número de contenedor (CT104, vmid="104").
pub struct Nombres {
    piezas: Vec<(String, Regex)>,
    ct: Regex,
    ids: Vec<String>,
    /// Cada pieza con las palabras de sus nombres ("prod-celery" da "prod" y "celery").
    partes: Vec<(String, Vec<String>)>,
}

impl Nombres {
    pub fn nuevo(m: &Value) -> Self {
        let mut piezas = Vec::new();
        let mut ids = Vec::new();
        let mut partes = Vec::new();
        for p in m["piezas"].as_array().into_iter().flatten() {
            let id = p["id"].as_str().unwrap_or("").to_string();
            ids.push(id.clone());
            let mut nombres = Vec::new();
            if id.contains(|c: char| c.is_ascii_digit() || c == '-' || c == '_') {
                nombres.push(id.clone());
            }
            if let Some(n) = p["nombre"].as_str() {
                nombres.push(n.to_string());
            }
            for a in p["alias"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                nombres.push(a.to_string());
            }
            let ws: Vec<String> = nombres.iter().flat_map(|n| n.to_lowercase().split(['-', '_', ' ']).map(str::to_string).collect::<Vec<_>>()).collect();
            partes.push((id.clone(), ws));
            let alt: Vec<String> = nombres.iter().filter(|n| n.chars().count() >= 4).map(|n| regex::escape(&n.to_lowercase())).collect();
            if alt.is_empty() {
                continue;
            }
            if let Ok(r) = Regex::new(&format!(r"(?:^|[^a-z0-9-])(?:{})(?:$|[^a-z0-9-])", alt.join("|"))) {
                piezas.push((id, r));
            }
        }
        // CT104, vmid="104", y listas de etiquetas como ct=~"116|117" o vmid=~"104|121".
        Nombres { piezas, ct: Regex::new(r#"(?i)\bct[ _-]?(\d{3})\b|(?:vmid|ct)\s*=~?\s*\\?"(\d{3}(?:\|\d{3})*)"#).unwrap(), ids, partes }
    }

    /// Las piezas con una palabra así en el nombre: "celery" da dev-celery y prod-celery.
    pub fn con_palabra(&self, w: &str) -> Vec<String> {
        self.partes.iter().filter(|(_, ws)| ws.iter().any(|x| x == w)).map(|(id, _)| id.clone()).collect()
    }

    pub fn en(&self, texto: &str) -> Vec<String> {
        let t = texto.to_lowercase();
        let mut v: Vec<String> = self.piezas.iter().filter(|(_, r)| r.is_match(&t)).map(|(id, _)| id.clone()).collect();
        for c in self.ct.captures_iter(texto) {
            for n in c.get(1).or(c.get(2)).unwrap().as_str().split('|') {
                let id = format!("ct{n}");
                if self.ids.contains(&id) && !v.contains(&id) {
                    v.push(id);
                }
            }
        }
        v
    }
}

pub fn tareas(raiz: &Path, ficheros: &[PathBuf], nombres: &Nombres, pieza_de: &dyn Fn(&str) -> Option<String>) -> Vec<Value> {
    let mut out = Vec::new();
    for f in ficheros.iter().filter(|f| f.extension().is_some_and(|e| e == "timer")) {
        let Ok(t) = fs::read_to_string(f) else { continue };
        let r = rel(raiz, f);
        let tm = unidad(&t);
        let base = f.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        let servicio = tm.get("Unit").cloned().unwrap_or(format!("{base}.service"));
        let sv_path = f.with_file_name(&servicio);
        let sv = fs::read_to_string(&sv_path).map(|x| unidad(&x)).unwrap_or_default();
        let que = sv.get("Description").or(tm.get("Description")).cloned().unwrap_or_default();
        let exec = sv.get("ExecStart").cloned().unwrap_or_default();
        let mut codigo = vec![json!({"ruta": r, "linea": linea_de(&t, "[Timer]")})];
        if sv_path.exists() {
            codigo.push(json!({"ruta": rel(raiz, &sv_path), "linea": linea_de(&fs::read_to_string(&sv_path).unwrap_or_default(), "ExecStart")}));
        }
        let mut x = json!({"id": base, "nombre": base.replace(['-', '_'], " "), "cuando": cuando(&tm), "que": que,
            "auto": true, "origen": "analisis", "codigo": codigo});
        if !exec.is_empty() {
            x["hace"] = json!(exec);
        }
        if let Some(p) = pieza_de(&r).or_else(|| nombres.en(&r).into_iter().next()) {
            x["pieza"] = json!(p);
        }
        let ps = nombres.en(&format!("{que} {exec} {base}"));
        if !ps.is_empty() {
            x["piezas"] = json!(ps);
        }
        out.push(x);
    }
    // Dos temporizadores con el mismo nombre en carpetas distintas (uno por máquina) son dos tareas: se distinguen
    // por su pieza o, si no la tienen, por su carpeta.
    let mut cuenta: HashMap<String, usize> = HashMap::new();
    for x in &out {
        *cuenta.entry(x["id"].as_str().unwrap_or("").to_string()).or_default() += 1;
    }
    for x in out.iter_mut() {
        let id = x["id"].as_str().unwrap_or("").to_string();
        if cuenta[&id] > 1 {
            let carpeta = x["codigo"][0]["ruta"].as_str().and_then(|r| Path::new(r).parent()?.file_name()?.to_str().map(String::from)).unwrap_or_default();
            let marca = x["pieza"].as_str().map(String::from).unwrap_or(carpeta);
            x["id"] = json!(format!("{id}-{}", crate::detectar::slug(&marca)));
        }
    }
    out
}

fn y<'a>(v: &'a Yaml, k: &str) -> &'a Yaml {
    &v[k]
}

fn ys(v: &Yaml, k: &str) -> String {
    match &v[k] {
        Yaml::String(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        _ => String::new(),
    }
}

fn gravedad(s: &str) -> &'static str {
    match s.to_lowercase().as_str() {
        "critical" | "critica" | "crítica" | "page" | "high" => "critica",
        "warning" | "aviso" | "medium" => "aviso",
        _ => "info",
    }
}

/// Si una regla avisa de cada máquina o contenedor por separado: su texto dice cuál con una etiqueta
/// ({{ $labels.instance }}, ct, id...) o su expresión recorre todos (lxc/, métricas por contenedor).
fn por_maquina(t: &str) -> bool {
    static R: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(
        r#"\$labels\.(?:instance|ct|ctname|id|name|nombre|sistema|mountpoint|host)\b|lxc/|\bpve_|node_pressure_ct|_ct_"#).unwrap());
    R.is_match(t)
}

/// Nombres de métrica de una expresión (los que llevan guion bajo y no son funciones de PromQL o LogQL).
fn metricas(expr: &str) -> Vec<String> {
    static R: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| Regex::new(r"\b[a-z][a-z0-9]*(?:_[a-z0-9]+)+\b").unwrap());
    const FUERA: &[&str] = &["count_over_time", "rate_over_time", "sum_over_time", "avg_over_time", "max_over_time", "min_over_time",
        "histogram_quantile", "clamp_min", "clamp_max", "label_replace", "absent_over_time", "bytes_over_time", "quantile_over_time"];
    let mut v: Vec<String> = Vec::new();
    // Lo que va entre comillas son valores de etiqueta, no métricas.
    let sin = Regex::new(r#""[^"]*""#).unwrap().replace_all(expr, "\"\"");
    for m in R.find_iter(&sin) {
        let n = m.as_str();
        if !FUERA.contains(&n) && n.len() > 6 && !v.iter().any(|x| x == n) {
            v.push(n.to_string());
        }
    }
    v
}

/// Quién produce cada métrica: el primer programa de la carpeta (script, Python, Rust...) que escribe su nombre.
/// Así una alerta que no nombra a nadie se une a la máquina donde corre lo que la mide.
fn productores(raiz: &Path, ficheros: &[PathBuf], buscadas: &HashSet<String>) -> HashMap<String, (String, usize)> {
    let mut out = HashMap::new();
    if buscadas.is_empty() {
        return out;
    }
    for f in ficheros {
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        let nombre = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !matches!(ext, "sh" | "py" | "rs" | "go" | "js" | "ts" | "pl" | "rb") || nombre.starts_with("test_") || nombre.starts_with("build_") {
            continue;
        }
        let r = rel(raiz, f);
        if r.contains("/tests/") || r.contains("/test/") {
            continue;
        }
        let Ok(t) = fs::read_to_string(f) else { continue };
        for b in buscadas {
            if !out.contains_key(b) && t.contains(b.as_str()) {
                out.insert(b.clone(), (r.clone(), linea_de(&t, b)));
            }
        }
    }
    out
}

/// Qué piezas publica cada job de Prometheus, por entorno: de `scrape_configs` (job_name y las etiquetas ct, instance
/// y env de cada destino). Así `job="django", env="prod"` se lee como "la aplicación de producción, CT101".
fn jobs(ficheros: &[PathBuf], nombres: &Nombres) -> HashMap<String, Vec<(String, String)>> {
    let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for f in ficheros.iter().filter(|f| f.extension().is_some_and(|e| e == "yml" || e == "yaml")) {
        let Ok(t) = fs::read_to_string(f) else { continue };
        if !t.contains("scrape_configs") || !t.contains("static_configs") {
            continue;
        }
        let Ok(docs) = YamlLoader::load_from_str(&t) else { continue };
        for d in &docs {
            for sc in y(d, "scrape_configs").as_vec().into_iter().flatten() {
                let job = ys(sc, "job_name");
                for st in y(sc, "static_configs").as_vec().into_iter().flatten() {
                    let et = y(st, "labels");
                    let (ct, inst, env) = (ys(et, "ct"), ys(et, "instance"), ys(et, "env"));
                    let p = (!ct.is_empty()).then(|| nombres.en(&format!("ct{ct}"))).unwrap_or_default().into_iter().next()
                        .or_else(|| (!inst.is_empty()).then(|| nombres.en(&inst)).unwrap_or_default().into_iter().next());
                    if let Some(p) = p {
                        let v = out.entry(job.clone()).or_default();
                        if !v.contains(&(env.clone(), p.clone())) {
                            v.push((env, p));
                        }
                    }
                }
            }
        }
    }
    out
}

/// Valor de una etiqueta fija en una expresión: `job="django"` → django.
/// El servicio de systemd por el que filtra una consulta de registros: unit=~"celery-.*" da "celery".
fn servicio(expr: &str) -> Option<String> {
    let c = Regex::new(r#"\bunit\s*=~?\s*"([a-zA-Z0-9]+)"#).ok()?.captures(expr)?;
    Some(c[1].to_lowercase())
}

fn etiqueta(expr: &str, k: &str) -> Option<String> {
    Regex::new(&format!(r#"\b{k}\s*=\s*"([^"]+)""#)).ok()?.captures(expr).map(|c| c[1].to_string())
}

pub fn alertas(raiz: &Path, ficheros: &[PathBuf], nombres: &Nombres, pieza_de: &dyn Fn(&str) -> Option<String>, tareas: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for f in ficheros.iter().filter(|f| f.extension().is_some_and(|e| e == "yml" || e == "yaml")) {
        let Ok(t) = fs::read_to_string(f) else { continue };
        if !(t.contains("groups:") && (t.contains("alert:") || t.contains("title:"))) {
            continue;
        }
        let Ok(docs) = YamlLoader::load_from_str(&t) else { continue };
        let r = rel(raiz, f);
        for d in &docs {
            for g in y(d, "groups").as_vec().into_iter().flatten() {
                let grupo = ys(g, "name");
                for regla in y(g, "rules").as_vec().into_iter().flatten() {
                    // Grafana: title/uid/data[].model.expr. Prometheus: alert/expr.
                    let nombre = if !ys(regla, "title").is_empty() { ys(regla, "title") } else { ys(regla, "alert") };
                    if nombre.is_empty() {
                        continue;
                    }
                    let uid = ys(regla, "uid");
                    let mut expr = ys(regla, "expr");
                    for dd in y(regla, "data").as_vec().into_iter().flatten() {
                        let e = ys(&dd["model"], "expr");
                        if !e.is_empty() {
                            expr = e;
                        }
                    }
                    let et = y(regla, "labels");
                    let an = y(regla, "annotations");
                    let resumen = ys(an, "summary");
                    let desc = ys(an, "description");
                    let aguja = if uid.is_empty() { nombre.clone() } else { uid.clone() };
                    let mut x = Map::new();
                    x.insert("id".into(), json!(if uid.is_empty() { crate::detectar::slug(&nombre) } else { uid.clone() }));
                    x.insert("nombre".into(), json!(nombre));
                    x.insert("gravedad".into(), json!(gravedad(&ys(et, "severity"))));
                    let area = ys(et, "area");
                    x.insert("area".into(), json!(if area.is_empty() { grupo.clone() } else { area }));
                    x.insert("que".into(), json!(if resumen.is_empty() { desc.chars().take(240).collect::<String>() } else { resumen.clone() }));
                    if !desc.is_empty() {
                        x.insert("accion".into(), json!(desc.chars().take(600).collect::<String>()));
                    }
                    if !expr.is_empty() {
                        x.insert("expr".into(), json!(expr.chars().take(300).collect::<String>()));
                    }
                    let espera = ys(regla, "for");
                    if !espera.is_empty() {
                        x.insert("espera".into(), json!(espera));
                    }
                    let ps = nombres.en(&format!("{nombre} {resumen} {desc} {expr}"));
                    // Registros filtrados por un servicio que da nombre a máquinas (unit=~"celery-.*"): solo esas.
                    let por_servicio = servicio(&expr).filter(|_| expr.contains("systemd-journal")).map(|u| (nombres.con_palabra(&u), u));
                    if !ps.is_empty() {
                        x.insert("piezas".into(), json!(ps));
                    } else if let Some((ps, u)) = por_servicio.filter(|(ps, _)| !ps.is_empty()) {
                        x.insert("piezas".into(), json!(ps));
                        x.insert("servicio".into(), json!(u));
                    } else if por_maquina(&format!("{nombre} {resumen} {desc} {expr}")) {
                        // No nombra a nadie porque vigila a cada máquina o contenedor por separado.
                        x.insert("alcance".into(), json!("todas"));
                    }
                    x.insert("auto".into(), json!(true));
                    x.insert("origen".into(), json!("analisis"));
                    x.insert("codigo".into(), json!([{"ruta": r, "linea": linea_de(&t, &aguja)}]));
                    out.push(Value::Object(x));
                }
            }
        }
    }
    // Las que no nombran a nadie: a la máquina donde corre el programa que produce su métrica, y a su tarea.
    let huerfana = |x: &Value| x.get("piezas").is_none() && x.get("alcance").is_none();
    let buscadas: HashSet<String> = out.iter().filter(|x| huerfana(x)).flat_map(|x| metricas(x["expr"].as_str().unwrap_or(""))).collect();
    let prod = productores(raiz, ficheros, &buscadas);
    let js = jobs(ficheros, nombres);
    for x in out.iter_mut().filter(|x| huerfana(x)) {
        let expr = x["expr"].as_str().unwrap_or("").to_string();
        let ms = metricas(&expr);
        let Some((r, l)) = ms.iter().find_map(|m| prod.get(m)) else {
            // Sin programa que la produzca aquí: por el job de Prometheus (dicho o por el prefijo de la métrica) y su entorno.
            let job = etiqueta(&expr, "job").or_else(|| ms.iter().find_map(|m| js.keys().find(|j| m.starts_with(&format!("{j}_"))).cloned()));
            if job.as_deref() == Some("systemd-journal") {
                // Los registros del sistema llegan de todas las máquinas; si filtra por un servicio (unit=~"celery-.*")
                // que da nombre a máquinas concretas, solo esas.
                let ps = servicio(&expr).map(|u| nombres.con_palabra(&u)).unwrap_or_default();
                if ps.is_empty() {
                    x["alcance"] = json!("todas");
                } else {
                    x["piezas"] = json!(ps);
                    x["servicio"] = json!(servicio(&expr));
                }
                continue;
            }
            let env = etiqueta(&expr, "env");
            let ps: Vec<String> = job.as_ref().and_then(|j| js.get(j)).into_iter().flatten()
                .filter(|(e, _)| env.as_ref().is_none_or(|v| v == e)).map(|(_, p)| p.clone()).collect();
            if !ps.is_empty() {
                x["piezas"] = json!(ps);
                x["job"] = json!(job);
            }
            continue;
        };
        let base = Path::new(r).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let tarea = tareas.iter().find(|t| t["hace"].as_str().is_some_and(|h| h.ends_with(&format!("/{base}")) || h.contains(&format!("/{base} "))));
        let mut ps: Vec<String> = pieza_de(r).or_else(|| nombres.en(r).into_iter().next()).into_iter().collect();
        if let Some(p) = tarea.and_then(|t| t["pieza"].as_str()) {
            if !ps.iter().any(|x| x == p) {
                ps.push(p.to_string());
            }
        }
        if ps.is_empty() {
            continue;
        }
        x["piezas"] = json!(ps);
        x["mide"] = json!({"ruta": r, "linea": l});
        if let Some(t) = tarea {
            x["tarea"] = t["id"].clone();
        }
    }
    // Ids únicos: dos ficheros pueden repetir un nombre.
    let mut vistos: HashMap<String, usize> = HashMap::new();
    for x in out.iter_mut() {
        let id = x["id"].as_str().unwrap_or("").to_string();
        let n = vistos.entry(id.clone()).or_default();
        *n += 1;
        if *n > 1 {
            x["id"] = json!(format!("{id}-{n}"));
        }
    }
    out
}

/// Qué cubre cada máquina, cruzando lo que el código de la infraestructura declara de ella: el inventario
/// (`<vmid> <nombre> [perímetro]` en un fichero que se llame inventario), la vigilancia (jobs de Prometheus con la
/// etiqueta `ct`) y los registros (configuraciones de promtail con el número del contenedor en su ruta). Lo que no
/// cuadra con el mapa son huecos: un contenedor declarado que no está en el mapa, uno sin vigilancia o sin registros.
pub fn inventario(raiz: &Path, m: &Value) -> Value {
    let ficheros = crate::detectar::recorrer_sistema(raiz, m);
    let linea = Regex::new(r"^\s*(\d{3,4})\s+([A-Za-z0-9._-]+)(?:\s+(\S+))?\s*$").unwrap();
    let ct_ruta = Regex::new(r"(?i)ct-?(\d{3})").unwrap();
    let mut maq: std::collections::BTreeMap<String, Map<String, Value>> = std::collections::BTreeMap::new();
    let mut fuentes = json!({"declarado": [], "vigilancia": [], "registros": []});
    let mut apunta = |k: &str, r: &str| {
        let l = fuentes[k].as_array_mut().unwrap();
        if !l.iter().any(|x| x == r) {
            l.push(json!(r));
        }
    };
    // Del mapa: cada pieza que es un contenedor (por su id o su alias CT1xx).
    let ct = Regex::new(r"(?i)\bct-?(\d{3})\b").unwrap();
    for p in m["piezas"].as_array().into_iter().flatten() {
        let txt = format!("{} {}", p["id"].as_str().unwrap_or(""), p["alias"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default());
        if let Some(c) = ct.captures(&txt) {
            let e = maq.entry(c[1].to_string()).or_default();
            e.insert("pieza".into(), p["id"].clone());
            e.insert("nombre".into(), p["nombre"].clone());
        }
    }
    for f in &ficheros {
        let r = rel(raiz, f);
        let nombre = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
        if nombre.contains("inventario") && (nombre.ends_with(".txt") || !nombre.contains('.')) {
            let Ok(t) = fs::read_to_string(f) else { continue };
            for (i, l) in t.lines().enumerate() {
                if l.trim_start().starts_with('#') {
                    continue;
                }
                if let Some(c) = linea.captures(l) {
                    let e = maq.entry(c[1].to_string()).or_default();
                    e.insert("declarado".into(), json!(&c[2]));
                    if let Some(per) = c.get(3) {
                        e.insert("perimetro".into(), json!(per.as_str()));
                    }
                    e.insert("donde_declarado".into(), json!({"ruta": r, "linea": i + 1}));
                    apunta("declarado", &r);
                }
            }
        } else if nombre.contains("promtail") && (nombre.ends_with(".yml") || nombre.ends_with(".yaml")) {
            if let Some(c) = ct_ruta.captures(&r) {
                maq.entry(c[1].to_string()).or_default().insert("registros".into(), json!({"ruta": r, "linea": 1}));
                apunta("registros", &r);
            }
        } else if (nombre.ends_with(".yml") || nombre.ends_with(".yaml")) && nombre.contains("prometheus") {
            let Ok(t) = fs::read_to_string(f) else { continue };
            let Ok(docs) = YamlLoader::load_from_str(&t) else { continue };
            for d in &docs {
                for sc in y(d, "scrape_configs").as_vec().into_iter().flatten() {
                    let job = ys(sc, "job_name");
                    for st in y(sc, "static_configs").as_vec().into_iter().flatten() {
                        let ct = ys(y(st, "labels"), "ct");
                        if ct.is_empty() {
                            continue;
                        }
                        let e = maq.entry(ct).or_default();
                        let js = e.entry("jobs").or_insert(json!([]));
                        if !js.as_array().unwrap().iter().any(|x| x == &json!(job)) {
                            js.as_array_mut().unwrap().push(json!(job));
                        }
                        apunta("vigilancia", &r);
                    }
                }
            }
        }
    }
    let lista: Vec<Value> = maq.into_iter().map(|(vmid, mut e)| {
        e.insert("vmid".into(), json!(vmid));
        Value::Object(e)
    }).collect();
    json!({"maquinas": lista, "fuentes": fuentes})
}

/// Saca las tareas y alertas de la carpeta del sistema y las pone en el modelo (sin tocar las escritas a mano).
/// `fusionado` es el modelo con sus piezas completas, para unirlas.
pub fn analizar(raiz: &Path, fusionado: &Value, m: &mut Value) -> (usize, usize) {
    let ficheros = crate::detectar::recorrer_sistema(raiz, m);
    let mapa = crate::auditar::Mapa::nuevo(raiz, fusionado);
    let nombres = Nombres::nuevo(fusionado);
    let t = tareas(raiz, &ficheros, &nombres, &|r| mapa.pieza(r));
    let a = alertas(raiz, &ficheros, &nombres, &|r| mapa.pieza(r), &t);
    (sustituir(m, "tareas", t), sustituir(m, "alertas", a))
}

/// Cambia las tareas y alertas automáticas de un modelo por otras nuevas, sin tocar las escritas a mano.
pub fn sustituir(m: &mut Value, lista: &str, nuevos: Vec<Value>) -> usize {
    let mut v: Vec<Value> = m[lista].as_array().cloned().unwrap_or_default().into_iter().filter(|x| x["auto"] != true).collect();
    let manuales: Vec<String> = v.iter().filter_map(|x| x["id"].as_str().map(String::from)).collect();
    let n = nuevos.len();
    v.extend(nuevos.into_iter().filter(|x| !manuales.iter().any(|id| Some(id.as_str()) == x["id"].as_str())));
    if v.is_empty() {
        if let Some(o) = m.as_object_mut() {
            o.remove(lista);
        }
    } else {
        m[lista] = json!(v);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traduce_cuando() {
        let t = |k: &str, v: &str| HashMap::from([(k.to_string(), v.to_string())]);
        assert_eq!(cuando(&t("OnCalendar", "*-*-* 03:30:00")), "cada día a las 03:30");
        assert_eq!(cuando(&t("OnCalendar", "Thu *-*-1..7 05:00:00")), "primer jueves de mes a las 05:00");
        assert_eq!(cuando(&t("OnUnitActiveSec", "10min")), "cada 10 min");
        assert_eq!(cuando(&t("OnCalendar", "Thu *-*-01..07 05:00:00")), "primer jueves de mes a las 05:00");
        assert_eq!(cuando(&t("OnCalendar", "Sun *-*-* 07:00")), "cada domingo a las 07:00");
        assert_eq!(cuando(&t("OnCalendar", "*-*-08 06:30:00")), "el día 8 de cada mes a las 06:30");
        assert_eq!(cuando(&t("OnCalendar", "*-*-* 01/3:05:00")), "cada 3 horas desde las 01:05");
    }

    #[test]
    fn une_alertas_por_job() {
        let d = std::env::temp_dir().join(format!("pc-jobs-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("prometheus.yml"), "scrape_configs:\n  - job_name: django\n    static_configs:\n      - targets: [10.0.0.4:8080]\n        labels: { instance: parques, ct: \"101\", env: prod }\n      - targets: [10.0.0.5:8080]\n        labels: { instance: devel, ct: \"102\", env: dev }\n").unwrap();
        fs::write(d.join("alertas.yml"), "groups:\n  - name: g\n    rules:\n      - alert: Lento\n        expr: histogram_quantile(0.95, rate(django_http_seconds_bucket{env=\"prod\"}[5m]))\n      - alert: SSH\n        expr: sum(count_over_time({job=\"systemd-journal\",unit=\"ssh.service\"}[5m]))\n").unwrap();
        let m = json!({"piezas": [{"id": "ct101", "nombre": "parques"}, {"id": "ct102", "nombre": "devel"}]});
        let fs_ = vec![d.join("prometheus.yml"), d.join("alertas.yml")];
        let a = alertas(&d, &fs_, &Nombres::nuevo(&m), &|_| None, &[]);
        fs::remove_dir_all(&d).ok();
        assert_eq!(a[0]["piezas"], json!(["ct101"]));
        assert_eq!(a[1]["alcance"], "todas");
        // Si filtra por un servicio que da nombre a máquinas, solo esas.
        let n = Nombres::nuevo(&json!({"piezas": [{"id": "ct107", "nombre": "dev-celery"}, {"id": "ct108", "nombre": "prod-celery"}, {"id": "ct101", "nombre": "parques"}]}));
        assert_eq!(servicio(r#"count_over_time({job="systemd-journal", unit=~"celery-.*"} |~ "x" [10m])"#).as_deref(), Some("celery"));
        assert_eq!(n.con_palabra("celery"), ["ct107", "ct108"]);
        assert!(n.con_palabra("ssh").is_empty());
    }

    #[test]
    fn nombra_piezas() {
        let m = json!({"piezas": [{"id": "ct104", "nombre": "prod-postgres"}, {"id": "servidor1", "nombre": "Servidor1"}]});
        let n = Nombres::nuevo(&m);
        assert_eq!(n.en("La copia de CT104 en servidor1_host falla"), ["ct104", "servidor1"]);
        assert_eq!(n.en(r#"pve_backup_age{vmid="104"} > 2"#), ["ct104"]);
        assert!(n.en("prod-postgresql").is_empty());
        let m = json!({"piezas": [{"id": "ct116", "nombre": "fiware"}, {"id": "ct117", "nombre": "iot-agent"}]});
        assert_eq!(Nombres::nuevo(&m).en(r#"node_memory_MemAvailable_bytes{ct=~"116|117"}"#), ["ct116", "ct117"]);
        assert!(por_maquina("Disco {{ $labels.mountpoint }} en {{ $labels.instance }}"));
        assert!(!por_maquina("La comprobacion de integridad lleva 3 dias sin ejecutarse"));
    }
}
