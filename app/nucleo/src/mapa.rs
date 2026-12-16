//! El modelo como mapa compacto para una IA: en vez de leer cientos de ficheros para orientarse, la IA lee unas
//! decenas de líneas con las piezas, quién habla con quién, dónde está cada cosa (fichero:línea) y qué problemas hay.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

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

struct Vista<'a> {
    by: HashMap<&'a str, &'a Value>,
    visibles: HashSet<&'a str>,
}

impl<'a> Vista<'a> {
    fn nueva(m: &'a Value, nivel: u64) -> Self {
        let by: HashMap<&str, &Value> = lista(m, "piezas").iter().map(|p| (s(p, "id"), p)).collect();
        let visibles = lista(m, "piezas").iter().filter(|p| p["nivel"].as_u64().unwrap_or(1) <= nivel).map(|p| s(p, "id")).collect();
        Vista { by, visibles }
    }

    /// La pieza visible que representa a `id`: ella misma o su antepasado visible más cercano.
    fn mapear(&self, id: &'a str) -> Option<&'a str> {
        let mut x = id;
        for _ in 0..32 {
            if self.visibles.contains(x) {
                return Some(x);
            }
            x = self.by.get(x).map(|p| s(p, "padre")).filter(|p| !p.is_empty())?;
        }
        None
    }

    fn desciende(&self, id: &str, de: &str) -> bool {
        let mut x = id;
        for _ in 0..32 {
            if x == de {
                return true;
            }
            match self.by.get(x).map(|p| s(p, "padre")).filter(|p| !p.is_empty()) {
                Some(p) => x = p,
                None => return false,
            }
        }
        false
    }
}

/// El nivel que conviene si no se pide uno: el más detallado que deje ver como mucho 60 piezas (como la pantalla). Así un sistema con
/// pocas piezas arriba y muchas dentro (todo en dos carpetas) no se queda en tres líneas.
pub fn nivel_util(m: &Value) -> u64 {
    let n = |nv: u64| lista(m, "piezas").iter().filter(|p| p["nivel"].as_u64().unwrap_or(1) <= nv).count();
    (1..=3).rev().find(|nv| n(*nv) <= 60).unwrap_or(1)
}

/// El mapa en texto. `nivel` 1, 2 o 3 (más detalle cuanto más alto). Con `foco`, solo esa pieza, lo que tiene dentro,
/// sus vecinas y lo que les afecta.
pub fn mapa(m: &Value, nivel: u64, foco: Option<&str>) -> String {
    let v = Vista::nueva(m, if foco.is_some() { 3 } else { nivel });
    let sis = &m["sistema"];
    let mut o = String::new();
    let _ = writeln!(o, "# {} ({})\n{}", s(sis, "nombre"), s(sis, "id"), s(sis, "que"));
    if let Some(r) = sis["fuente"]["ruta"].as_str() {
        let _ = writeln!(o, "Código en: {r} (las rutas de abajo cuelgan de ahí)");
    }
    // Qué piezas entran.
    let dentro: HashSet<&str> = match foco {
        Some(f) => {
            let mut d: HashSet<&str> = v.by.keys().copied().filter(|id| v.desciende(id, f)).collect();
            for c in lista(m, "conexiones") {
                let (a, b) = (s(c, "de"), s(c, "a"));
                if d.contains(a) || d.contains(b) {
                    d.insert(a);
                    d.insert(b);
                }
            }
            d
        }
        None => v.visibles.clone(),
    };
    let capas: Vec<(&str, &str)> = lista(m, "capas").iter().map(|c| (s(c, "id"), s(c, "nombre"))).collect();
    let _ = writeln!(o, "\n## Piezas (id · tipo · qué hace · dónde)");
    for (cid, cnom) in &capas {
        let ps: Vec<&Value> = lista(m, "piezas").iter().filter(|p| s(p, "capa") == *cid && dentro.contains(s(p, "id"))).collect();
        if ps.is_empty() {
            continue;
        }
        let _ = writeln!(o, "{cnom}:");
        for p in ps {
            let prof = {
                let mut n = 0;
                let mut x = s(p, "padre");
                while !x.is_empty() && n < 8 {
                    n += 1;
                    x = v.by.get(x).map(|q| s(q, "padre")).unwrap_or("");
                }
                n
            };
            let ocultos = lista(m, "piezas").iter().filter(|q| s(q, "padre") == s(p, "id") && !dentro.contains(s(q, "id"))).count();
            let mas = if ocultos > 0 { format!(" (+{ocultos} dentro)") } else { String::new() };
            let que = s(p, "que");
            // Enlace a otro sistema: la IA puede seguirlo con mapa(sistema) sin leer código.
            let enlace = match s(&p["enlace"], "sistema") {
                "" => String::new(),
                sis => format!(" · {} {sis}{}", match s(&p["enlace"], "como") { "" => "lleva a", c => c },
                    match s(&p["enlace"], "pieza") { "" => String::new(), x => format!("/{x}") }),
            };
            let _ = writeln!(o, "{}- {} · {}{}{}{}{}", "  ".repeat(prof + 1), s(p, "id"), s(p, "tipo"),
                if que.is_empty() { String::new() } else { format!(" · {que}") }, mas, enlace, donde(p));
        }
    }
    // Conexiones, agrupadas por las piezas visibles.
    let mut vistas: Vec<String> = Vec::new();
    let mut ya: HashSet<String> = HashSet::new();
    for c in lista(m, "conexiones") {
        let (Some(a), Some(b)) = (v.mapear(s(c, "de")), v.mapear(s(c, "a"))) else { continue };
        if a == b || !dentro.contains(a) || !dentro.contains(b) {
            continue;
        }
        let k = format!("{a}>{b}>{}", s(c, "efecto"));
        if !ya.insert(k) {
            continue;
        }
        let lleva = s(c, "lleva");
        vistas.push(format!("- {a} -> {b} · {}{}{}", s(c, "efecto"), if lleva.is_empty() { String::new() } else { format!(" · {lleva}") }, donde(c)));
    }
    if !vistas.is_empty() {
        let _ = writeln!(o, "\n## Conexiones (de -> a · efecto · qué lleva)");
        for l in vistas {
            let _ = writeln!(o, "{l}");
        }
    }
    let toca = |ids: &[&str]| foco.is_none() || ids.iter().any(|x| dentro.contains(x));
    let recs: Vec<String> = lista(m, "recorridos").iter().filter_map(|r| {
        let pasos = lista(r, "pasos");
        let ids: Vec<&str> = pasos.iter().flat_map(|p| [s(p, "de"), s(p, "a")]).collect();
        if !toca(&ids) {
            return None;
        }
        let mut cadena: Vec<&str> = Vec::new();
        for p in pasos {
            for x in [s(p, "de"), s(p, "a")] {
                let x = v.mapear(x).unwrap_or(x);
                if cadena.last() != Some(&x) {
                    cadena.push(x);
                }
            }
        }
        Some(format!("- {} · {}: {}", s(r, "id"), s(r, "nombre"), cadena.join(" → ")))
    }).collect();
    if !recs.is_empty() {
        let _ = writeln!(o, "\n## Recorridos");
        o.push_str(&recs.join("\n"));
        o.push('\n');
    }
    let datos: Vec<String> = lista(m, "datos").iter().filter(|d| {
        let ids: Vec<&str> = lista(d, "donde").iter().filter_map(Value::as_str).collect();
        toca(&ids)
    }).map(|d| {
        let en: Vec<&str> = lista(d, "donde").iter().filter_map(Value::as_str).collect();
        format!("- {}{} · en {}", s(d, "nombre"), if d["sensible"] == true { " (personal o secreto)" } else { "" }, en.join(", "))
    }).collect();
    if !datos.is_empty() {
        let _ = writeln!(o, "\n## Datos\n{}", datos.join("\n"));
    }
    let proms: Vec<String> = lista(m, "promesas").iter().map(|p| format!("- [{}] {}", s(p, "estado"), s(p, "frase"))).collect();
    if !proms.is_empty() && foco.is_none() {
        let _ = writeln!(o, "\n## Promesas\n{}", proms.join("\n"));
    }
    let halls: Vec<String> = lista(m, "hallazgos").iter().filter(|h| !matches!(s(h, "estado"), "arreglado" | "aceptado")).filter(|h| {
        let ids: Vec<&str> = lista(h, "piezas").iter().filter_map(Value::as_str).collect();
        toca(&ids)
    }).map(|h| {
        let ids: Vec<&str> = lista(h, "piezas").iter().filter_map(Value::as_str).collect();
        format!("- [{} {}{}] {}{}{}", s(h, "gravedad"), s(h, "tipo"), if h["verificado"] == true { "" } else { ", sin comprobar" }, s(h, "frase"),
            if ids.is_empty() { String::new() } else { format!(" · piezas: {}", ids.join(", ")) }, donde(h))
    }).collect();
    if !halls.is_empty() {
        let _ = writeln!(o, "\n## Problemas abiertos\n{}", halls.join("\n"));
    }
    if foco.is_none() {
        let ocultas = lista(m, "piezas").len() - dentro.len();
        if ocultas > 0 {
            let _ = writeln!(o, "\n({ocultas} piezas más en niveles con más detalle: pide nivel 3 o una pieza concreta.)");
        }
    }
    o
}

/// Qué se rompe si se toca una pieza: quién depende de ella (hasta dos saltos), qué recorridos, pantallas y datos la
/// usan, y qué problemas tiene. Todo con fichero:línea, para ir directo al código que hay que revisar.
pub fn impacto(m: &Value, pieza: &str) -> String {
    let v = Vista::nueva(m, 3);
    let Some(p) = v.by.get(pieza) else { return format!("No hay ninguna pieza '{pieza}'. Usa mapa o buscar.") };
    let dentro: HashSet<&str> = v.by.keys().copied().filter(|id| v.desciende(id, pieza)).collect();
    let mut o = format!("# Si cambias {} ({})\n{}{}\n", s(p, "nombre"), pieza, s(p, "que"), donde(p));
    if dentro.len() > 1 {
        let _ = writeln!(o, "Incluye {} piezas de dentro.", dentro.len() - 1);
    }
    // Quién depende: conexiones que llegan (y quién llega a esas), y lo que usa ella.
    let mut nivel: HashSet<&str> = dentro.clone();
    let mut vistos = dentro.clone();
    for salto in 1..=2 {
        let mut nuevas = Vec::new();
        let mut siguiente = HashSet::new();
        for c in lista(m, "conexiones") {
            let (a, b) = (s(c, "de"), s(c, "a"));
            if nivel.contains(b) && !vistos.contains(a) {
                nuevas.push(format!("- {a} {} {b}{}{}", s(c, "efecto"), if s(c, "lleva").is_empty() { String::new() } else { format!(" ({})", s(c, "lleva")) }, donde(c)));
                siguiente.insert(a);
            }
        }
        if !nuevas.is_empty() {
            let _ = writeln!(o, "\n## {}\n{}", if salto == 1 { "Dependen de ella directamente" } else { "Y de esas, dependen" }, nuevas.join("\n"));
        }
        vistos.extend(siguiente.iter().copied());
        nivel = siguiente;
    }
    let usa: Vec<String> = lista(m, "conexiones").iter().filter(|c| dentro.contains(s(c, "de")) && !dentro.contains(s(c, "a")))
        .map(|c| format!("- {} {}{}", s(c, "efecto"), s(c, "a"), donde(c))).collect();
    if !usa.is_empty() {
        let _ = writeln!(o, "\n## Ella usa (si cambias cómo los llama)\n{}", usa.join("\n"));
    }
    let recs: Vec<String> = lista(m, "recorridos").iter().filter_map(|r| {
        let pasos: Vec<usize> = lista(r, "pasos").iter().enumerate()
            .filter(|(_, x)| dentro.contains(s(x, "de")) || dentro.contains(s(x, "a"))).map(|(i, _)| i + 1).collect();
        (!pasos.is_empty()).then(|| format!("- {} · {} (pasos {})", s(r, "id"), s(r, "nombre"), pasos.iter().map(usize::to_string).collect::<Vec<_>>().join(", ")))
    }).collect();
    if !recs.is_empty() {
        let _ = writeln!(o, "\n## Recorridos que pasan por ella (pruébalos)\n{}", recs.join("\n"));
    }
    let pants: Vec<String> = lista(m, "pantallas").iter().flat_map(|pt| {
        let mut l = Vec::new();
        if dentro.contains(s(pt, "pieza")) {
            l.push(format!("- pantalla {} entera", s(pt, "nombre")));
        }
        for z in lista(pt, "zonas") {
            let toca = lista(z, "piezas").iter().filter_map(Value::as_str).any(|x| dentro.contains(x))
                || lista(m, "recorridos").iter().any(|r| s(r, "id") == s(z, "recorrido") && lista(r, "pasos").iter().any(|x| dentro.contains(s(x, "de")) || dentro.contains(s(x, "a"))));
            if toca {
                l.push(format!("- pantalla {}: {}", s(pt, "nombre"), s(z, "nombre")));
            }
        }
        l
    }).collect();
    if !pants.is_empty() {
        let _ = writeln!(o, "\n## Lo que nota quien usa la aplicación\n{}", pants.join("\n"));
    }
    let datos: Vec<String> = lista(m, "datos").iter().filter(|d| lista(d, "donde").iter().filter_map(Value::as_str).any(|x| dentro.contains(x)))
        .map(|d| format!("- {}{}", s(d, "nombre"), if d["sensible"] == true { " (personal o secreto: cuidado)" } else { "" })).collect();
    if !datos.is_empty() {
        let _ = writeln!(o, "\n## Datos que guarda\n{}", datos.join("\n"));
    }
    let halls: Vec<String> = lista(m, "hallazgos").iter().filter(|h| !matches!(s(h, "estado"), "arreglado" | "aceptado"))
        .filter(|h| lista(h, "piezas").iter().filter_map(Value::as_str).any(|x| dentro.contains(x)))
        .map(|h| format!("- [{} {}] {}{}", s(h, "gravedad"), s(h, "tipo"), s(h, "frase"), donde(h))).collect();
    if !halls.is_empty() {
        let _ = writeln!(o, "\n## Problemas abiertos aquí (aprovecha)\n{}", halls.join("\n"));
    }
    let meds: Vec<String> = lista(m, "mediciones").iter().filter(|x| [s(x, "de"), s(x, "a"), s(x, "pieza")].iter().any(|y| dentro.contains(y)))
        .map(|x| format!("- {} -> {}: p50 {} ms, p95 {} ms", s(x, "de"), s(x, "a"), x["p50_ms"], x["p95_ms"])).collect();
    if !meds.is_empty() {
        let _ = writeln!(o, "\n## Tiempos medidos (compara después del cambio)\n{}", meds.join("\n"));
    }
    o
}

/// Busca un texto en piezas, conexiones, datos, recorridos y problemas, y dice dónde está.
pub fn buscar(m: &Value, texto: &str) -> String {
    let o = coincidencias(m, texto);
    if o.is_empty() {
        format!("Nada sobre \"{texto}\" en el modelo. Puede que esa parte aún no esté estudiada.")
    } else {
        o.into_iter().take(60).map(|(_, l)| l).collect::<Vec<_>>().join("\n")
    }
}

/// Lo que encuentra `buscar`, con su nota: 0 se llama así, 1 empieza así, 2 lo contiene en el nombre o el id, 3 solo lo
/// menciona (descripción, pasos, lo que lleva). De más a menos parecido; a igual nota, en el orden del modelo.
pub fn coincidencias(m: &Value, texto: &str) -> Vec<(u8, String)> {
    let t = texto.to_lowercase();
    let nota = |nombre: &[&str], resto: &[&str]| -> Option<u8> {
        let ns: Vec<String> = nombre.iter().map(|x| x.to_lowercase()).collect();
        if ns.iter().any(|n| *n == t) { Some(0) }
        else if ns.iter().any(|n| n.starts_with(&t)) { Some(1) }
        else if ns.iter().any(|n| n.contains(&t)) { Some(2) }
        else if resto.iter().any(|x| x.to_lowercase().contains(&t)) { Some(3) }
        else { None }
    };
    let mut o = Vec::new();
    for p in lista(m, "piezas") {
        if let Some(n) = nota(&[s(p, "id"), s(p, "nombre")], &[s(p, "que")]) {
            o.push((n, format!("pieza {} ({}) · {}{}", s(p, "id"), s(p, "nombre"), s(p, "que"), donde(p))));
        }
    }
    for r in lista(m, "recorridos") {
        if let Some(n) = nota(&[s(r, "id"), s(r, "nombre")], &[]) {
            o.push((n, format!("recorrido {} · {} ({} pasos)", s(r, "id"), s(r, "nombre"), lista(r, "pasos").len())));
        }
    }
    for d in lista(m, "datos") {
        if let Some(n) = nota(&[s(d, "id"), s(d, "nombre")], &[s(d, "que")]) {
            o.push((n, format!("dato {} · {}", s(d, "nombre"), s(d, "que"))));
        }
    }
    for h in lista(m, "hallazgos") {
        if let Some(n) = nota(&[], &[s(h, "frase"), s(h, "tipo")]) {
            let cerrado = match s(h, "estado") { "arreglado" => " (ya arreglado)", "aceptado" => " (aceptado así)", _ => "" };
            o.push((n.min(2), format!("problema [{}]{cerrado} {}{}", s(h, "gravedad"), s(h, "frase"), donde(h))));
        }
    }
    for c in lista(m, "conexiones") {
        if let Some(n) = nota(&[], &[s(c, "lleva"), s(c, "efecto"), s(c, "protocolo")]) {
            o.push((n, format!("conexión {} -> {} · {}{}", s(c, "de"), s(c, "a"), s(c, "lleva"), donde(c))));
        }
    }
    for r in lista(m, "recorridos") {
        for (i, p) in lista(r, "pasos").iter().enumerate() {
            if let Some(n) = nota(&[], &[s(p, "s"), s(p, "m"), s(p, "av"), s(p, "lleva")]) {
                o.push((n, format!("recorrido {} paso {} · {} -> {} · {}{}", s(r, "id"), i + 1, s(p, "de"), s(p, "a"),
                    if s(p, "m").is_empty() { s(p, "s") } else { s(p, "m") }, donde(p))));
            }
        }
    }
    o.sort_by_key(|x| x.0);
    o
}

/// Cuántos tokens costaría leer los ficheros que cita el modelo (unos 4 caracteres por token).
pub fn tokens_de_ficheros(m: &Value) -> Option<(usize, usize)> {
    let raiz = std::path::PathBuf::from(m["sistema"]["fuente"]["ruta"].as_str()?);
    let mut rutas = std::collections::HashSet::new();
    fn juntar(v: &Value, r: &mut std::collections::HashSet<String>) {
        match v {
            Value::Object(o) => {
                if let Some(Value::String(x)) = o.get("ruta") {
                    r.insert(x.clone());
                }
                o.values().for_each(|x| juntar(x, r));
            }
            Value::Array(a) => a.iter().for_each(|x| juntar(x, r)),
            _ => {}
        }
    }
    juntar(m, &mut rutas);
    let bytes: u64 = rutas.iter().filter_map(|r| std::fs::metadata(raiz.join(r)).ok()).filter(|x| x.is_file()).map(|x| x.len()).sum();
    Some((rutas.len(), (bytes / 4) as usize))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use serde_json::json;

    fn modelo() -> Value {
        json!({"sistema": {"id": "x", "nombre": "X", "que": "Prueba"},
            "capas": [{"id": "c", "nombre": "Capa"}],
            "piezas": [{"id": "api", "tipo": "api", "capa": "c", "nivel": 1, "que": "Atiende", "codigo": [{"ruta": "a.py", "linea": 3}]},
                       {"id": "fichar", "tipo": "modulo", "capa": "c", "nivel": 2, "padre": "api", "que": "Ficha"},
                       {"id": "db", "tipo": "db", "capa": "c", "nivel": 1}],
            "conexiones": [{"de": "fichar", "a": "db", "efecto": "db.write", "lleva": "fichaje"}],
            "hallazgos": [{"tipo": "seguridad", "gravedad": "alta", "frase": "Sin permiso", "piezas": ["fichar"]}]})
    }

    #[test]
    fn elige_el_nivel_que_cabe() {
        let pz = |n: usize, nivel: u64| (0..n).map(|i| json!({"id": format!("p{nivel}-{i}"), "nivel": nivel})).collect::<Vec<_>>();
        let con = |a: Vec<Value>| json!({"piezas": a});
        // Pocas piezas: se ve todo.
        assert_eq!(nivel_util(&con([pz(3, 1), pz(20, 2), pz(30, 3)].concat())), 3);
        // Muchas dentro: el nivel 2 cabe, el 3 no.
        assert_eq!(nivel_util(&con([pz(3, 1), pz(40, 2), pz(200, 3)].concat())), 2);
        // Ni el 1 cabe: el 1 igualmente.
        assert_eq!(nivel_util(&con(pz(90, 1))), 1);
    }

    #[test]
    fn nivel_uno_agrupa_y_avisa() {
        let t = mapa(&modelo(), 1, None);
        assert!(t.contains("- api -> db · db.write · fichaje"), "{t}");
        assert!(t.contains("(+1 dentro)"), "{t}");
        assert!(t.contains("[a.py:3]"), "{t}");
        assert!(t.contains("Sin permiso"), "{t}");
    }

    #[test]
    fn foco_en_una_pieza() {
        let t = mapa(&modelo(), 1, Some("fichar"));
        assert!(t.contains("- fichar -> db"), "{t}");
    }

    #[test]
    fn impacto_ve_quien_depende() {
        let t = impacto(&modelo(), "db");
        assert!(t.contains("Dependen de ella directamente"), "{t}");
        assert!(t.contains("- fichar db.write db"), "{t}");
    }

    #[test]
    fn buscar_encuentra() {
        assert!(buscar(&modelo(), "fichaje").contains("conexión fichar -> db"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buscar_ordena_por_parecido() {
        let m = serde_json::json!({"piezas": [{"id": "api", "nombre": "API", "que": "atiende el botón de fichar"}],
            "recorridos": [{"id": "fichar", "nombre": "Fichar entrada", "pasos": []}],
            "hallazgos": [{"frase": "Fichar no deja asiento", "gravedad": "media", "estado": "arreglado"}]});
        let o = coincidencias(&m, "fichar");
        assert_eq!(o[0].0, 0);
        assert!(o[0].1.starts_with("recorrido fichar"));
        assert!(o.iter().any(|x| x.1.contains("(ya arreglado)")));
        assert!(o.last().unwrap().1.starts_with("pieza api"));
    }
}
