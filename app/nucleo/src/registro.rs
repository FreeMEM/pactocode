//! Tiempos y tráfico reales a partir de un registro de acceso (nginx, Caddy, o JSON por línea): cada petición se cruza
//! con la ruta del backend que la atiende y, por el fichero de esa ruta, con su pieza del mapa. Sale, por pieza y por
//! ruta, cuántas peticiones hubo, sus tiempos (p50, p95, máximo), cuántas fallaron y el tráfico en el minuto punta.
//! Solo lee el fichero que se le da; no guarda direcciones IP ni agentes de usuario.

use crate::rutas::{backend, fichero_estatico, juntar, mejor, normalizar, prefijos, Ruta};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub struct Peticion {
    pub metodo: String,
    pub ruta: String,
    pub estado: u16,
    pub ms: Option<f64>,
    /// Segundos desde 1970 (UTC), si la línea trae la hora.
    pub cuando: Option<i64>,
}

fn mes(m: &str) -> Option<i64> {
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|x| *x == m).map(|i| i as i64 + 1)
}

/// Días desde 1970-01-01 de una fecha civil (algoritmo de Howard Hinnant).
fn dias(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn texto(seg: i64) -> String {
    let (d, s) = (seg.div_euclid(86_400), seg.rem_euclid(86_400));
    // De días a fecha civil (inverso de `dias`).
    let z = d + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dd = doy - (153 * mp + 2) / 5 + 1;
    let mm = if mp < 10 { mp + 3 } else { mp - 9 };
    let yy = yoe + era * 400 + if mm <= 2 { 1 } else { 0 };
    format!("{yy:04}-{mm:02}-{dd:02} {:02}:{:02} UTC", s / 3600, s / 60 % 60)
}

/// Una línea de registro, o None si no se entiende.
pub fn linea(l: &str) -> Option<Peticion> {
    let l = l.trim();
    if l.starts_with('{') {
        let v: Value = serde_json::from_str(l).ok()?;
        // Caddy: {"ts":…, "request":{"method","uri"}, "status", "duration" (s)}. Otros: campos sueltos.
        let r = if v["request"].is_object() { &v["request"] } else { &v };
        let uri = ["uri", "path", "url", "request_uri"].iter().find_map(|k| r[*k].as_str())?;
        let metodo = ["method", "request_method"].iter().find_map(|k| r[*k].as_str()).unwrap_or("GET");
        let estado = ["status", "status_code"].iter().find_map(|k| v[*k].as_u64().or_else(|| v[*k].as_str().and_then(|s| s.parse().ok())))? as u16;
        let ms = v["duration_ms"].as_f64()
            .or_else(|| v["duration"].as_f64().map(|s| s * 1000.0))
            .or_else(|| v["request_time"].as_f64().or_else(|| v["request_time"].as_str().and_then(|s| s.parse().ok())).map(|s| s * 1000.0));
        let cuando = v["ts"].as_f64().map(|t| t as i64);
        return Some(Peticion { metodo: metodo.into(), ruta: uri.into(), estado, ms, cuando });
    }
    static RE: OnceLock<[Regex; 3]> = OnceLock::new();
    let [pet, hora, rt] = RE.get_or_init(|| [
        Regex::new(r#""([A-Z]{3,7}) (\S+) HTTP/[\d.]+" (\d{3})"#).unwrap(),
        Regex::new(r"\[(\d{2})/(\w{3})/(\d{4}):(\d{2}):(\d{2}):(\d{2}) ([+-]\d{4})\]").unwrap(),
        Regex::new(r"\b(?:rt|request_time)=([\d.]+)").unwrap(),
    ]);
    let c = pet.captures(l)?;
    let cuando = hora.captures(l).and_then(|h| {
        let n = |i: usize| h[i].parse::<i64>().ok();
        let z = &h[7];
        let off = (z[1..3].parse::<i64>().ok()? * 3600 + z[3..5].parse::<i64>().ok()? * 60) * if z.starts_with('-') { -1 } else { 1 };
        Some(dias(n(3)?, mes(&h[2])?, n(1)?) * 86_400 + n(4)? * 3600 + n(5)? * 60 + n(6)? - off)
    });
    // El tiempo: `rt=0.123` o `request_time=…`; si no, un número con decimales al final de la línea ($request_time).
    let ms = rt.captures(l).and_then(|x| x[1].parse::<f64>().ok())
        .or_else(|| l.rsplit(' ').next().filter(|t| t.contains('.') && !t.contains('"')).and_then(|t| t.parse::<f64>().ok()))
        .map(|s| s * 1000.0);
    Some(Peticion { metodo: c[1].into(), ruta: c[2].into(), estado: c[3].parse().ok()?, ms, cuando })
}

/// Todas las peticiones de un registro, y cuántas líneas no se entendieron.
pub fn leer(t: &str) -> (Vec<Peticion>, usize) {
    let mut v = Vec::new();
    let mut malas = 0;
    for l in t.lines().filter(|l| !l.trim().is_empty()) {
        match linea(l) {
            Some(p) => v.push(p),
            None => malas += 1,
        }
    }
    (v, malas)
}

pub(crate) fn percentil(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v[((v.len() - 1) as f64 * p).round() as usize]
}

#[derive(Default)]
struct Grupo {
    n: usize,
    errores: usize,
    ms: Vec<f64>,
    minutos: HashMap<i64, usize>,
}

impl Grupo {
    fn sumar(&mut self, p: &Peticion) {
        self.n += 1;
        if p.estado >= 500 {
            self.errores += 1;
        }
        if let Some(ms) = p.ms {
            self.ms.push(ms);
        }
        if let Some(t) = p.cuando {
            *self.minutos.entry(t / 60).or_default() += 1;
        }
    }
    fn json(&mut self) -> Value {
        self.ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let r = |x: f64| (x * 10.0).round() / 10.0;
        let punta = self.minutos.values().max().map(|n| r(*n as f64 / 60.0));
        json!({"n": self.n, "errores": self.errores, "con_tiempo": self.ms.len(),
            "p50_ms": r(percentil(&self.ms, 0.5)), "p95_ms": r(percentil(&self.ms, 0.95)), "max_ms": r(self.ms.last().copied().unwrap_or(0.0)),
            "punta_rps": punta})
    }
}

/// Peticiones de vigilancia (comprobaciones de salud, sondas): no son uso real.
fn es_sondeo(ruta: &str) -> bool {
    let r = ruta.split(['?', '#']).next().unwrap_or("").to_lowercase();
    ["health", "healthz", "probe", "/ping", "/status", "readyz", "livez"].iter().any(|x| r.contains(x))
}

/// Cruza las peticiones con las rutas del backend de `raices` (la primera es la del sistema) y con sus piezas.
pub fn medir(raices: &[(&Path, &[PathBuf])], pieza_de: &dyn Fn(&str) -> Option<String>, peticiones: &[Peticion]) -> Value {
    let rutas = juntar(raices, &|r, f| backend(r, f));
    let pre = prefijos(&rutas);
    let mut por_ruta: BTreeMap<usize, Grupo> = BTreeMap::new();
    let mut por_pieza: BTreeMap<String, Grupo> = BTreeMap::new();
    let mut sin: HashMap<String, usize> = HashMap::new();
    let mut estaticos = 0;
    let (mut desde, mut hasta) = (i64::MAX, i64::MIN);
    for p in peticiones {
        if let Some(t) = p.cuando {
            desde = desde.min(t);
            hasta = hasta.max(t);
        }
        let camino = p.ruta.split(['?', '#']).next().unwrap_or("");
        let patron = normalizar(camino);
        if fichero_estatico(&patron) {
            estaticos += 1;
            continue;
        }
        let l = Ruta { patron: patron.clone(), fichero: String::new(), linea: 0, suelta: false, vista: None };
        match mejor(&l, &rutas, &pre) {
            Some(i) => {
                por_ruta.entry(i).or_default().sumar(p);
                if let Some(pz) = pieza_de(rutas[i].atiende()) {
                    por_pieza.entry(pz).or_default().sumar(p);
                }
            }
            None => *sin.entry(patron).or_default() += 1,
        }
    }
    let mut lista_rutas: Vec<Value> = por_ruta.iter_mut().map(|(i, g)| {
        let r = &rutas[*i];
        let mut x = g.json();
        x["ruta"] = json!(r.patron);
        let (f, l) = r.vista.clone().unwrap_or((r.fichero.clone(), r.linea));
        x["codigo"] = json!({"ruta": f, "linea": l});
        x["pieza"] = json!(pieza_de(&f));
        x
    }).collect();
    lista_rutas.sort_by(|a, b| b["n"].as_u64().cmp(&a["n"].as_u64()));
    let piezas: Vec<Value> = por_pieza.iter_mut().map(|(id, g)| { let mut x = g.json(); x["pieza"] = json!(id); x }).collect();
    let mut sin: Vec<(String, usize)> = sin.into_iter().collect();
    sin.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    json!({
        "total": peticiones.len(), "estaticos": estaticos, "rutas_backend": rutas.len(),
        "cruzadas": por_ruta.values().map(|g| g.n).sum::<usize>(),
        "desde": (desde != i64::MAX).then(|| texto(desde)), "hasta": (hasta != i64::MIN).then(|| texto(hasta)),
        "rutas": lista_rutas, "piezas": piezas,
        "sin_ruta": sin.iter().take(15).map(|(p, n)| json!([p, n])).collect::<Vec<_>>(),
        "sondeos": peticiones.iter().filter(|p| es_sondeo(&p.ruta)).count(),
    })
}

/// Todo junto para un modelo: su código (sistema.fuente.ruta y .junto), sus piezas y el texto del registro.
pub fn de_modelo(m: &Value, texto_registro: &str) -> Result<(Value, usize), String> {
    let ruta = m["sistema"]["fuente"]["ruta"].as_str().filter(|r| Path::new(r).is_dir())
        .ok_or("Este sistema no dice dónde está su código (sistema.fuente.ruta), o esa carpeta no existe.")?;
    let raiz = Path::new(ruta);
    let mut carpetas: Vec<PathBuf> = vec![raiz.to_path_buf()];
    carpetas.extend(m["sistema"]["fuente"]["junto"].as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).filter(|p| p.is_dir()));
    let ficheros: Vec<Vec<PathBuf>> = carpetas.iter().map(|c| crate::detectar::recorrer(c)).collect();
    let raices: Vec<(&Path, &[PathBuf])> = carpetas.iter().zip(&ficheros).map(|(c, f)| (c.as_path(), f.as_slice())).collect();
    let mapa = crate::auditar::Mapa::nuevo(raiz, m);
    let (ps, malas) = leer(texto_registro);
    if ps.is_empty() {
        return Err(format!("No entiendo ninguna línea del registro ({malas} líneas). Sirven los de nginx y Apache (combined, con rt= o $request_time al final), y JSON por línea como el de Caddy."));
    }
    Ok((medir(&raices, &|f| mapa.pieza(f), &ps), malas))
}

/// El informe en frases, para la terminal y para Claude.
pub fn informe(inf: &Value, nombre: &dyn Fn(&str) -> String) -> String {
    let n = |k: &str| inf[k].as_u64().unwrap_or(0);
    let mut s = format!("{} peticiones", n("total"));
    if n("sondeos") > 0 {
        s += &format!(" ({} de vigilancia: comprobaciones de salud y sondas)", n("sondeos"));
    }
    if let (Some(a), Some(b)) = (inf["desde"].as_str(), inf["hasta"].as_str()) {
        s += &format!(" (del {a} al {b})");
    }
    s += &format!("; {} cruzadas con {} rutas del backend, {} a ficheros estáticos.\n", n("cruzadas"), n("rutas_backend"), n("estaticos"));
    if n("rutas_backend") < 3 {
        s += "No encuentro las rutas del backend en la carpeta del sistema: no puedo decir qué pieza atiende cada petición.\n";
    }
    // 43 ms, 0,7 por segundo: sin ".0" y con coma decimal.
    let num = |v: &Value| { let f = v.as_f64().unwrap_or(0.0); if f.fract() == 0.0 { format!("{}", f as i64) } else { format!("{f}").replace('.', ",") } };
    let fila = |x: &Value| {
        let mut t = format!("{} peticiones", x["n"]);
        if x["con_tiempo"].as_u64().unwrap_or(0) > 0 {
            t += &format!(", p50 {} ms, p95 {} ms, máx {} ms", num(&x["p50_ms"]), num(&x["p95_ms"]), num(&x["max_ms"]));
        }
        if x["errores"].as_u64().unwrap_or(0) > 0 {
            t += &format!(", {} con error 5xx", x["errores"]);
        }
        if x["punta_rps"].is_number() {
            t += &format!(", punta {} por segundo", num(&x["punta_rps"]));
        }
        t
    };
    if let Some(ps) = inf["piezas"].as_array().filter(|v| !v.is_empty()) {
        s += "\nPor pieza:\n";
        for x in ps {
            s += &format!("  - {} ({}): {}\n", nombre(x["pieza"].as_str().unwrap_or("")), x["pieza"].as_str().unwrap_or(""), fila(x));
        }
    }
    if let Some(rs) = inf["rutas"].as_array().filter(|v| !v.is_empty()) {
        s += "\nRutas más usadas:\n";
        for x in rs.iter().take(10) {
            s += &format!("  - {} ({}:{}): {}\n", x["ruta"].as_str().unwrap_or(""), x["codigo"]["ruta"].as_str().unwrap_or(""), x["codigo"]["linea"], fila(x));
        }
        let mut lentas: Vec<&Value> = rs.iter().filter(|x| x["con_tiempo"].as_u64().unwrap_or(0) >= 5).collect();
        lentas.sort_by(|a, b| b["p95_ms"].as_f64().partial_cmp(&a["p95_ms"].as_f64()).unwrap());
        if let Some(x) = lentas.first() {
            s += &format!("\nLa más lenta (p95, con 5 o más peticiones): {} con {} ms.\n", x["ruta"].as_str().unwrap_or(""), num(&x["p95_ms"]));
        }
    }
    if let Some(v) = inf["sin_ruta"].as_array().filter(|v| !v.is_empty()) {
        let t: Vec<String> = v.iter().map(|x| format!("{} ({})", x[0].as_str().unwrap_or(""), x[1])).collect();
        s += &format!("\nSin ruta en el backend (otro servidor, rutas viejas o sondeos): {}.\n", t.join(", "));
    }
    s
}

/// Pone en el modelo lo medido: una medición por pieza (fuente "registro", sustituye la anterior de la misma fuente)
/// y el tráfico del minuto punta en `carga.trafico`, sin tocar la capacidad.
pub fn aplicar(m: &mut Value, inf: &Value, fichero: &str, cuando: &str) -> usize {
    let como = match (inf["desde"].as_str(), inf["hasta"].as_str()) {
        (Some(a), Some(b)) => format!("Registro de acceso {fichero}, del {a} al {b}."),
        _ => format!("Registro de acceso {fichero}."),
    };
    let mut n = 0;
    let ps = inf["piezas"].as_array().cloned().unwrap_or_default();
    if let Some(med) = m["mediciones"].as_array_mut() {
        // Las piezas que este registro ya no mide pierden su medición vieja; las que sí, la guardan en `antes`.
        med.retain(|x| !(x["fuente"] == "registro" && x["de"].is_null()
            && ps.iter().any(|p| p["pieza"] == x["pieza"] && p["con_tiempo"].as_u64().unwrap_or(0) == 0)));
    } else {
        m["mediciones"] = json!([]);
    }
    // El tráfico real por ruta, para Medir: aunque el registro no traiga tiempos (el formato combined de nginx no los
    // guarda), quién se usa, cuánto y con cuántos fallos ya dice mucho.
    let nombre = std::path::Path::new(fichero).file_name().and_then(|x| x.to_str()).unwrap_or(fichero);
    let con_tiempo = inf["rutas"].as_array().is_some_and(|v| v.iter().any(|r| r["con_tiempo"].as_u64().unwrap_or(0) > 0));
    let rutas: Vec<Value> = inf["rutas"].as_array().into_iter().flatten().take(25).map(|r| {
        let mut x = json!({"ruta": r["ruta"], "n": r["n"], "errores": r["errores"], "punta_rps": r["punta_rps"], "codigo": r["codigo"], "pieza": r["pieza"]});
        if r["con_tiempo"].as_u64().unwrap_or(0) > 0 { x["p50_ms"] = r["p50_ms"].clone(); x["p95_ms"] = r["p95_ms"].clone(); x["muestras"] = r["con_tiempo"].clone(); }
        x
    }).collect();
    let medidas: u64 = inf["rutas"].as_array().into_iter().flatten().map(|r| r["con_tiempo"].as_u64().unwrap_or(0)).sum();
    m["sistema"]["trafico"] = json!({"medidas": medidas,"como": format!("Registro de acceso {nombre}"), "cuando": cuando, "desde": inf["desde"], "hasta": inf["hasta"],
        "total": inf["total"], "cruzadas": inf["cruzadas"], "estaticos": inf["estaticos"], "sondeos": inf["sondeos"], "con_tiempo": con_tiempo,
        "rutas": rutas, "sin_ruta": inf["sin_ruta"]});
    for p in &ps {
        let id = p["pieza"].as_str().unwrap_or("");
        if p["con_tiempo"].as_u64().unwrap_or(0) > 0 {
            let nueva = json!({"pieza": id, "p50_ms": p["p50_ms"], "p95_ms": p["p95_ms"], "max_ms": p["max_ms"],
                "muestras": p["con_tiempo"], "fuente": "registro", "cuando": cuando, "como": como, "trafico": p["punta_rps"]});
            crate::evidencias::medir_si(m["mediciones"].as_array_mut().unwrap(), nueva, None, |x| x["fuente"] == "registro" && x["de"].is_null());
            n += 1;
        }
        if let (Some(r), Some(pz)) = (p["punta_rps"].as_f64(), m["piezas"].as_array_mut().and_then(|v| v.iter_mut().find(|x| x["id"] == id))) {
            if !pz["carga"].is_object() {
                pz["carga"] = json!({"unidad": "peticiones/s"});
            }
            pz["carga"]["trafico"] = json!(r);
            pz["carga"]["como"] = json!(format!("Tráfico del minuto punta en el {}", como.trim_end_matches('.').replacen("Registro", "registro", 1)));
            pz["carga"]["cuando"] = json!(cuando);
        }
    }
    n
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn entiende_nginx_caddy_y_json() {
        let a = linea(r#"10.0.0.1 [16/Dec/2026:10:00:05 +0100] "GET /api/punches/12/?x=1 HTTP/1.1" 200 512 rt=0.084 urt=0.080 "Mozilla""#).unwrap();
        assert_eq!((a.metodo.as_str(), a.ruta.as_str(), a.estado), ("GET", "/api/punches/12/?x=1", 200));
        assert_eq!(a.ms, Some(84.0));
        assert_eq!(texto(a.cuando.unwrap()), "2026-12-16 09:00 UTC");
        let b = linea(r#"1.2.3.4 - - [01/Jan/2027:00:00:00 +0000] "POST /login HTTP/2.0" 502 0 "-" "curl" 1.250"#).unwrap();
        assert_eq!((b.estado, b.ms), (502, Some(1250.0)));
        let c = linea(r#"{"ts":1797400000.5,"request":{"method":"GET","uri":"/api/x"},"status":404,"duration":0.002}"#).unwrap();
        assert_eq!((c.estado, c.ms, c.cuando), (404, Some(2.0), Some(1797400000)));
        assert!(linea("basura").is_none());
    }

    #[test]
    fn cruza_con_rutas_y_piezas() {
        let dir = std::env::temp_dir().join(format!("pactocode-registro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("api")).unwrap();
        std::fs::write(dir.join("api/main.rs"), "Router::new().route(\"/api/items/{id}\", get(a)).route(\"/api/items\", get(b)).route(\"/api/salud\", get(c));\n").unwrap();
        let fs = crate::detectar::recorrer(&dir);
        let mut log = String::new();
        for i in 0..20 {
            log += &format!("x [16/Dec/2026:10:00:{:02} +0000] \"GET /api/items/{i} HTTP/1.1\" {} 1 rt=0.{:03}\n", i, if i == 7 { 500 } else { 200 }, 10 + i);
        }
        log += "x [16/Dec/2026:10:01:00 +0000] \"GET /favicon.ico HTTP/1.1\" 200 1 rt=0.001\n";
        log += "x [16/Dec/2026:10:01:00 +0000] \"GET /wp-login.php HTTP/1.1\" 404 1 rt=0.001\nx [16/Dec/2026:10:01:00 +0000] \"GET /viejo/cosa HTTP/1.1\" 404 1\n";
        let (ps, malas) = leer(&log);
        assert_eq!((ps.len(), malas), (23, 0));
        let inf = medir(&[(&dir, &fs)], &|f| (f == "api/main.rs").then(|| "api".to_string()), &ps);
        assert_eq!(inf["cruzadas"], 20);
        assert_eq!(inf["estaticos"], 2);
        assert_eq!(inf["sin_ruta"][0], json!(["/viejo/cosa", 1]));
        let p = &inf["piezas"][0];
        assert_eq!((p["pieza"].as_str(), p["n"].as_u64(), p["errores"].as_u64()), (Some("api"), Some(20), Some(1)));
        assert_eq!(p["max_ms"], 29.0);
        let mut m = json!({"piezas": [{"id": "api", "carga": {"capacidad": 50}}], "mediciones": []});
        assert_eq!(aplicar(&mut m, &inf, "acceso.log", "hoy"), 1);
        assert_eq!(m["piezas"][0]["carga"]["capacidad"], 50);
        assert!(m["piezas"][0]["carga"]["trafico"].as_f64().unwrap() > 0.0);
        aplicar(&mut m, &inf, "acceso.log", "hoy");
        assert_eq!(m["mediciones"].as_array().unwrap().len(), 1, "sustituye, no acumula");
        assert_eq!(m["mediciones"][0]["antes"][0]["p95_ms"], m["mediciones"][0]["p95_ms"], "la vieja queda en antes");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
