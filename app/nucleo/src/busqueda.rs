//! `buscar` por varios caminos a la vez, juntados por fusión de rangos (idea tomada de Hindsight, sin LLM ni embeddings):
//!
//! - **Frase**: el texto entero en nombres, ids y descripciones, con cuatro notas (se llama así, empieza así, lo
//!   contiene, solo lo menciona). Es el `buscar` de siempre.
//! - **Palabras**: cada palabra por separado, con BM25 sobre todos los textos del modelo, sin tildes ni mayúsculas y con
//!   raíces sencillas en español ("lento" y "lentitud" son la misma).
//!
//! Cada camino da una lista ordenada; cada resultado suma `peso / (60 + puesto)` en cada lista donde sale
//! (*reciprocal rank fusion*). La respuesta se corta por tamaño, no por número de líneas, y dice cuántas se quedaron fuera.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn lista<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn donde(v: &Value) -> String {
    let c = &v["codigo"];
    let c = if c.is_array() { c.get(0).cloned().unwrap_or(Value::Null) } else { c.clone() };
    match (c.get("ruta").and_then(Value::as_str), c.get("linea")) {
        (Some(r), Some(l)) => format!(" [{r}:{l}]"),
        (Some(r), None) => format!(" [{r}]"),
        _ => String::new(),
    }
}

/// Una cosa del modelo que se puede encontrar: cómo se enseña, sus nombres, el resto de su texto y las piezas que toca.
pub struct Doc {
    pub linea: String,
    nombres: Vec<String>,
    resto: Vec<String>,
    /// Piezas que toca (ella misma, los extremos de una conexión, las piezas de un problema…), para el grafo.
    pub piezas: Vec<String>,
    /// Si es un problema cerrado, su nota de frase no baja de 2 (lo que se enseña antes es lo abierto).
    cerrado: bool,
    /// Los ficheros que cita, para saber si cambiaron en unas fechas.
    rutas: Vec<String>,
    /// Las fechas que el propio modelo le pone (AAAA-MM-DD…): pruebas de un problema, mediciones, estado, alertas.
    fechas: Vec<String>,
}

fn rutas(v: &Value) -> Vec<String> {
    match &v["codigo"] {
        Value::Array(a) => a.iter().filter_map(|c| c["ruta"].as_str().map(String::from)).collect(),
        Value::Object(o) => o.get("ruta").and_then(Value::as_str).map(|r| vec![r.to_string()]).unwrap_or_default(),
        _ => vec![],
    }
}

/// Las fechas de una cosa del modelo: `cuando`, `desde`, `fecha`, `estado.cuando` y las de sus `pruebas`.
fn fechas(v: &Value) -> Vec<String> {
    let mut o: Vec<String> = ["cuando", "desde", "fecha"].iter().filter_map(|k| v[*k].as_str().map(String::from)).collect();
    o.extend(v["estado"]["cuando"].as_str().map(String::from));
    o.extend(lista(v, "pruebas").iter().filter_map(|p| p["fecha"].as_str().map(String::from)));
    o
}

fn textos(v: &Value, ks: &[&str]) -> Vec<String> {
    ks.iter().map(|k| s(v, k).to_string()).filter(|x| !x.is_empty()).collect()
}

/// Todo lo que se puede encontrar en un modelo, en el orden del modelo.
pub fn documentos(m: &Value) -> Vec<Doc> {
    let mut o = Vec::new();
    for p in lista(m, "piezas") {
        o.push(Doc { linea: format!("pieza {} ({}) · {}{}", s(p, "id"), s(p, "nombre"), s(p, "que"), donde(p)),
            nombres: textos(p, &["id", "nombre"]), resto: textos(p, &["que", "tipo"]), piezas: vec![s(p, "id").into()], cerrado: false, rutas: rutas(p), fechas: fechas(p) });
    }
    for r in lista(m, "recorridos") {
        let piezas = lista(r, "pasos").iter().flat_map(|p| [s(p, "de").to_string(), s(p, "a").to_string()]).filter(|x| !x.is_empty()).collect();
        o.push(Doc { linea: format!("recorrido {} · {} ({} pasos)", s(r, "id"), s(r, "nombre"), lista(r, "pasos").len()),
            nombres: textos(r, &["id", "nombre"]), resto: vec![], piezas, cerrado: false, rutas: rutas(r), fechas: fechas(r) });
    }
    for d in lista(m, "datos") {
        o.push(Doc { linea: format!("dato {} · {}", s(d, "nombre"), s(d, "que")),
            nombres: textos(d, &["id", "nombre"]), resto: textos(d, &["que", "vida", "sale_fuera"]),
            piezas: lista(d, "donde").iter().chain(lista(d, "ven")).filter_map(Value::as_str).map(String::from).collect(), cerrado: false, rutas: rutas(d), fechas: fechas(d) });
    }
    for h in lista(m, "hallazgos") {
        let estado = s(h, "estado");
        let cerrado = match estado { "arreglado" => " (ya arreglado)", "aceptado" => " (aceptado así)", _ => "" };
        o.push(Doc { linea: format!("problema [{}]{cerrado} {}{}", s(h, "gravedad"), s(h, "frase"), donde(h)),
            nombres: vec![], resto: textos(h, &["frase", "tipo", "arreglo"]),
            piezas: lista(h, "piezas").iter().filter_map(Value::as_str).map(String::from).collect(), cerrado: true, rutas: rutas(h), fechas: fechas(h) });
    }
    for c in lista(m, "conexiones") {
        o.push(Doc { linea: format!("conexión {} -> {} · {}{}", s(c, "de"), s(c, "a"), s(c, "lleva"), donde(c)),
            nombres: vec![], resto: textos(c, &["lleva", "efecto", "protocolo"]),
            piezas: vec![s(c, "de").into(), s(c, "a").into()], cerrado: false, rutas: rutas(c), fechas: fechas(c) });
    }
    for r in lista(m, "recorridos") {
        for (i, p) in lista(r, "pasos").iter().enumerate() {
            o.push(Doc { linea: format!("recorrido {} paso {} · {} -> {} · {}{}", s(r, "id"), i + 1, s(p, "de"), s(p, "a"),
                    if s(p, "m").is_empty() { s(p, "s") } else { s(p, "m") }, donde(p)),
                nombres: vec![], resto: textos(p, &["s", "m", "av", "lleva"]), piezas: vec![s(p, "de").into(), s(p, "a").into()], cerrado: false, rutas: rutas(p), fechas: fechas(p) });
        }
    }
    for c in lista(m, "cambios") {
        o.push(Doc { linea: format!("cambio {} [{}] · {}", s(c, "id"), s(c, "estado"), s(c, "titulo")),
            nombres: textos(c, &["id"]), resto: textos(c, &["titulo"]),
            piezas: c["piezas"].as_object().map(|x| x.keys().cloned().collect()).unwrap_or_default(), cerrado: false, rutas: rutas(c), fechas: fechas(c) });
    }
    for x in lista(m, "mediciones") {
        let tramo = if s(x, "pieza").is_empty() { format!("{} -> {}", s(x, "de"), s(x, "a")) } else { s(x, "pieza").to_string() };
        o.push(Doc { linea: format!("medición {tramo} · p50 {} ms, p95 {} ms ({})", x["p50_ms"], x["p95_ms"], s(x, "fuente")),
            nombres: vec![], resto: textos(x, &["como", "fuente"]),
            piezas: ["de", "a", "pieza"].iter().map(|k| s(x, k).to_string()).filter(|y| !y.is_empty()).collect(), cerrado: false,
            rutas: vec![], fechas: fechas(x) });
    }
    for a in lista(m, "alertas") {
        o.push(Doc { linea: format!("alerta {} [{}] · {}", s(a, "nombre"), s(a, "estado"), s(a, "que")),
            nombres: textos(a, &["id", "nombre"]), resto: textos(a, &["que", "accion", "area"]),
            piezas: lista(a, "piezas").iter().filter_map(Value::as_str).map(String::from).collect(), cerrado: false,
            rutas: rutas(a), fechas: fechas(a) });
    }
    for p in lista(m, "promesas") {
        o.push(Doc { linea: format!("promesa {} [{}] · {}", s(p, "id"), s(p, "estado"), s(p, "frase")),
            nombres: textos(p, &["id"]), resto: textos(p, &["frase"]),
            piezas: lista(p, "cumple").iter().filter_map(Value::as_str).map(String::from).collect(), cerrado: false, rutas: rutas(p), fechas: fechas(p) });
    }
    o
}

/// Minúsculas y sin tildes.
fn plano(t: &str) -> String {
    t.chars().flat_map(char::to_lowercase).map(|c| match c {
        'á' | 'à' | 'ä' | 'â' => 'a', 'é' | 'è' | 'ë' | 'ê' => 'e', 'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o', 'ú' | 'ù' | 'ü' | 'û' => 'u', c => c,
    }).collect()
}

/// Palabras que no dicen nada al buscar.
const VACIAS: &[&str] = &["el", "la", "los", "las", "un", "una", "unos", "unas", "de", "del", "al", "a", "en", "y", "o", "que",
    "con", "por", "para", "se", "su", "sus", "lo", "es", "no", "si", "como", "donde", "cuando", "the", "of", "to", "and", "in"];

/// Raíz sencilla en español: quita la terminación más larga que deje al menos 4 letras ("lentitud", "lento" → "lent").
fn raiz(p: &str) -> String {
    const FINALES: &[&str] = &["aciones", "iciones", "amiento", "imiento", "ajes", "aje", "mente", "acion", "icion", "ciones", "cion", "idades",
        "idad", "itud", "ables", "ibles", "able", "ible", "ador", "adora", "adores", "ando", "iendo", "ados", "idos", "adas",
        "idas", "ado", "ido", "ada", "ida", "ar", "er", "ir", "es", "os", "as", "s", "o", "a", "e"];
    for f in FINALES {
        if let Some(r) = p.strip_suffix(f) {
            if r.chars().count() >= 4 { return r.to_string(); }
        }
    }
    p.to_string()
}

/// Las palabras de un texto, ya en raíz: parte por todo lo que no sea letra o cifra, y los nombres de código
/// (`fichajeDiario`, `fichaje_diario`) por sus partes.
pub fn palabras(t: &str) -> Vec<String> {
    let mut separado = String::with_capacity(t.len());
    let mut prev_min = false;
    for c in t.chars() {
        if c.is_uppercase() && prev_min { separado.push(' '); }
        prev_min = c.is_lowercase();
        separado.push(c);
    }
    plano(&separado).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !VACIAS.contains(w)).map(raiz).collect()
}

/// La lista de la frase: (documento, nota 0-3), de más a menos parecido; a igual nota, en el orden del modelo.
fn por_frase(docs: &[Doc], texto: &str) -> Vec<(usize, u8)> {
    let t = texto.to_lowercase();
    let mut o: Vec<(usize, u8)> = docs.iter().enumerate().filter_map(|(i, d)| {
        let ns: Vec<String> = d.nombres.iter().map(|x| x.to_lowercase()).collect();
        let n = if ns.iter().any(|n| *n == t) { 0 }
            else if ns.iter().any(|n| n.starts_with(&t)) { 1 }
            else if ns.iter().any(|n| n.contains(&t)) { 2 }
            else if d.resto.iter().any(|x| x.to_lowercase().contains(&t)) { 3 }
            else { return None };
        Some((i, if d.cerrado { n.max(2) } else { n }))
    }).collect();
    o.sort_by_key(|x| x.1);
    o
}

/// La lista de las palabras: BM25 (k1 1,2; b 0,75) con los nombres contados dos veces.
fn por_palabras(docs: &[Doc], texto: &str) -> Vec<(usize, f64)> {
    let q: Vec<String> = {
        let mut v = palabras(texto);
        let mut vistos = HashSet::new();
        v.retain(|w| vistos.insert(w.clone()));
        v
    };
    if q.is_empty() || docs.is_empty() { return vec![]; }
    let bolsas: Vec<HashMap<String, f64>> = docs.iter().map(|d| {
        let mut b = HashMap::new();
        for n in &d.nombres { for w in palabras(n) { *b.entry(w).or_insert(0.0) += 2.0; } }
        for r in &d.resto { for w in palabras(r) { *b.entry(w).or_insert(0.0) += 1.0; } }
        b
    }).collect();
    let largo: Vec<f64> = bolsas.iter().map(|b| b.values().sum()).collect();
    let medio = (largo.iter().sum::<f64>() / docs.len() as f64).max(1.0);
    let n = docs.len() as f64;
    let idf: HashMap<&String, f64> = q.iter().map(|w| {
        let df = bolsas.iter().filter(|b| b.contains_key(w)).count() as f64;
        (w, ((n - df + 0.5) / (df + 0.5) + 1.0).ln())
    }).collect();
    let mut o: Vec<(usize, f64)> = bolsas.iter().enumerate().filter_map(|(i, b)| {
        let p: f64 = q.iter().filter_map(|w| b.get(w).map(|tf| idf[w] * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * largo[i] / medio)))).sum();
        (p > 0.0).then_some((i, p))
    }).collect();
    o.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    o
}

/// La lista del grafo: las piezas vecinas de las piezas que tocan los cinco mejores resultados, ordenadas por cuántos
/// de ellos las tocan (y por lo bien que salieron). Las que ya salieron no cuentan.
fn por_grafo(m: &Value, docs: &[Doc], punt: &HashMap<usize, f64>) -> Vec<usize> {
    let mut mejores: Vec<(&usize, &f64)> = punt.iter().collect();
    mejores.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
    let mut vecinos: HashMap<&str, HashSet<&str>> = HashMap::new();
    for c in lista(m, "conexiones") {
        let (a, b) = (s(c, "de"), s(c, "a"));
        vecinos.entry(a).or_default().insert(b);
        vecinos.entry(b).or_default().insert(a);
    }
    for p in lista(m, "piezas") {
        let (a, b) = (s(p, "id"), s(p, "padre"));
        if !b.is_empty() {
            vecinos.entry(a).or_default().insert(b);
            vecinos.entry(b).or_default().insert(a);
        }
    }
    let pieza_doc: HashMap<&str, usize> = docs.iter().enumerate()
        .filter(|(_, d)| d.linea.starts_with("pieza ")).map(|(i, d)| (d.piezas[0].as_str(), i)).collect();
    let mut votos: HashMap<usize, f64> = HashMap::new();
    for (i, p) in mejores.iter().take(5) {
        for pz in &docs[**i].piezas {
            for v in vecinos.get(pz.as_str()).into_iter().flatten() {
                if let Some(j) = pieza_doc.get(v) {
                    if !punt.contains_key(j) { *votos.entry(*j).or_insert(0.0) += 1.0 + **p; }
                }
            }
        }
    }
    let mut o: Vec<(usize, f64)> = votos.into_iter().collect();
    o.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    o.into_iter().map(|x| x.0).collect()
}

/// Días desde el 1970-01-01 de una fecha civil (algoritmo de Howard Hinnant).
fn dias(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// La fecha civil de unos días desde 1970-01-01.
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Los días de una fecha que empieza por AAAA-MM-DD.
pub fn dia(t: &str) -> Option<i64> {
    let b = t.get(..10)?;
    let p: Vec<i64> = b.split('-').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    (p.len() == 3 && (1..=12).contains(&p[1]) && (1..=31).contains(&p[2])).then(|| dias(p[0], p[1], p[2]))
}

/// AAAA-MM-DD de unos días desde 1970-01-01.
pub fn fecha(z: i64) -> String {
    let (y, m, d) = civil(z);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Hoy en la hora de esta máquina (con `date`), o en UTC si no se puede.
pub fn hoy() -> i64 {
    crate::orden("date").arg("+%F").output().ok().and_then(|o| dia(String::from_utf8_lossy(&o.stdout).trim()))
        .unwrap_or_else(|| (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) / 86400) as i64)
}

/// Unas fechas, de `desde` a `hasta` (días, las dos incluidas), y cómo se dijeron.
#[derive(Debug, PartialEq)]
pub struct Plazo { pub desde: i64, pub hasta: i64, pub dicho: String }

/// Saca del texto las palabras de tiempo ("hoy", "ayer", "esta semana", "la semana pasada", "este mes", "el mes
/// pasado", "últimos N días", "desde AAAA-MM-DD", una fecha AAAA-MM-DD) y devuelve el plazo y el texto sin ellas.
pub fn plazo(texto: &str, hoy: i64) -> (Option<Plazo>, String) {
    let t = plano(texto);
    let lunes = hoy - (hoy + 3).rem_euclid(7);
    let (y, m, _) = civil(hoy);
    let mes = dias(y, m, 1);
    let mes_antes = if m == 1 { dias(y - 1, 12, 1) } else { dias(y, m - 1, 1) };
    let fijos: [(&str, i64, i64); 9] = [
        ("la semana pasada", lunes - 7, lunes - 1), ("semana pasada", lunes - 7, lunes - 1),
        ("esta semana", lunes, hoy), ("el mes pasado", mes_antes, mes - 1), ("mes pasado", mes_antes, mes - 1),
        ("este mes", mes, hoy), ("anteayer", hoy - 2, hoy - 2), ("ayer", hoy - 1, hoy - 1), ("hoy", hoy, hoy)];
    let palabra = |t: &str, f: &str| -> Option<usize> {
        t.match_indices(f).map(|(i, _)| i).find(|&i| {
            let antes = t[..i].chars().next_back().map_or(true, |c| !c.is_alphanumeric());
            let despues = t[i + f.len()..].chars().next().map_or(true, |c| !c.is_alphanumeric());
            antes && despues
        })
    };
    let quitar = |t: &str, i: usize, n: usize| -> String { format!("{} {}", &t[..i], &t[i + n..]).split_whitespace().collect::<Vec<_>>().join(" ") };
    for (f, a, b) in fijos {
        if let Some(i) = palabra(&t, f) {
            return (Some(Plazo { desde: a, hasta: b, dicho: f.into() }), quitar(&t, i, f.len()));
        }
    }
    let re = regex::Regex::new(r"(?:ultimos|ultimas)\s+(\d+)\s+dias|(desde\s+)?(\d{4}-\d{2}-\d{2})").unwrap();
    if let Some(c) = re.captures(&t) {
        let g = c.get(0).unwrap();
        let p = if let Some(n) = c.get(1) {
            let n: i64 = n.as_str().parse().unwrap_or(7);
            Plazo { desde: hoy - n + 1, hasta: hoy, dicho: g.as_str().into() }
        } else {
            let d = dia(c.get(3).unwrap().as_str());
            match d {
                Some(d) if c.get(2).is_some() => Plazo { desde: d, hasta: hoy, dicho: g.as_str().into() },
                Some(d) => Plazo { desde: d, hasta: d, dicho: g.as_str().into() },
                None => return (None, texto.into()),
            }
        };
        return (Some(p), quitar(&t, g.start(), g.len()));
    }
    (None, texto.into())
}

/// Un commit que tocó un fichero: fecha AAAA-MM-DD, commit corto y asunto.
#[derive(Clone, Debug)]
pub struct Toque { pub fecha: String, pub commit: String, pub asunto: String }

/// Qué ficheros cambiaron en git en un plazo, en las carpetas del sistema (`fuente.ruta` y `fuente.junto`), con el
/// último commit que tocó cada uno. Rutas relativas a cada carpeta. Solo lee (`git log`).
pub fn cambios_git(m: &Value, p: &Plazo) -> HashMap<String, Toque> {
    let f = &m["sistema"]["fuente"];
    let carpetas: Vec<&str> = f["ruta"].as_str().into_iter().chain(lista(f, "junto").iter().filter_map(Value::as_str)).collect();
    let mut o: HashMap<String, Toque> = HashMap::new();
    for c in carpetas {
        let out = crate::orden("git").arg("-C").arg(c).args(["log", "--relative", "--name-only", "--format=\x01%cs %h %s",
            &format!("--since={} 00:00", fecha(p.desde)), &format!("--until={} 23:59:59", fecha(p.hasta))]).output();
        let Ok(out) = out else { continue };
        if !out.status.success() { continue }
        let mut actual: Option<Toque> = None;
        for l in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(cab) = l.strip_prefix('\x01') {
                let mut it = cab.splitn(3, ' ');
                actual = Some(Toque { fecha: it.next().unwrap_or("").into(), commit: it.next().unwrap_or("").into(), asunto: it.next().unwrap_or("").into() });
            } else if !l.trim().is_empty() {
                // git log va del más nuevo al más viejo: el primero que se ve es el último cambio.
                if let Some(t) = &actual { o.entry(l.trim().to_string()).or_insert_with(|| t.clone()); }
            }
        }
    }
    o
}

/// ¿Cuál de los ficheros cambiados es esta cita? La cita puede llevar delante el nombre de la carpeta (`prefijo`).
fn toque_de<'a>(ruta: &str, cambios: &'a HashMap<String, Toque>) -> Option<&'a Toque> {
    cambios.get(ruta).or_else(|| cambios.iter().find(|(k, _)| ruta.ends_with(&format!("/{k}")) || k.ends_with(&format!("/{ruta}"))).map(|x| x.1))
}

/// Lo que encuentra la búsqueda, con su puntuación de la fusión (más es más parecido), de más a menos parecido.
pub fn resultados(m: &Value, texto: &str) -> Vec<(f64, String)> {
    resultados_con(m, texto, hoy(), &cambios_git)
}

/// Como `resultados`, con el día de hoy y la manera de preguntar a git dados (para probarlo sin reloj ni repositorio).
/// Si el texto habla de tiempo ("qué cambió en el login esta semana"), solo quedan las cosas con una fecha del modelo
/// en ese plazo o que citan un fichero que cambió entonces, y cada una dice cuándo y en qué commit.
pub fn resultados_con(m: &Value, texto: &str, hoy: i64, git: &dyn Fn(&Value, &Plazo) -> HashMap<String, Toque>) -> Vec<(f64, String)> {
    let (pl, resto) = plazo(texto, hoy);
    let Some(pl) = pl else { return por_texto(m, documentos(m), texto) };
    let cambios = git(m, &pl);
    let mut docs = Vec::new();
    for mut d in documentos(m) {
        let por_fecha = d.fechas.iter().filter_map(|f| dia(f).map(|x| (x, f))).filter(|(x, _)| (pl.desde..=pl.hasta).contains(x))
            .max_by_key(|x| x.0).map(|(_, f)| f.get(..10).unwrap_or(f).to_string());
        let por_git = d.rutas.iter().filter_map(|r| toque_de(r, &cambios)).max_by(|a, b| a.fecha.cmp(&b.fecha));
        let (nota, cuando) = match (por_fecha, por_git) {
            (_, Some(t)) => (format!(" · cambió el {} ({} «{}»)", t.fecha, t.commit, t.asunto), t.fecha.clone()),
            (Some(f), None) => (format!(" · {f}"), f),
            (None, None) => continue,
        };
        d.linea += &nota;
        docs.push((cuando, d));
    }
    // "Qué ha cambiado", "qué hay de nuevo": con un plazo, esas palabras no buscan nada más.
    const DE_TIEMPO: &[&str] = &["cambi", "camb", "nuev", "pas", "hech", "toc", "hay", "ha", "han"];
    let resto: Vec<String> = palabras(&resto).into_iter().filter(|w| !DE_TIEMPO.contains(&w.as_str())).collect();
    if resto.is_empty() {
        // Sin más texto: todo lo del plazo, lo más reciente primero (a igual fecha, en el orden del modelo).
        docs.sort_by(|a, b| b.0.cmp(&a.0));
        return docs.into_iter().map(|(_, d)| (1.0, d.linea)).collect();
    }
    por_texto(m, docs.into_iter().map(|x| x.1).collect(), &resto.join(" "))
}

fn por_texto(m: &Value, docs: Vec<Doc>, texto: &str) -> Vec<(f64, String)> {
    let mut punt: HashMap<usize, f64> = HashMap::new();
    // La frase entera pesa el doble: quien escribe el nombre exacto de algo lo quiere a eso primero. Las notas
    // empatadas comparten puesto: entre dos que se llaman igual no gana el que sale antes en el modelo.
    let frase = por_frase(&docs, texto);
    for (i, n) in &frase {
        let puesto = frase.iter().position(|x| x.1 == *n).unwrap();
        *punt.entry(*i).or_insert(0.0) += 2.0 / (61.0 + puesto as f64);
    }
    for (puesto, (i, _)) in por_palabras(&docs, texto).into_iter().enumerate() {
        *punt.entry(i).or_insert(0.0) += 1.0 / (61.0 + puesto as f64);
    }
    // Grafo: las piezas a un salto de lo mejor encontrado (por conexiones, o madre e hijas) suben algo, con medio peso,
    // aunque no digan la palabra: buscar "pago" trae también la pasarela a la que llama.
    for (puesto, i) in por_grafo(m, &docs, &punt).into_iter().enumerate() {
        *punt.entry(i).or_insert(0.0) += 0.5 / (61.0 + puesto as f64);
    }
    // Lo que se llama exactamente así va siempre primero, por mucho que otras cosas repitan la palabra.
    for (i, n) in &frase {
        if *n == 0 { *punt.get_mut(i).unwrap() += 1.0; }
    }
    let mut o: Vec<(usize, f64)> = punt.into_iter().collect();
    o.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    o.into_iter().map(|(i, p)| (p, docs[i].linea.clone())).collect()
}

/// Junta líneas hasta `max` caracteres y dice cuántas se quedaron fuera.
pub fn recortar(lineas: Vec<String>, max: usize, pista: &str) -> String {
    let total = lineas.len();
    let mut t = String::new();
    let mut n = 0;
    for l in lineas {
        if !t.is_empty() && t.len() + l.len() + 1 > max { break; }
        if !t.is_empty() { t.push('\n'); }
        t += &l;
        n += 1;
    }
    if n < total { t += &format!("\n(y {} más{pista})", total - n); }
    t
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use serde_json::json;

    #[test]
    fn raices_y_palabras() {
        assert_eq!(palabras("Lentitud"), palabras("lento"));
        assert_eq!(palabras("fichajeDiario"), vec!["fich", "diari"]);
        // El verbo y el sustantivo se encuentran: fichar, fichaje, fichajes, fichado.
        for w in ["fichaje", "fichajes", "fichado", "fichando"] { assert_eq!(palabras(w), palabras("fichar"), "{w}"); }
        assert_eq!(palabras("la sesión de usuarios"), vec!["sesion", "usuari"]);
    }

    #[test]
    fn palabras_sueltas_encuentran_aunque_no_vayan_seguidas() {
        let m = json!({"piezas": [
            {"id": "login", "nombre": "Inicio de sesión", "que": "Comprueba la contraseña"},
            {"id": "pagos", "nombre": "Pagos", "que": "Cobra con tarjeta"}],
            "hallazgos": [{"frase": "El login va muy lento con muchos usuarios", "gravedad": "media", "piezas": ["login"]}]});
        let r = resultados(&m, "lentitud del login");
        assert!(!r.is_empty());
        assert!(r[0].1.starts_with("problema"), "{r:?}");
        assert!(r.iter().all(|x| !x.1.contains("pagos")), "{r:?}");
    }

    #[test]
    fn el_nombre_exacto_va_primero() {
        let m = json!({"piezas": [{"id": "api", "nombre": "API", "que": "atiende el botón de fichar y fichar otra vez"}],
            "recorridos": [{"id": "fichar", "nombre": "Fichar entrada", "pasos": []}]});
        let r = resultados(&m, "fichar");
        assert!(r[0].1.starts_with("recorrido fichar"), "{r:?}");
        let m = json!({"datos": [{"id": "conf", "nombre": "Configuración del nodo", "que": "nodo, nodo y nodo"},
                                 {"id": "nodo", "nombre": "Nodo", "que": "Otra radio"}]});
        assert!(resultados(&m, "nodo")[0].1.starts_with("dato Nodo"));
    }

    #[test]
    fn trae_lo_conectado_detras() {
        let m = json!({"piezas": [
            {"id": "pagos", "nombre": "Pagos", "que": "Cobra los pedidos"},
            {"id": "stripe", "nombre": "Stripe", "tipo": "externo", "que": "Pasarela de tarjetas"},
            {"id": "correo", "nombre": "Correo", "que": "Manda avisos"}],
            "conexiones": [{"de": "pagos", "a": "stripe", "efecto": "net.send", "lleva": "importe"}]});
        let r = resultados(&m, "pagos");
        assert!(r[0].1.starts_with("pieza pagos"), "{r:?}");
        assert!(r.iter().any(|x| x.1.starts_with("pieza stripe")), "{r:?}");
        assert!(r.iter().all(|x| !x.1.starts_with("pieza correo")), "{r:?}");
    }

    #[test]
    fn fechas_y_plazos() {
        let hoy = dia("2026-12-20").unwrap(); // domingo
        assert_eq!(fecha(hoy), "2026-12-20");
        let (p, r) = plazo("qué cambió en el login esta semana", hoy);
        let p = p.unwrap();
        assert_eq!((fecha(p.desde), fecha(p.hasta)), ("2026-12-14".into(), "2026-12-20".into()));
        assert_eq!(r, "que cambio en el login");
        let (p, _) = plazo("la semana pasada", hoy);
        assert_eq!(fecha(p.unwrap().desde), "2026-12-07");
        let (p, _) = plazo("el mes pasado", dia("2026-01-05").unwrap());
        let p = p.unwrap();
        assert_eq!((fecha(p.desde), fecha(p.hasta)), ("2025-12-01".into(), "2025-12-31".into()));
        let (p, r) = plazo("pagos desde 2026-12-01", hoy);
        assert_eq!(fecha(p.unwrap().desde), "2026-12-01");
        assert_eq!(r, "pagos");
        assert!(plazo("hoyo en el disco", hoy).0.is_none());
    }

    #[test]
    fn lo_que_cambio_en_un_plazo() {
        let m = json!({"piezas": [
            {"id": "login", "nombre": "Inicio de sesión", "codigo": [{"ruta": "app/login.py", "linea": 4}]},
            {"id": "pagos", "nombre": "Pagos", "codigo": [{"ruta": "app/pagos.py", "linea": 9}]}],
            "hallazgos": [{"frase": "El login no limita intentos", "gravedad": "alta", "piezas": ["login"],
                           "pruebas": [{"donde": "app/login.py:4", "fecha": "2026-12-15", "quien": "analizar"}]}],
            "mediciones": [{"pieza": "pagos", "p50_ms": 80, "p95_ms": 300, "fuente": "registro", "cuando": "2026-11-02"}]});
        let git = |_: &Value, p: &Plazo| {
            let mut o = HashMap::new();
            if (p.desde..=p.hasta).contains(&dia("2026-12-18").unwrap()) {
                o.insert("login.py".to_string(), Toque { fecha: "2026-12-18".into(), commit: "abc1234".into(), asunto: "Limita intentos".into() });
            }
            o
        };
        let hoy = dia("2026-12-20").unwrap();
        let r = resultados_con(&m, "qué cambió en el login esta semana", hoy, &git);
        assert!(r[0].1.starts_with("pieza login") && r[0].1.contains("cambió el 2026-12-18 (abc1234 «Limita intentos»)"), "{r:?}");
        assert!(r.iter().any(|x| x.1.starts_with("problema") && x.1.ends_with("· 2026-12-15")), "{r:?}");
        assert!(r.iter().all(|x| !x.1.contains("pagos")), "{r:?}");
        let r = resultados_con(&m, "qué ha cambiado esta semana", hoy, &git);
        assert_eq!(r.len(), 2, "{r:?}");
        assert!(r[0].1.starts_with("pieza login"), "{r:?}");
        let r = resultados_con(&m, "el mes pasado", hoy, &git);
        assert_eq!(r.len(), 1);
        assert!(r[0].1.starts_with("medición pagos"), "{r:?}");
    }

    #[test]
    fn recorta_por_tamano() {
        let t = recortar((0..10).map(|i| format!("línea {i}")).collect(), 20, "");
        assert!(t.ends_with("(y 8 más)"), "{t}");
    }
}
