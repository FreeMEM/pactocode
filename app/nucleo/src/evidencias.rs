//! Hallazgos que acumulan pruebas (idea tomada de Hindsight). Cada vez que alguien ve un problema (`analizar`, un agente
//! o la persona) se apunta una prueba `{donde, commit, fecha, quien}` en su lista `pruebas`, en vez de un hallazgo
//! repetido. Así la pantalla puede decir "visto 3 veces, la última el 18-12", y se sabe cuándo hay que volver a mirarlo:
//! si el código que cita ha cambiado desde la última vez que se vio, el problema queda "por comprobar".

use crate::busqueda::palabras;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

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
    if let Some(i) = lista.iter().position(|h| mismo(h, &nuevo)) {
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

/// Los problemas abiertos cuyo código ha cambiado desde la última vez que se vieron: el commit de su última prueba (o,
/// sin pruebas, `sistema.fuente.commit`) contra el de ahora, más lo que aún no está en git. Devuelve sus frases. Solo
/// lee git (`git diff --name-only`).
pub fn por_comprobar(m: &Value) -> Vec<String> {
    let Some(ruta) = m["sistema"]["fuente"]["ruta"].as_str() else { return vec![] };
    let dir = Path::new(ruta);
    if !dir.is_dir() { return vec![]; }
    let git = |args: &[&str]| -> Option<Vec<String>> {
        let o = crate::orden("git").arg("-C").arg(dir).args(args).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.is_empty()).map(String::from).collect())
    };
    let Some(sin_guardar) = git(&["diff", "--name-only", "--relative", "HEAD"]) else { return vec![] };
    let base_modelo = m["sistema"]["fuente"]["commit"].as_str().filter(|c| !c.is_empty());
    let mut cache: HashMap<String, Vec<String>> = HashMap::new();
    let mut o = Vec::new();
    for h in m["hallazgos"].as_array().into_iter().flatten() {
        if matches!(h["estado"].as_str(), Some("arreglado" | "aceptado")) { continue; }
        let cs = citas(h);
        if cs.is_empty() { continue; }
        let base = h["pruebas"].as_array().and_then(|p| p.iter().rev().find_map(|x| x["commit"].as_str())).or(base_modelo);
        let mut cambiados: Vec<String> = sin_guardar.clone();
        if let Some(b) = base {
            let v = cache.entry(b.to_string()).or_insert_with(|| git(&["diff", "--name-only", "--relative", b, "HEAD"]).unwrap_or_default());
            cambiados.extend(v.iter().cloned());
        }
        let toca = cs.iter().any(|(r, _)| cambiados.iter().any(|c| c == r || r.ends_with(&format!("/{c}")) || c.ends_with(&format!("/{r}"))));
        if toca { o.push(h["frase"].as_str().unwrap_or("").to_string()); }
    }
    o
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
}
