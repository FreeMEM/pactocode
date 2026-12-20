//! Tiempos entre piezas a partir de trazas (OpenTelemetry en JSON, como lo deja el exportador a fichero o
//! `otel-cli`, y Jaeger en JSON). Cada tramo (span) se asigna a una pieza del mapa: por el sistema de base de datos
//! (`db.system`), por el fichero de código (`code.filepath`), por el servidor de destino (`peer.service`,
//! `server.address`) o por el servicio (`service.name`). Cuando un tramo y su padre caen en piezas distintas, eso es una
//! conexión medida: de la pieza del padre a la del hijo, con lo que tardó el hijo.

use crate::registro::percentil;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone)]
pub struct Tramo {
    pub traza: String,
    pub id: String,
    pub padre: Option<String>,
    pub nombre: String,
    pub servicio: String,
    pub ms: f64,
    pub atributos: Map<String, Value>,
}

/// `[{"key": "db.system", "value": {"stringValue": "postgresql"}}]` (OTLP) o `[{"key": …, "value": …}]` (Jaeger).
fn atributos(v: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    for a in v.as_array().into_iter().flatten() {
        let Some(k) = a["key"].as_str() else { continue };
        let val = &a["value"];
        let x = if val.is_object() {
            val.as_object().and_then(|o| o.values().next().cloned()).unwrap_or(Value::Null)
        } else {
            val.clone()
        };
        m.insert(k.to_string(), x);
    }
    m
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// Los tramos de un texto: un objeto OTLP, varios (uno por línea) o una exportación de Jaeger.
pub fn leer(t: &str) -> Vec<Tramo> {
    let docs: Vec<Value> = match serde_json::from_str::<Value>(t) {
        Ok(v) => vec![v],
        Err(_) => t.lines().filter_map(|l| serde_json::from_str(l.trim()).ok()).collect(),
    };
    let mut out = Vec::new();
    for d in docs {
        // OTLP: resourceSpans[].resource.attributes + scopeSpans[].spans[]
        for rs in d["resourceSpans"].as_array().into_iter().flatten() {
            let ra = atributos(&rs["resource"]["attributes"]);
            let servicio = ra.get("service.name").and_then(Value::as_str).unwrap_or("").to_string();
            let grupos = rs["scopeSpans"].as_array().or(rs["instrumentationLibrarySpans"].as_array()).cloned().unwrap_or_default();
            for ss in grupos {
                for s in ss["spans"].as_array().into_iter().flatten() {
                    let (Some(a), Some(b)) = (num(&s["startTimeUnixNano"]), num(&s["endTimeUnixNano"])) else { continue };
                    out.push(Tramo {
                        traza: s["traceId"].as_str().unwrap_or("").into(),
                        id: s["spanId"].as_str().unwrap_or("").into(),
                        padre: s["parentSpanId"].as_str().filter(|p| !p.is_empty()).map(String::from),
                        nombre: s["name"].as_str().unwrap_or("").into(),
                        servicio: servicio.clone(),
                        ms: (b - a) / 1e6,
                        atributos: atributos(&s["attributes"]),
                    });
                }
            }
        }
        // Jaeger: data[].spans[] con processes[processID].serviceName, duration en µs, references CHILD_OF.
        for tr in d["data"].as_array().into_iter().flatten() {
            let procesos = &tr["processes"];
            for s in tr["spans"].as_array().into_iter().flatten() {
                let padre = s["references"].as_array().into_iter().flatten().find(|r| r["refType"] == "CHILD_OF").and_then(|r| r["spanID"].as_str()).map(String::from);
                out.push(Tramo {
                    traza: s["traceID"].as_str().unwrap_or("").into(),
                    id: s["spanID"].as_str().unwrap_or("").into(),
                    padre,
                    nombre: s["operationName"].as_str().unwrap_or("").into(),
                    servicio: procesos[s["processID"].as_str().unwrap_or("")]["serviceName"].as_str().unwrap_or("").into(),
                    ms: num(&s["duration"]).unwrap_or(0.0) / 1000.0,
                    atributos: atributos(&s["tags"]),
                });
            }
        }
    }
    out
}

fn plano(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// A qué pieza va cada tramo. `pieza_de_fichero` resuelve `code.filepath` con el mapa de ficheros del modelo.
pub struct Asignador<'a> {
    piezas: Vec<(String, String, String)>, // (id, nombre, tipo)
    pieza_de_fichero: &'a dyn Fn(&str) -> Option<String>,
}

impl<'a> Asignador<'a> {
    pub fn nuevo(m: &Value, pieza_de_fichero: &'a dyn Fn(&str) -> Option<String>) -> Self {
        let piezas = m["piezas"].as_array().into_iter().flatten().filter_map(|p| Some((p["id"].as_str()?.to_string(),
            p["nombre"].as_str().unwrap_or("").to_string(), p["tipo"].as_str().unwrap_or("").to_string()))).collect();
        Asignador { piezas, pieza_de_fichero }
    }

    /// La pieza cuyo id o nombre es (o termina en) `nombre`, sin mayúsculas ni signos.
    fn por_nombre(&self, nombre: &str, tipos: &[&str]) -> Option<String> {
        let n = plano(nombre);
        if n.is_empty() {
            return None;
        }
        let ok = |t: &str| tipos.is_empty() || tipos.contains(&t);
        let exacta = self.piezas.iter().find(|(id, nom, t)| ok(t) && (plano(id) == n || plano(nom) == n));
        let sufijo = || self.piezas.iter().find(|(id, nom, t)| ok(t) && n.len() >= 3 && (plano(id).ends_with(&n) || plano(nom).ends_with(&n)));
        exacta.or_else(sufijo).map(|x| x.0.clone())
    }

    fn por_tipo(&self, tipos: &[&str]) -> Option<String> {
        let v: Vec<&String> = self.piezas.iter().filter(|(_, _, t)| tipos.contains(&t.as_str())).map(|x| &x.0).collect();
        (v.len() == 1).then(|| v[0].clone())
    }

    pub fn pieza(&self, t: &Tramo) -> Option<String> {
        let a = &t.atributos;
        let s = |k: &str| a.get(k).and_then(Value::as_str);
        if let Some(db) = s("db.system") {
            let tipos: &[&str] = if matches!(db, "redis" | "memcached") { &["cache"] } else { &["db", "cache"] };
            // Nombres con que suele aparecer en compose: postgres, db, database, mysql, mariadb, mongo…
            let alias: &[&str] = match db { "postgresql" => &["postgres", "postgresql", "db", "database", "pg"], "mysql" | "mariadb" => &["mysql", "mariadb", "db", "database"],
                "mongodb" => &["mongo", "mongodb", "db"], "redis" => &["redis", "cache", "valkey"], _ => &[] };
            return self.por_nombre(db, tipos).or_else(|| self.por_tipo(tipos))
                .or_else(|| alias.iter().find_map(|x| self.por_nombre(x, &[])))
                .or_else(|| s("server.address").or(s("net.peer.name")).and_then(|x| self.por_nombre(x, &[])));
        }
        if s("messaging.system").is_some() {
            return s("messaging.system").and_then(|x| self.por_nombre(x, &["cola", "cache"])).or_else(|| self.por_tipo(&["cola"]));
        }
        if let Some(p) = s("code.filepath").and_then(|f| (self.pieza_de_fichero)(f)) {
            return Some(p);
        }
        // Una llamada de salida (cliente) va a quien la recibe.
        // Si el destino no está en el mapa, el tramo queda sin pieza (no es del servicio que llama).
        if let Some(x) = s("peer.service").or(s("server.address")).or(s("net.peer.name")).or(s("http.host")) {
            return self.por_nombre(x.split(':').next().unwrap_or(x), &[]);
        }
        self.por_nombre(&t.servicio, &[])
    }
}

/// Mide las conexiones: por cada par (pieza del padre → pieza del hijo), lo que tardaron los hijos.
pub fn medir(tramos: &[Tramo], asig: &Asignador) -> Value {
    let por_id: HashMap<(&str, &str), &Tramo> = tramos.iter().map(|t| ((t.traza.as_str(), t.id.as_str()), t)).collect();
    let pieza: HashMap<(&str, &str), Option<String>> = tramos.iter().map(|t| ((t.traza.as_str(), t.id.as_str()), asig.pieza(t))).collect();
    let mut pares: BTreeMap<(String, String), (Vec<f64>, BTreeMap<String, usize>)> = BTreeMap::new();
    let mut sin: BTreeMap<String, usize> = BTreeMap::new();
    let mut raices: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for t in tramos {
        let k = (t.traza.as_str(), t.id.as_str());
        let Some(pz) = pieza[&k].clone() else {
            *sin.entry(if t.servicio.is_empty() { t.nombre.clone() } else { format!("{} ({})", t.nombre, t.servicio) }).or_default() += 1;
            continue;
        };
        let Some(p) = t.padre.as_deref() else {
            raices.entry(t.nombre.clone()).or_default().push(t.ms);
            continue;
        };
        // El primer antepasado que cae en una pieza (los tramos internos sin pieza se saltan).
        let mut cur = Some(p);
        let mut de = None;
        for _ in 0..64 {
            let Some(c) = cur else { break };
            match pieza.get(&(t.traza.as_str(), c)) {
                Some(Some(x)) => { de = Some(x.clone()); break; }
                _ => cur = por_id.get(&(t.traza.as_str(), c)).and_then(|x| x.padre.as_deref()),
            }
        }
        if let Some(de) = de.filter(|d| *d != pz) {
            let e = pares.entry((de, pz)).or_default();
            e.0.push(t.ms);
            *e.1.entry(t.nombre.clone()).or_default() += 1;
        }
    }
    let r = |x: f64| (x * 10.0).round() / 10.0;
    let conexiones: Vec<Value> = pares.into_iter().map(|((de, a), (mut v, ops))| {
        v.sort_by(|x, y| x.partial_cmp(y).unwrap());
        let mut ops: Vec<(String, usize)> = ops.into_iter().collect();
        ops.sort_by(|x, y| y.1.cmp(&x.1));
        json!({"de": de, "a": a, "n": v.len(), "p50_ms": r(percentil(&v, 0.5)), "p95_ms": r(percentil(&v, 0.95)), "max_ms": r(*v.last().unwrap()),
            "operaciones": ops.iter().take(3).map(|x| x.0.clone()).collect::<Vec<_>>()})
    }).collect();
    let entradas: Vec<Value> = raices.into_iter().map(|(n, mut v)| {
        v.sort_by(|x, y| x.partial_cmp(y).unwrap());
        json!({"nombre": n, "n": v.len(), "p50_ms": r(percentil(&v, 0.5)), "p95_ms": r(percentil(&v, 0.95))})
    }).collect();
    json!({"tramos": tramos.len(), "trazas": tramos.iter().map(|t| &t.traza).collect::<std::collections::HashSet<_>>().len(),
        "conexiones": conexiones, "entradas": entradas,
        "sin_pieza": sin.into_iter().take(10).map(|(k, n)| json!([k, n])).collect::<Vec<_>>()})
}

/// Todo junto para un modelo: sus piezas, su código (para `code.filepath`) y el texto de las trazas.
pub fn de_modelo(m: &Value, texto: &str) -> Result<Value, String> {
    let tramos = leer(texto);
    if tramos.is_empty() {
        return Err("No encuentro tramos en el fichero. Sirven OpenTelemetry en JSON (resourceSpans, un objeto o uno por línea) y las exportaciones JSON de Jaeger.".into());
    }
    let raiz = m["sistema"]["fuente"]["ruta"].as_str().map(std::path::PathBuf::from);
    let mapa = raiz.as_ref().map(|r| crate::auditar::Mapa::nuevo(r, m));
    let pieza_de = |f: &str| -> Option<String> {
        let (r, mp) = (raiz.as_ref()?, mapa.as_ref()?);
        // Rutas absolutas o relativas a la raíz; también las que traen delante la carpeta del contenedor (/app/...).
        let rel = std::path::Path::new(f).strip_prefix(r).map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|_| f.trim_start_matches('/').to_string());
        let mut cand = rel.as_str();
        loop {
            if r.join(cand).exists() {
                return mp.pieza(cand);
            }
            match cand.split_once('/') { Some((_, resto)) => cand = resto, None => return None }
        }
    };
    Ok(medir(&tramos, &Asignador::nuevo(m, &pieza_de)))
}

pub fn informe(inf: &Value, nombre: &dyn Fn(&str) -> String) -> String {
    let n = |v: &Value| { let f = v.as_f64().unwrap_or(0.0); if f.fract() == 0.0 { format!("{}", f as i64) } else { format!("{f}").replace('.', ",") } };
    let mut s = format!("{} tramos de {} trazas.\n", inf["tramos"], inf["trazas"]);
    let cs = inf["conexiones"].as_array().cloned().unwrap_or_default();
    if cs.is_empty() {
        s += "Ningún tramo une dos piezas distintas del mapa: revisa que los servicios de las trazas se llamen como las piezas.\n";
    } else {
        let mut v: Vec<&Value> = cs.iter().collect();
        v.sort_by(|a, b| b["p95_ms"].as_f64().partial_cmp(&a["p95_ms"].as_f64()).unwrap());
        s += "\nConexiones medidas (de la más lenta a la más rápida, por p95):\n";
        for x in v {
            s += &format!("  - {} → {}: {} veces, p50 {} ms, p95 {} ms, máx {} ms ({})\n", nombre(x["de"].as_str().unwrap_or("")), nombre(x["a"].as_str().unwrap_or("")),
                x["n"], n(&x["p50_ms"]), n(&x["p95_ms"]), n(&x["max_ms"]),
                x["operaciones"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", "));
        }
    }
    // Dónde se va el tiempo: si lo que una pieza espera de otra es más de la mitad de lo que tarda ella, se dice.
    let mut esperas = Vec::new();
    for c1 in &cs {
        for c2 in cs.iter().filter(|c2| c2["de"] == c1["a"]) {
            let (t1, t2) = (c1["p50_ms"].as_f64().unwrap_or(0.0), c2["p50_ms"].as_f64().unwrap_or(0.0));
            if t1 > 0.0 && t2 / t1 >= 0.5 {
                esperas.push((t2 / t1, format!("  - {} pasa el {} % de su tiempo esperando a {} ({}).\n", nombre(c1["a"].as_str().unwrap_or("")),
                    (100.0 * t2 / t1).round().min(100.0), nombre(c2["a"].as_str().unwrap_or("")), c2["operaciones"][0].as_str().unwrap_or(""))));
            }
        }
    }
    if !esperas.is_empty() {
        esperas.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        s += "\nDónde se va el tiempo:\n";
        for (_, l) in esperas {
            s += &l;
        }
    }
    if let Some(e) = inf["entradas"].as_array().filter(|v| !v.is_empty()) {
        s += "\nPeticiones de entrada (tramo raíz):\n";
        for x in e.iter().take(10) {
            s += &format!("  - {}: {} veces, p50 {} ms, p95 {} ms\n", x["nombre"].as_str().unwrap_or(""), x["n"], n(&x["p50_ms"]), n(&x["p95_ms"]));
        }
    }
    if let Some(v) = inf["sin_pieza"].as_array().filter(|v| !v.is_empty()) {
        let t: Vec<String> = v.iter().map(|x| format!("{} ({})", x[0].as_str().unwrap_or(""), x[1])).collect();
        s += &format!("\nTramos sin pieza en el mapa: {}.\n", t.join(", "));
    }
    s
}

/// Una medición por conexión (fuente "traza"); sustituye la anterior de la misma fuente y el mismo par. Las conexiones
/// que la traza demuestra y el mapa no tenía (mirando el modelo fusionado `visto`) se añaden con origen "traza".
/// Devuelve (mediciones, conexiones nuevas).
pub fn aplicar(m: &mut Value, inf: &Value, fichero: &str, cuando: &str, visto: &Value) -> (usize, usize) {
    let cs = inf["conexiones"].as_array().cloned().unwrap_or_default();
    let hay = |de: &Value, a: &Value| visto["conexiones"].as_array().into_iter().flatten().any(|c| (c["de"] == *de && c["a"] == *a) || (c["de"] == *a && c["a"] == *de));
    let tipo = |id: &Value| visto["piezas"].as_array().into_iter().flatten().find(|p| p["id"] == *id).and_then(|p| p["tipo"].as_str()).unwrap_or("").to_string();
    let mut nuevas = 0;
    if !m["conexiones"].is_array() {
        m["conexiones"] = json!([]);
    }
    for c in &cs {
        if hay(&c["de"], &c["a"]) {
            continue;
        }
        let op = c["operaciones"][0].as_str().unwrap_or("").to_uppercase();
        let lee = ["SELECT", "GET", "HGET", "MGET", "FIND", "EXISTS"].iter().any(|x| op.starts_with(x));
        let efecto = match tipo(&c["a"]).as_str() {
            "db" => if lee { "db.read" } else { "db.write" },
            "cache" => if lee { "cache.read" } else { "cache.write" },
            "cola" => "queue.push",
            "externo" => "net.send",
            _ => "net.call",
        };
        let ops = c["operaciones"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        m["conexiones"].as_array_mut().unwrap().push(json!({"de": c["de"], "a": c["a"], "efecto": efecto, "lleva": ops, "origen": "traza"}));
        nuevas += 1;
    }
    if !m["mediciones"].is_array() {
        m["mediciones"] = json!([]);
    }
    let med = m["mediciones"].as_array_mut().unwrap();
    // Una conexión ya medida por trazas guarda la medición vieja en `antes`.
    for c in &cs {
        let ops = c["operaciones"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        let nueva = json!({"de": c["de"], "a": c["a"], "p50_ms": c["p50_ms"], "p95_ms": c["p95_ms"], "max_ms": c["max_ms"], "muestras": c["n"],
            "fuente": "traza", "cuando": cuando, "como": format!("Trazas de {fichero} ({ops}).")});
        crate::evidencias::medir_si(med, nueva, None, |x| x["fuente"] == "traza");
    }
    (cs.len(), nuevas)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn otlp() -> String {
        let span = |t: &str, id: &str, padre: &str, nombre: &str, ms: u64, attrs: Value| json!({"traceId": t, "spanId": id, "parentSpanId": padre,
            "name": nombre, "startTimeUnixNano": "1000000000", "endTimeUnixNano": (1_000_000_000u64 + ms * 1_000_000).to_string(), "attributes": attrs});
        let a = |k: &str, v: &str| json!({"key": k, "value": {"stringValue": v}});
        let mut spans = Vec::new();
        for i in 0..10 {
            let t = format!("t{i}");
            spans.push(span(&t, "1", "", "POST /api/punches", 80 + i, json!([])));
            spans.push(span(&t, "2", "1", "PunchViewSet.create", 70, json!([a("code.filepath", "backend/apps/punches/views.py")])));
            spans.push(span(&t, "3", "2", "INSERT punches", 12 + i, json!([a("db.system", "postgresql")])));
            spans.push(span(&t, "4", "2", "SET", 2, json!([a("db.system", "redis")])));
            spans.push(span(&t, "5", "1", "middleware", 1, json!([])));
        }
        json!({"resourceSpans": [{"resource": {"attributes": [a("service.name", "api")]}, "scopeSpans": [{"spans": spans}]}]}).to_string()
    }

    #[test]
    fn mide_conexiones_entre_piezas() {
        let tramos = leer(&otlp());
        assert_eq!(tramos.len(), 50);
        let m = json!({"piezas": [{"id": "api", "nombre": "API", "tipo": "api"}, {"id": "api.punches", "nombre": "Fichajes", "tipo": "modulo"},
            {"id": "db", "nombre": "PostgreSQL", "tipo": "db"}, {"id": "redis", "nombre": "Redis", "tipo": "cache"}]});
        let f = |r: &str| r.starts_with("backend/apps/punches/").then(|| "api.punches".to_string());
        let inf = medir(&tramos, &Asignador::nuevo(&m, &f));
        let par = |de: &str, a: &str| inf["conexiones"].as_array().unwrap().iter().find(|c| c["de"] == de && c["a"] == a).cloned();
        assert_eq!(par("api", "api.punches").unwrap()["n"], 10);
        let db = par("api.punches", "db").unwrap();
        assert_eq!((db["p50_ms"].as_f64(), db["max_ms"].as_f64()), (Some(17.0), Some(21.0)));
        assert!(par("api.punches", "redis").is_some());
        assert_eq!(inf["entradas"][0]["nombre"], "POST /api/punches");
        let mut mm = json!({"mediciones": [], "conexiones": [{"de": "api", "a": "api.punches"}]});
        let visto = json!({"piezas": m["piezas"], "conexiones": mm["conexiones"]});
        assert_eq!(aplicar(&mut mm, &inf, "t.json", "hoy", &visto), (3, 2));
        let visto = json!({"piezas": m["piezas"], "conexiones": mm["conexiones"]});
        assert_eq!(aplicar(&mut mm, &inf, "t.json", "hoy", &visto), (3, 0));
        assert_eq!(mm["mediciones"].as_array().unwrap().len(), 3, "sustituye, no acumula");
        assert_eq!(mm["mediciones"][0]["antes"].as_array().unwrap().len(), 1, "la vieja queda en antes");
        let db = mm["conexiones"].as_array().unwrap().iter().find(|c| c["a"] == "db").unwrap();
        assert_eq!((db["efecto"].as_str(), db["origen"].as_str()), (Some("db.write"), Some("traza")));
    }

    #[test]
    fn lee_jaeger() {
        let j = json!({"data": [{"traceID": "a", "processes": {"p1": {"serviceName": "web"}, "p2": {"serviceName": "api"}},
            "spans": [{"traceID": "a", "spanID": "1", "operationName": "GET /", "processID": "p1", "duration": 50000, "tags": [], "references": []},
                      {"traceID": "a", "spanID": "2", "operationName": "GET /api/x", "processID": "p2", "duration": 30000, "tags": [],
                       "references": [{"refType": "CHILD_OF", "spanID": "1"}]}]}]}).to_string();
        let t = leer(&j);
        assert_eq!((t.len(), t[1].servicio.as_str(), t[1].ms, t[1].padre.as_deref()), (2, "api", 30.0, Some("1")));
        let m = json!({"piezas": [{"id": "svc-web", "nombre": "web", "tipo": "pantalla"}, {"id": "svc-api", "nombre": "api", "tipo": "api"}]});
        let f = |_: &str| None;
        let inf = medir(&t, &Asignador::nuevo(&m, &f));
        assert_eq!(inf["conexiones"][0]["de"], "svc-web");
        assert_eq!(inf["conexiones"][0]["a"], "svc-api");
    }
}
