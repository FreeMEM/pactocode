//! Consultas a la base de datos dentro de un bucle (el problema "N+1") en código Django.
//!
//! Lee los ficheros de Python y sigue los bucles `for` por su sangría. Si dentro de uno hay una consulta del ORM
//! (`Modelo.objects.get/filter/create/…`), cada vuelta va a la base de datos: con 1.000 filas son 1.000 viajes. También
//! lo ve en una sola línea (`[X.objects.get(id=i) for i in ids]`). Solo avisa una vez por bucle, en la primera
//! consulta. No juzga si el bucle es corto: eso lo decide quien lo lea.

use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn consulta() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\b[A-Z]\w*\.objects\.(get|filter|exclude|create|get_or_create|update_or_create|count|exists|first|last|aggregate|values|values_list|all|update|delete)\(").unwrap())
}

fn bucle() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\s*(?:async\s+)?for\s+.+\s+in\s+.+:\s*(?:#.*)?$").unwrap())
}

fn en_comprension() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"[\[({].*\.objects\.\w+\(.*\bfor\s+\w+(?:\s*,\s*\w+)*\s+in\b").unwrap())
}

fn sangria(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// Líneas (1, 2, …) de `texto` donde hay una consulta dentro de un bucle, con la línea de su bucle.
pub fn en_bucles(texto: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    // Pila de bucles abiertos: (sangría, línea, ya avisado).
    let mut pila: Vec<(usize, usize, bool)> = Vec::new();
    for (i, l) in texto.lines().enumerate() {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let s = sangria(l);
        while pila.last().is_some_and(|b| s <= b.0) {
            pila.pop();
        }
        if consulta().is_match(l) {
            if let Some(b) = pila.iter_mut().find(|b| !b.2) {
                b.2 = true;
                out.push((i + 1, b.1));
            } else if pila.is_empty() && en_comprension().is_match(l) {
                out.push((i + 1, i + 1));
            }
        }
        if bucle().is_match(l) {
            pila.push((s, i + 1, pila.iter().any(|b| b.2)));
        }
    }
    out
}

pub fn revisar(raiz: &Path, ficheros: &[PathBuf], pieza_de: &dyn Fn(&str) -> Option<String>) -> Vec<Value> {
    let mut por_pieza: BTreeMap<String, Vec<(String, usize, bool)>> = BTreeMap::new();
    for f in ficheros {
        if f.extension().is_none_or(|x| x != "py") {
            continue;
        }
        let rel = f.strip_prefix(raiz).unwrap_or(f).to_string_lossy().replace('\\', "/");
        let nombre = rel.rsplit('/').next().unwrap_or("");
        if rel.contains("/tests/") || rel.contains("/migrations/") || rel.contains("/management/") || nombre.starts_with("test") || nombre == "conftest.py" {
            continue;
        }
        let Ok(t) = std::fs::read_to_string(f) else { continue };
        if !t.contains(".objects.") {
            continue;
        }
        let lineas: Vec<&str> = t.lines().collect();
        for (linea, b) in en_bucles(&t) {
            // Si el bucle recorre otra consulta, es el N+1 de libro: una consulta y luego una más por fila.
            let cabeza = lineas.get(b - 1).copied().unwrap_or("");
            let seguro = b != linea && (cabeza.contains(".objects.") || cabeza.contains(".filter(") || cabeza.contains(".all()") || cabeza.contains("_set."));
            por_pieza.entry(pieza_de(&rel).unwrap_or_default()).or_default().push((rel.clone(), linea, seguro));
        }
    }
    let mut h = Vec::new();
    for (pieza, mut sitios) in por_pieza {
        sitios.sort_by_key(|x| !x.2);
        let n = sitios.len();
        let seguros = sitios.iter().filter(|x| x.2).count();
        let mut ficheros: Vec<&str> = sitios.iter().map(|x| x.0.as_str()).collect();
        ficheros.sort();
        ficheros.dedup();
        let donde = if ficheros.len() == 1 { ficheros[0].to_string() } else { format!("{} ficheros", ficheros.len()) };
        let mut frase = if n == 1 {
            format!("Una consulta a la base de datos dentro de un bucle ({donde}): cada vuelta es un viaje a la base de datos.")
        } else {
            format!("{n} consultas a la base de datos dentro de bucles ({donde}): cada vuelta es un viaje a la base de datos.")
        };
        if seguros > 0 {
            frase += &format!(" {} recorre{} el resultado de otra consulta: una más por cada fila (N+1).",
                if seguros == n && n > 1 { "Todas".to_string() } else if seguros == 1 { "Una".to_string() } else { seguros.to_string() },
                if seguros == 1 { "" } else { "n" });
        }
        // El id es de la pieza, no de la frase: la frase cambia con la cuenta y dos piezas pueden contarse igual.
        h.push(json!({"tipo": "rendimiento", "gravedad": if seguros > 0 { "media" } else { "baja" }, "auto": true, "origen": "analisis", "verificado": false,
            "id": format!("consultas-en-bucle:{pieza}"), "frase": frase,
            "piezas": if pieza.is_empty() { vec![] } else { vec![pieza] },
            "codigo": sitios.iter().take(20).map(|(r, l, _)| json!({"ruta": r, "linea": l})).collect::<Vec<_>>(),
            "arreglo": "Si el bucle puede ser largo, traer todo de una vez antes del bucle (filter(id__in=…), select_related, prefetch_related, in_bulk) o escribir en bloque (bulk_create, bulk_update, update)."}));
    }
    h
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ve_consultas_en_bucles() {
        let t = r#"
def a(ids):
    for i in ids:
        x = Persona.objects.get(id=i)
        y = Persona.objects.filter(id=i)
    return [Fichaje.objects.get(id=j) for j in ids]

def b():
    gente = Persona.objects.filter(activa=True)
    for p in gente:
        print(p.nombre)
    Turno.objects.create(x=1)

def c(rows):
    for r in rows:
        for s in r:
            Ausencia.objects.create(s=s)
"#;
        assert_eq!(en_bucles(t), vec![(4, 3), (6, 6), (17, 15)]);
    }
}
