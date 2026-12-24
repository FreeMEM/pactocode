//! Hallazgos que acumulan pruebas (idea tomada de Hindsight). Cada vez que alguien ve un problema (`analizar`, un agente
//! o la persona) se apunta una prueba `{donde, commit, fecha, quien}` en su lista `pruebas`, en vez de un hallazgo
//! repetido. Así la pantalla puede decir "visto 3 veces, la última el 18-12", y se sabe cuándo hay que volver a mirarlo:
//! si el código que cita ha cambiado desde la última vez que se vio, el problema queda "por comprobar".

use crate::busqueda::palabras;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

fn citas(h: &Value) -> Vec<(String, i64)> {
    let l: Vec<&Value> = match &h["codigo"] { Value::Array(a) => a.iter().collect(), o @ Value::Object(_) => vec![o], _ => vec![] };
    l.into_iter().filter_map(|c| Some((c["ruta"].as_str()?.to_string(), c["linea"].as_i64().unwrap_or(1)))).collect()
}

/// ¿Es el mismo problema? La misma frase (sin mayúsculas, tildes ni puntuación), o una cita en el mismo fichero a tres
/// líneas o menos y la mitad de las palabras en común. Dos problemas distintos en la misma línea no se juntan si se
/// cuentan con palabras distintas.
pub fn mismo(a: &Value, b: &Value) -> bool {
    let pa = palabras(a["frase"].as_str().unwrap_or(""));
    let pb = palabras(b["frase"].as_str().unwrap_or(""));
    if !pa.is_empty() && pa == pb {
        return true;
    }
    let cerca = citas(a).iter().any(|(r, l)| citas(b).iter().any(|(r2, l2)| r == r2 && (l - l2).abs() <= 3));
    if !cerca {
        return false;
    }
    let (sa, sb): (HashSet<&String>, HashSet<&String>) = (pa.iter().collect(), pb.iter().collect());
    let comunes = sa.intersection(&sb).count();
    comunes * 2 >= sa.len().max(sb.len()) && comunes > 0
}

/// Apunta que `quien` ha visto el problema hoy en `commit`. Si la última prueba es de quien y el commit mismos, solo
/// cambia su fecha: volver a pasar `analizar` sin que cambie el código no infla la cuenta.
pub fn anotar(h: &mut Value, quien: &str, commit: Option<&str>, hoy: &str) {
    let donde = citas(h).first().map(|(r, l)| format!("{r}:{l}"));
    if !h["pruebas"].is_array() {
        h["pruebas"] = json!([]);
    }
    let p = h["pruebas"].as_array_mut().unwrap();
    if let Some(u) = p.last_mut() {
        if u["quien"] == quien && u["commit"].as_str() == commit {
            u["fecha"] = json!(hoy);
            return;
        }
    }
    let mut n = json!({"fecha": hoy, "quien": quien});
    if let Some(d) = donde { n["donde"] = json!(d); }
    if let Some(c) = commit { n["commit"] = json!(c); }
    p.push(n);
}

/// El commit de ahora de la carpeta del sistema, si es un repositorio de git.
pub fn commit_del(m: &Value) -> Option<String> {
    crate::frescura::commit_actual(Path::new(m["sistema"]["fuente"]["ruta"].as_str()?))
}

/// "Visto 3 veces, la última el 2026-12-18 (analizar)", o nada si no tiene pruebas.
pub fn resumen(h: &Value) -> Option<String> {
    let p = h["pruebas"].as_array().filter(|p| !p.is_empty())?;
    let u = p.last()?;
    let veces = if p.len() == 1 { "visto una vez".to_string() } else { format!("visto {} veces", p.len()) };
    Some(format!("{veces}, la última el {} ({})", u["fecha"].as_str().unwrap_or("?"), u["quien"].as_str().unwrap_or("?")))
}

/// Pone un hallazgo en la lista: si ya hay uno que es el mismo problema, le añade la prueba y los campos nuevos (sin
/// quitar lo que decidió la persona: un problema aceptado sigue aceptado; uno arreglado que vuelve a verse se reabre).
/// Devuelve qué hizo, en palabras.
pub fn poner(lista: &mut Vec<Value>, mut nuevo: Value, commit: Option<&str>, hoy: &str) -> String {
    let quien = nuevo["quien"].as_str().unwrap_or("agente").to_string();
    if let Some(o) = nuevo.as_object_mut() { o.remove("quien"); }
    // Con id, el suyo. Si no, el mismo problema; si hay varios (el análisis da la misma frase a piezas distintas), el de
    // sus mismas piezas.
    let por_id = nuevo["id"].as_str().and_then(|id| lista.iter().position(|h| h["id"].as_str() == Some(id)));
    let iguales: Vec<usize> = (0..lista.len())
        .filter(|&i| nuevo["id"].is_null() || lista[i]["id"].is_null() || lista[i]["id"] == nuevo["id"])
        .filter(|&i| mismo(&lista[i], &nuevo)).collect();
    let elegido = por_id.or_else(|| iguales.iter().copied().find(|&i| nuevo.get("piezas").is_some() && lista[i]["piezas"] == nuevo["piezas"]))
        .or_else(|| iguales.first().copied());
    if let Some(i) = elegido {
        let h = &mut lista[i];
        let estado = h["estado"].clone();
        let pruebas = h["pruebas"].clone();
        let frase_vieja = h["frase"].clone();
        if let (Some(o), Some(n)) = (h.as_object_mut(), nuevo.as_object()) {
            for (k, v) in n {
                if !["estado", "pruebas", "frase"].contains(&k.as_str()) { o.insert(k.clone(), v.clone()); }
            }
        }
        h["pruebas"] = pruebas;
        h["frase"] = frase_vieja;
        let mut nota = String::new();
        if estado == "arreglado" {
            h["estado"] = json!("abierto");
            nota = "; estaba marcado como arreglado y se ha vuelto a ver: vuelve a estar abierto".into();
        } else if !estado.is_null() {
            h["estado"] = estado;
        } else if let Some(e) = nuevo.get("estado") {
            h["estado"] = e.clone();
        }
        anotar(h, &quien, commit, hoy);
        let r = resumen(h).unwrap_or_default();
        return format!("ya estaba apuntado (\"{}\"): añadida la prueba, {r}{nota}", h["frase"].as_str().unwrap_or(""));
    }
    anotar(&mut nuevo, &quien, commit, hoy);
    let f = nuevo["frase"].as_str().unwrap_or("").to_string();
    lista.push(nuevo);
    format!("añadido: hallazgo {f}")
}

/// Las rutas que cita una promesa o una pieza: `codigo`, `cumple` y `pruebas` (objetos `{ruta, linea}` o texto con
/// "fichero:línea" dentro) y `prueba` (texto).
fn rutas_citadas(x: &Value) -> Vec<String> {
    static CITA: OnceLock<Regex> = OnceLock::new();
    let re = CITA.get_or_init(|| Regex::new(r"[A-Za-z0-9_./-]+\.[A-Za-z0-9]+:\d+").unwrap());
    fn de(v: &Value, re: &Regex, o: &mut Vec<String>) {
        match v {
            Value::Array(a) => a.iter().for_each(|y| de(y, re, o)),
            Value::Object(m) => if let Some(r) = m.get("ruta").and_then(Value::as_str) { o.push(r.to_string()) },
            Value::String(t) => o.extend(re.find_iter(t).filter_map(|c| c.as_str().rsplit_once(':').map(|(r, _)| r.to_string()))),
            _ => {}
        }
    }
    let mut o = Vec::new();
    for k in ["codigo", "cumple", "pruebas", "prueba"] { de(&x[k], re, &mut o); }
    o.sort();
    o.dedup();
    o
}

/// Lo que ha cambiado en la carpeta del sistema: lo que no está en git, más lo que cambió desde cada commit que se
/// pregunta (guardado para no repetir `git diff`).
struct Cambios<'a> { dir: &'a Path, sin_guardar: Vec<String>, cache: HashMap<String, Vec<String>> }

impl<'a> Cambios<'a> {
    fn git(dir: &Path, args: &[&str]) -> Option<Vec<String>> {
        let o = crate::orden("git").arg("-C").arg(dir).args(args).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.is_empty()).map(String::from).collect())
    }
    fn de(m: &'a Value) -> Option<Self> {
        let dir = Path::new(m["sistema"]["fuente"]["ruta"].as_str()?);
        if !dir.is_dir() { return None; }
        let sin_guardar = Self::git(dir, &["diff", "--name-only", "--relative", "HEAD"])?;
        Some(Cambios { dir, sin_guardar, cache: HashMap::new() })
    }
    /// ¿Ha cambiado alguna de estas rutas desde `base` (o, sin base, solo lo que no está en git)?
    fn toca(&mut self, rutas: &[String], base: Option<&str>) -> bool {
        let dir = self.dir;
        let desde: &[String] = match base {
            Some(b) => self.cache.entry(b.to_string()).or_insert_with(|| Self::git(dir, &["diff", "--name-only", "--relative", b, "HEAD"]).unwrap_or_default()),
            None => &[],
        };
        let igual = |r: &String, c: &String| c == r || r.ends_with(&format!("/{c}")) || c.ends_with(&format!("/{r}"));
        rutas.iter().any(|r| self.sin_guardar.iter().chain(desde.iter()).any(|c| igual(r, c)))
    }
}

/// Lo que hay que volver a mirar porque su código ha cambiado desde la última vez que alguien lo miró.
#[derive(Default, Debug)]
pub struct Revisar {
    /// Frases de los problemas abiertos.
    pub hallazgos: Vec<String>,
    /// Promesas (su id, o su frase si no tiene), comprobadas o no, cuyo código o prueba ha cambiado.
    pub promesas: Vec<String>,
    /// Mediciones (`clave_medicion`) hechas en un commit anterior al último cambio de su código.
    pub mediciones: Vec<String>,
}

/// Cómo se nombra una medición: su recorrido, "de→a" o su pieza. Lo mismo calcula la pantalla.
pub fn clave_medicion(x: &Value) -> String {
    let s = |k: &str| x[k].as_str().unwrap_or("").to_string();
    if !s("recorrido").is_empty() { s("recorrido") } else if !s("de").is_empty() { format!("{}→{}", s("de"), s("a")) } else { s("pieza") }
}

/// Todo lo que hay que volver a mirar. Los problemas y las promesas se comparan con el commit de su última prueba o
/// comprobación (o, sin ninguna, con `sistema.fuente.commit`); las mediciones, con el commit en que se midieron (las que
/// no lo llevan, de registros y trazas de producción, no se comparan). Lo que aún no está en git cuenta siempre. Solo
/// lee git (`git diff --name-only`).
pub fn revisar(m: &Value) -> Revisar {
    let mut o = Revisar::default();
    let Some(mut c) = Cambios::de(m) else { return o };
    let base_modelo = m["sistema"]["fuente"]["commit"].as_str().filter(|c| !c.is_empty());
    let ultimo = |v: &Value, k: &str| v[k].as_array().and_then(|p| p.iter().rev().find_map(|x| x["commit"].as_str().map(String::from)));
    for h in m["hallazgos"].as_array().into_iter().flatten() {
        if matches!(h["estado"].as_str(), Some("arreglado" | "aceptado")) { continue; }
        let rs: Vec<String> = citas(h).into_iter().map(|x| x.0).collect();
        if rs.is_empty() { continue; }
        let base = ultimo(h, "pruebas");
        if c.toca(&rs, base.as_deref().or(base_modelo)) { o.hallazgos.push(h["frase"].as_str().unwrap_or("").to_string()); }
    }
    for p in m["promesas"].as_array().into_iter().flatten() {
        let rs = rutas_citadas(p);
        if rs.is_empty() { continue; }
        let base = ultimo(p, "comprobaciones");
        if c.toca(&rs, base.as_deref().or(base_modelo)) {
            o.promesas.push(p["id"].as_str().or(p["frase"].as_str()).unwrap_or("").to_string());
        }
    }
    let piezas: HashMap<&str, &Value> = m["piezas"].as_array().into_iter().flatten().filter_map(|p| Some((p["id"].as_str()?, p))).collect();
    for x in m["mediciones"].as_array().into_iter().flatten() {
        let Some(base) = x["commit"].as_str().filter(|c| !c.is_empty()) else { continue };
        let mut rs: Vec<String> = ["de", "a", "pieza"].iter().filter_map(|k| piezas.get(x[*k].as_str()?)).flat_map(|p| rutas_citadas(p)).collect();
        if let Some(r) = m["recorridos"].as_array().into_iter().flatten().find(|r| r["id"] == x["recorrido"] && !x["recorrido"].is_null()) {
            for paso in r["pasos"].as_array().into_iter().flatten() { rs.extend(rutas_citadas(paso)); }
        }
        if !rs.is_empty() && c.toca(&rs, Some(base)) { o.mediciones.push(clave_medicion(x)); }
    }
    o
}

/// Los problemas abiertos cuyo código ha cambiado desde la última vez que se vieron (sus frases). Ver `revisar`.
pub fn por_comprobar(m: &Value) -> Vec<String> {
    revisar(m).hallazgos
}

/// Apunta que `quien` ha comprobado una promesa hoy en `commit`, con el estado en que la dejó. Si la última
/// comprobación es de quien y el commit mismos, solo cambian su fecha y su estado.
pub fn comprobar(p: &mut Value, quien: &str, commit: Option<&str>, hoy: &str) {
    let estado = p["estado"].clone();
    if !p["comprobaciones"].is_array() { p["comprobaciones"] = json!([]); }
    let l = p["comprobaciones"].as_array_mut().unwrap();
    if let Some(u) = l.last_mut() {
        if u["quien"] == quien && u["commit"].as_str() == commit {
            u["fecha"] = json!(hoy);
            u["estado"] = estado;
            return;
        }
    }
    let mut n = json!({"fecha": hoy, "quien": quien, "estado": estado});
    if let Some(c) = commit { n["commit"] = json!(c); }
    l.push(n);
}

/// "Comprobada 2 veces, la última el 2026-12-18 (agente)", o nada si nadie la ha comprobado.
pub fn resumen_promesa(p: &Value) -> Option<String> {
    let l = p["comprobaciones"].as_array().filter(|l| !l.is_empty())?;
    let u = l.last()?;
    let veces = if l.len() == 1 { "mirada una vez".to_string() } else { format!("mirada {} veces", l.len()) };
    Some(format!("{veces}, la última el {} ({})", u["fecha"].as_str().unwrap_or("?"), u["quien"].as_str().unwrap_or("?")))
}

/// Pone una medición: si ya hay una de lo mismo (`clave_medicion`), la nueva la sustituye y la vieja pasa a su lista
/// `antes` (las 10 últimas), para ver si mejora o empeora. Sin `commit` en la nueva, se le pone el de ahora, si lo hay.
/// Devuelve qué hizo, en palabras.
pub fn medir(lista: &mut Vec<Value>, nueva: Value, commit: Option<&str>) -> String {
    medir_si(lista, nueva, commit, |_| true)
}

/// Como `medir`, pero solo junta con una medición vieja que cumpla `vale` (los registros, con las de registro).
pub fn medir_si(lista: &mut Vec<Value>, mut nueva: Value, commit: Option<&str>, vale: impl Fn(&Value) -> bool) -> String {
    if let (Some(c), true) = (commit, nueva["commit"].is_null()) { nueva["commit"] = json!(c); }
    let k = clave_medicion(&nueva);
    let pos = (!k.is_empty()).then(|| lista.iter().position(|x| clave_medicion(x) == k && vale(x))).flatten();
    let Some(i) = pos else {
        lista.push(nueva);
        return format!("añadido: medicion {k}");
    };
    let vieja = &lista[i];
    let mut antes: Vec<Value> = vieja["antes"].as_array().cloned().unwrap_or_default();
    let mut resumen = json!({});
    for c in ["cuando", "p50_ms", "p95_ms", "max_ms", "muestras", "fuente", "commit"] {
        if !vieja[c].is_null() { resumen[c] = vieja[c].clone(); }
    }
    antes.push(resumen);
    let sobran = antes.len().saturating_sub(10);
    antes.drain(..sobran);
    let compara = match (vieja["p95_ms"].as_f64(), nueva["p95_ms"].as_f64()) {
        (Some(a), Some(b)) if a > 0.0 => format!(" (p95 {a} → {b} ms, {:+.0} %)", 100.0 * (b - a) / a),
        _ => String::new(),
    };
    nueva["antes"] = json!(antes);
    lista[i] = nueva;
    format!("medicion {k} al día; la anterior queda en antes{compara}")
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn junta_el_mismo_problema() {
        let a = json!({"frase": "El login no limita los intentos.", "codigo": [{"ruta": "a.py", "linea": 10}]});
        assert!(mismo(&a, &json!({"frase": "el login no limita intentos"})));
        assert!(mismo(&a, &json!({"frase": "No se limitan los intentos del login", "codigo": [{"ruta": "a.py", "linea": 12}]})));
        assert!(!mismo(&a, &json!({"frase": "La contraseña se guarda sin sal", "codigo": [{"ruta": "a.py", "linea": 11}]})));
        assert!(!mismo(&a, &json!({"frase": "No se limitan los intentos del login", "codigo": [{"ruta": "b.py", "linea": 10}]})));
    }

    #[test]
    fn acumula_pruebas_sin_inflar() {
        let mut l = vec![];
        let h = json!({"frase": "Sin límite de intentos", "codigo": [{"ruta": "a.py", "linea": 3}], "quien": "analizar"});
        assert!(poner(&mut l, h.clone(), Some("aaa"), "2026-12-18").starts_with("añadido"));
        // Lo mismo, mismo commit y quien: solo cambia la fecha.
        poner(&mut l, h.clone(), Some("aaa"), "2026-12-19");
        assert_eq!(l[0]["pruebas"].as_array().unwrap().len(), 1);
        assert_eq!(l[0]["pruebas"][0]["fecha"], "2026-12-19");
        assert_eq!(l[0]["pruebas"][0]["donde"], "a.py:3");
        // Otro agente lo ve: segunda prueba.
        let r = poner(&mut l, json!({"frase": "sin limite de intentos.", "verificado": true}), Some("bbb"), "2026-12-20");
        assert!(r.contains("visto 2 veces, la última el 2026-12-20 (agente)"), "{r}");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["verificado"], true);
        assert_eq!(l[0]["frase"], "Sin límite de intentos");
        assert!(l[0].get("quien").is_none());
    }

    #[test]
    fn respeta_lo_que_decidio_la_persona() {
        let mut l = vec![json!({"frase": "Uno", "estado": "aceptado"}), json!({"frase": "Dos", "estado": "arreglado"})];
        poner(&mut l, json!({"frase": "Uno", "estado": "abierto"}), None, "2026-12-20");
        assert_eq!(l[0]["estado"], "aceptado");
        let r = poner(&mut l, json!({"frase": "Dos"}), None, "2026-12-20");
        assert_eq!(l[1]["estado"], "abierto");
        assert!(r.contains("vuelve a estar abierto"), "{r}");
    }

    #[test]
    fn por_comprobar_cuando_cambia_su_codigo() {
        let d = std::env::temp_dir().join(format!("pc-evid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let g = |a: &[&str]| { let o = std::process::Command::new("git").arg("-C").arg(&d).args(a).output().unwrap(); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        g(&["init", "-q"]);
        g(&["config", "user.email", "t@t"]);
        g(&["config", "user.name", "t"]);
        std::fs::write(d.join("a.py"), "x = 1\n").unwrap();
        std::fs::write(d.join("b.py"), "y = 1\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "core.hooksPath=/dev/null", "commit", "-qm", "uno"]);
        let c1 = g(&["rev-parse", "--short", "HEAD"]);
        let m = |c: &str| json!({"sistema": {"fuente": {"ruta": d.to_str().unwrap(), "commit": c}},
            "hallazgos": [{"frase": "en a", "codigo": [{"ruta": "a.py", "linea": 1}]},
                          {"frase": "en b", "codigo": [{"ruta": "b.py", "linea": 1}]},
                          {"frase": "cerrado", "estado": "arreglado", "codigo": [{"ruta": "a.py", "linea": 1}]}]});
        assert!(por_comprobar(&m(&c1)).is_empty());
        std::fs::write(d.join("a.py"), "x = 2\n").unwrap();
        // Sin guardar ya cuenta.
        assert_eq!(por_comprobar(&m(&c1)), vec!["en a"]);
        g(&["-c", "core.hooksPath=/dev/null", "commit", "-qam", "dos"]);
        assert_eq!(por_comprobar(&m(&c1)), vec!["en a"]);
        // Visto de nuevo en el commit nuevo: ya no.
        let mut mm = m(&c1);
        let c2 = g(&["rev-parse", "--short", "HEAD"]);
        anotar(&mut mm["hallazgos"][0], "agente", Some(&c2), "2026-12-20");
        assert!(por_comprobar(&mm).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn promesas_comprobadas_y_mediciones_con_historia() {
        let mut p = json!({"id": "x", "frase": "Nunca se queda enviando", "estado": "comprobada",
            "cumple": "Pasa a fallido (src/model.rs:294)", "pruebas": [{"ruta": "tests/a.rs", "linea": 3}], "prueba": "src/model.rs:367"});
        assert_eq!(rutas_citadas(&p), vec!["src/model.rs", "tests/a.rs"]);
        comprobar(&mut p, "agente", Some("aaa"), "2026-12-18");
        comprobar(&mut p, "agente", Some("aaa"), "2026-12-19");
        assert_eq!(p["comprobaciones"].as_array().unwrap().len(), 1);
        p["estado"] = json!("rota");
        comprobar(&mut p, "persona", Some("bbb"), "2026-12-20");
        assert_eq!(p["comprobaciones"][1]["estado"], "rota");
        assert_eq!(resumen_promesa(&p).unwrap(), "mirada 2 veces, la última el 2026-12-20 (persona)");

        let mut l = vec![];
        assert!(medir(&mut l, json!({"pieza": "api", "p95_ms": 200, "cuando": "2026-12-01"}), Some("aaa")).starts_with("añadido"));
        assert_eq!(l[0]["commit"], "aaa");
        let r = medir(&mut l, json!({"pieza": "api", "p95_ms": 100, "cuando": "2026-12-20", "commit": "ccc"}), Some("bbb"));
        assert!(r.contains("p95 200 → 100 ms, -50 %"), "{r}");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["commit"], "ccc");
        assert_eq!(l[0]["antes"][0]["p95_ms"], 200);
        for n in 0..12 { medir(&mut l, json!({"pieza": "api", "p95_ms": n}), None); }
        assert_eq!(l[0]["antes"].as_array().unwrap().len(), 10, "solo guarda las 10 últimas");
        medir(&mut l, json!({"de": "api", "a": "db", "p95_ms": 5}), None);
        assert_eq!(l.len(), 2);
        assert_eq!(clave_medicion(&l[1]), "api→db");
    }

    #[test]
    fn promesas_y_mediciones_por_comprobar() {
        let d = std::env::temp_dir().join(format!("pc-evid2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let g = |a: &[&str]| { let o = std::process::Command::new("git").arg("-C").arg(&d).args(a).output().unwrap(); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        g(&["init", "-q"]);
        g(&["config", "user.email", "t@t"]);
        g(&["config", "user.name", "t"]);
        std::fs::write(d.join("a.py"), "x = 1\n").unwrap();
        std::fs::write(d.join("b.py"), "y = 1\n").unwrap();
        g(&["add", "."]);
        g(&["-c", "core.hooksPath=/dev/null", "commit", "-qm", "uno"]);
        let c1 = g(&["rev-parse", "--short", "HEAD"]);
        let mut m = json!({"sistema": {"fuente": {"ruta": d.to_str().unwrap(), "commit": c1}},
            "piezas": [{"id": "pa", "codigo": [{"ruta": "a.py", "linea": 1}]}, {"id": "pb", "codigo": [{"ruta": "b.py", "linea": 1}]}],
            "promesas": [{"id": "en-a", "cumple": "Lo hace a.py:1"}, {"frase": "en b", "pruebas": [{"ruta": "b.py", "linea": 1}]}],
            "mediciones": [{"pieza": "pa", "p95_ms": 9, "commit": c1}, {"de": "pa", "a": "pb", "p95_ms": 1, "commit": c1}, {"pieza": "pb", "p95_ms": 3}]});
        let r = revisar(&m);
        assert!(r.promesas.is_empty() && r.mediciones.is_empty(), "{r:?}");
        std::fs::write(d.join("a.py"), "x = 2\n").unwrap();
        g(&["-c", "core.hooksPath=/dev/null", "commit", "-qam", "dos"]);
        let r = revisar(&m);
        assert_eq!(r.promesas, vec!["en-a"]);
        assert_eq!(r.mediciones, vec!["pa", "pa→pb"], "la de pb no lleva commit: no se compara");
        // Alguien la comprueba en el commit nuevo: ya no.
        let c2 = g(&["rev-parse", "--short", "HEAD"]);
        comprobar(&mut m["promesas"][0], "agente", Some(&c2), "2026-12-20");
        assert!(revisar(&m).promesas.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
