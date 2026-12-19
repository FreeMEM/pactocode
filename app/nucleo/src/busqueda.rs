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
}

fn textos(v: &Value, ks: &[&str]) -> Vec<String> {
    ks.iter().map(|k| s(v, k).to_string()).filter(|x| !x.is_empty()).collect()
}

/// Todo lo que se puede encontrar en un modelo, en el orden del modelo.
pub fn documentos(m: &Value) -> Vec<Doc> {
    let mut o = Vec::new();
    for p in lista(m, "piezas") {
        o.push(Doc { linea: format!("pieza {} ({}) · {}{}", s(p, "id"), s(p, "nombre"), s(p, "que"), donde(p)),
            nombres: textos(p, &["id", "nombre"]), resto: textos(p, &["que", "tipo"]), piezas: vec![s(p, "id").into()], cerrado: false });
    }
    for r in lista(m, "recorridos") {
        let piezas = lista(r, "pasos").iter().flat_map(|p| [s(p, "de").to_string(), s(p, "a").to_string()]).filter(|x| !x.is_empty()).collect();
        o.push(Doc { linea: format!("recorrido {} · {} ({} pasos)", s(r, "id"), s(r, "nombre"), lista(r, "pasos").len()),
            nombres: textos(r, &["id", "nombre"]), resto: vec![], piezas, cerrado: false });
    }
    for d in lista(m, "datos") {
        o.push(Doc { linea: format!("dato {} · {}", s(d, "nombre"), s(d, "que")),
            nombres: textos(d, &["id", "nombre"]), resto: textos(d, &["que", "vida", "sale_fuera"]),
            piezas: lista(d, "donde").iter().chain(lista(d, "ven")).filter_map(Value::as_str).map(String::from).collect(), cerrado: false });
    }
    for h in lista(m, "hallazgos") {
        let estado = s(h, "estado");
        let cerrado = match estado { "arreglado" => " (ya arreglado)", "aceptado" => " (aceptado así)", _ => "" };
        o.push(Doc { linea: format!("problema [{}]{cerrado} {}{}", s(h, "gravedad"), s(h, "frase"), donde(h)),
            nombres: vec![], resto: textos(h, &["frase", "tipo", "arreglo"]),
            piezas: lista(h, "piezas").iter().filter_map(Value::as_str).map(String::from).collect(), cerrado: true });
    }
    for c in lista(m, "conexiones") {
        o.push(Doc { linea: format!("conexión {} -> {} · {}{}", s(c, "de"), s(c, "a"), s(c, "lleva"), donde(c)),
            nombres: vec![], resto: textos(c, &["lleva", "efecto", "protocolo"]),
            piezas: vec![s(c, "de").into(), s(c, "a").into()], cerrado: false });
    }
    for r in lista(m, "recorridos") {
        for (i, p) in lista(r, "pasos").iter().enumerate() {
            o.push(Doc { linea: format!("recorrido {} paso {} · {} -> {} · {}{}", s(r, "id"), i + 1, s(p, "de"), s(p, "a"),
                    if s(p, "m").is_empty() { s(p, "s") } else { s(p, "m") }, donde(p)),
                nombres: vec![], resto: textos(p, &["s", "m", "av", "lleva"]), piezas: vec![s(p, "de").into(), s(p, "a").into()], cerrado: false });
        }
    }
    for c in lista(m, "cambios") {
        o.push(Doc { linea: format!("cambio {} [{}] · {}", s(c, "id"), s(c, "estado"), s(c, "titulo")),
            nombres: textos(c, &["id"]), resto: textos(c, &["titulo"]),
            piezas: c["piezas"].as_object().map(|x| x.keys().cloned().collect()).unwrap_or_default(), cerrado: false });
    }
    for p in lista(m, "promesas") {
        o.push(Doc { linea: format!("promesa {} [{}] · {}", s(p, "id"), s(p, "estado"), s(p, "frase")),
            nombres: textos(p, &["id"]), resto: textos(p, &["frase"]),
            piezas: lista(p, "cumple").iter().filter_map(Value::as_str).map(String::from).collect(), cerrado: false });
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
    const FINALES: &[&str] = &["aciones", "iciones", "amiento", "imiento", "mente", "acion", "icion", "ciones", "cion", "idades",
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

/// Lo que encuentra la búsqueda, con su puntuación de la fusión (más es más parecido), de más a menos parecido.
pub fn resultados(m: &Value, texto: &str) -> Vec<(f64, String)> {
    let docs = documentos(m);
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
        assert_eq!(palabras("fichajeDiario"), vec!["fichaj", "diari"]);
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
    fn recorta_por_tamano() {
        let t = recortar((0..10).map(|i| format!("línea {i}")).collect(), 20, "");
        assert!(t.ends_with("(y 8 más)"), "{t}");
    }
}
