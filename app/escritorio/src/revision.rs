//! "Que lo revise la IA", en la página Abierto: la persona pide que un agente mire lo que le espera y lo olvidado de un
//! proyecto. El agente lo prueba en una carpeta aparte y deja cada trabajo en un grupo (listo, duda o sobra) con la
//! herramienta `revision_abierto`; no fusiona ni cierra nada. La persona aprueba cada grupo desde la página, y entonces
//! PactoCode fusiona los listos, en orden si van encadenados, o cierra los que sobran.
//!
//! La revisión vive en `abierto.json` (`revisiones`), con el commit que se miró de cada trabajo: si cambia después, lo
//! que dijo la IA ya no vale para él y no se fusiona.

use crate::abierto::{cambiar, conocida, leer, marcar_pr, mirar};
use crate::servidor::{ts, Estado};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const GRUPOS: [&str; 3] = ["listo", "duda", "sobra"];
/// Las fusiones en marcha (o la última) de cada repositorio, para que la página cuente cómo van.
static FUSIONES: Mutex<BTreeMap<String, Value>> = Mutex::new(BTreeMap::new());

fn filas(p: &Value) -> impl Iterator<Item = &Value> {
    p["filas"].as_array().into_iter().flatten()
}

fn fila<'a>(p: &'a Value, clave: &str) -> Option<&'a Value> {
    filas(p).find(|f| f["clave"] == clave)
}

fn por_revisar(p: &Value) -> Vec<&Value> {
    filas(p).filter(|f| f["estado"] == "te_espera" || f["estado"] == "olvidado").collect()
}

/// El commit que se juzga de un trabajo: el de su PR abierto, que es lo que se fusionaría, o el de su rama.
fn commit_de(f: &Value) -> &str {
    if f["pr"]["estado"] == "OPEN" { f["pr"]["cabeza"].as_str() } else { f["sha"].as_str() }.unwrap_or("")
}

/// Por dónde va en su cadena: los de debajo, antes.
fn puesto(f: &Value) -> (u64, u64) {
    (f["cadena"]["hondo"].as_u64().unwrap_or(0), f["pr"]["numero"].as_u64().unwrap_or(u64::MAX))
}

fn consola_viva(e: &Estado, r: &Value) -> bool {
    e.terminales.lista().as_array().into_iter().flatten().any(|t| t["viva"] == true && t["id"] == r["consola"] && t["pid"] == r["pid"])
}

/// Lo que la página enseña de una revisión: cada trabajo en su grupo, los que han cambiado desde que se miraron y los que
/// faltan. Lo que ya se fusionó o se cerró no sale; si no queda nada, no hay revisión (null).
fn vista(p: &Value, r: &Value, viva: bool) -> Value {
    let mut g: BTreeMap<&str, Vec<&Value>> = GRUPOS.iter().map(|k| (*k, Vec::new())).collect();
    let (mut cambiaron, mut faltan) = (Vec::new(), Vec::new());
    for clave in r["pedidas"].as_object().into_iter().flat_map(|o| o.keys()) {
        let Some(f) = fila(p, clave).filter(|f| f["estado"] != "terminado") else { continue };
        let d = &r["grupos"][clave];
        match d["grupo"].as_str().and_then(|k| g.get_mut(k)) {
            None => faltan.push(clave),
            Some(_) if d["commit"] != commit_de(f) => cambiaron.push(clave),
            Some(l) => l.push(f),
        }
    }
    if g.values().all(Vec::is_empty) && cambiaron.is_empty() && !(viva && !faltan.is_empty()) { return Value::Null }
    let estado = if faltan.is_empty() { "lista" } else if viva { "trabajando" } else { "a medias" };
    let grupos: serde_json::Map<String, Value> = g.into_iter().map(|(k, mut l)| {
        l.sort_by_key(|f| puesto(f));
        (k.to_string(), json!(l.iter().map(|f| { let c = f["clave"].as_str().unwrap_or(""); json!({"clave": c, "commit": commit_de(f), "motivo": r["grupos"][c]["motivo"]}) }).collect::<Vec<_>>()))
    }).collect();
    json!({"estado": estado, "grupos": grupos, "cambiaron": cambiaron, "faltan": faltan, "resumen": r["resumen"], "ts": r["ts"], "consola": if viva { r["consola"].clone() } else { Value::Null }})
}

/// Pone en cada proyecto de la lista su revisión y cómo va su fusión.
pub fn poner(e: &Estado, guardado: &Value, proyectos: &mut [Value]) {
    for p in proyectos {
        let k = p["raiz"].as_str().unwrap_or("").to_string();
        let r = &guardado["revisiones"][&k];
        if r.is_object() { p["revision"] = vista(p, r, consola_viva(e, r)); }
        p["por_revisar"] = json!(por_revisar(p).len());
        if let Some(f) = FUSIONES.lock().unwrap().get(&k) { p["fusion"] = f.clone(); }
    }
}

fn encargo(nombre: &str, raiz: &Path, sis: &str, n: usize, base: &str) -> String {
    let aparte = raiz.file_name().unwrap_or_default().to_string_lossy().to_string();
    format!("Revisa lo que me espera en {nombre} ({raiz}) y déjamelo listo para decidirlo con un clic. Son {n} ramas: las que salen como [te espera] y [olvidado] en la \
herramienta `abierto` de PactoCode (sistema \"{sis}\").\n\n\
Tú no decides: no fusiones, cierres, comentes, subas ni borres nada, y no toques las carpetas de trabajo que ya hay.\n\n\
1. Mira antes si otra sesión está ya con ello (una carpeta de unión en `abierto`, algo apuntado). Si es así, dímelo y para.\n\
2. Prueba en una carpeta aparte: git -C {raiz} worktree add --detach ~/.cache/pactocode/revision-{aparte} origin/{base}. Quítala al acabar.\n\
   Los PR encadenados (uno va encima de otro), juntos, por el último: lleva dentro todos los de debajo. Si falla, busca cuál lo rompe. \
Los sueltos que se vayan a fusionar a la vez, también juntos: que vaya bien cada uno no dice que vayan bien todos.\n\
   Pasa las pruebas del proyecto, sin cargar la máquina más de la cuenta.\n\
3. De cada PR lee su descripción, sus comentarios y sus revisiones: puede que espere a alguien.\n\
4. Apúntalo con la herramienta `revision_abierto` (sistema \"{sis}\", carpeta \"{raiz}\"), cada rama en un grupo:\n\
   - listo: tiene PR, lo has probado, hace lo que dice y no espera a nadie. Uno encadenado solo está listo si lo están los de debajo.\n\
   - duda: tengo que mirar o decidir algo: falla, choca, espera la validación de otra persona, borra o cambia datos, o no has podido probarlo. Di qué tengo que decidir.\n\
   - sobra: ya no hace falta. Compruébalo y di por qué: qué PR o qué commit ya trae lo mismo. Uno de otra persona nunca sobra: es una duda.\n\
   El motivo, en una frase corta y con palabras llanas. Ante la duda, duda. En el resumen, qué has probado y qué no.", raiz = raiz.display())
}

/// Abre un agente que revisa lo que espera en un repositorio. Si ya hay uno con ello, devuelve su consola.
pub fn pedir(e: &Arc<Estado>, v: &Value) -> Result<Value, String> {
    static UNA: Mutex<()> = Mutex::new(());
    let _una = UNA.lock().unwrap_or_else(|x| x.into_inner());
    let (raiz, sis, nombre) = conocida(e, v["raiz"].as_str().unwrap_or(""))?;
    let k = raiz.to_string_lossy().to_string();
    let p = mirar(e, &raiz, false)?;
    let antes = leer(e)?["revisiones"][&k].clone();
    if consola_viva(e, &antes) && vista(&p, &antes, true)["estado"] == "trabajando" {
        return Ok(json!({"id": antes["consola"], "ya": true}));
    }
    if p["repo"].is_string() && p["sin_github"] == true { return Err("No he podido leer sus PR de GitHub. Prueba otra vez en un momento.".into()) }
    let l = por_revisar(&p);
    if l.is_empty() { return Err("En ese proyecto no hay nada que te espere ni olvidado.".into()) }
    let ag = crate::terminal::agente_elegido(e, &sis);
    if !ag.puede().primer_mensaje { return Err(format!("{} no sabe empezar con un encargo. Elige otro agente para este proyecto.", ag.nombre())) }
    let pedidas: serde_json::Map<String, Value> = l.iter().map(|f| (f["clave"].as_str().unwrap_or("").to_string(), json!(commit_de(f)))).collect();
    let texto = encargo(&nombre, &raiz, &sis, l.len(), p["base"].as_str().unwrap_or("main"));
    let c = crate::terminal::abrir_en(e, &sis, "agente", Some(raiz), Some(format!("Revisar {nombre}")), Some(texto))?;
    let pid = e.terminales.lista().as_array().into_iter().flatten().find(|t| t["id"] == c["id"]).map(|t| t["pid"].clone());
    cambiar(e, |g| {
        if !g["revisiones"].is_object() { g["revisiones"] = json!({}); }
        g["revisiones"][&k] = json!({"ts": ts(), "consola": c["id"], "pid": pid, "pedidas": pedidas, "grupos": {}, "resumen": ""});
    })?;
    e.emitir("abierto", &json!({}));
    Ok(json!({"id": c["id"]}))
}

/// Junta lo que dice la IA con lo que ya había dicho, o explica qué está mal. No se apunta nada a medias.
fn juntar(p: &Value, r: &Value, grupos: &Value) -> Result<(Value, Value), String> {
    let mut g = if r["grupos"].is_object() { r["grupos"].clone() } else { json!({}) };
    let mut pedidas = if r["pedidas"].is_object() { r["pedidas"].clone() } else { json!({}) };
    let mut mal = Vec::new();
    for x in grupos.as_array().into_iter().flatten() {
        let grupo = x["grupo"].as_str().filter(|k| GRUPOS.contains(k)).ok_or("El grupo: \"listo\", \"duda\" o \"sobra\".")?;
        let motivo: String = x["motivo"].as_str().unwrap_or("").trim().chars().take(300).collect();
        if motivo.is_empty() { return Err(format!("Falta el motivo de un grupo ({grupo}): una frase para la persona.")) }
        for rama in x["ramas"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let Some(f) = fila(p, rama).filter(|f| f["estado"] != "terminado") else { mal.push(format!("{rama}: no está entre lo abierto; usa su nombre tal como sale en `abierto`")); continue };
            let (ahora, dicho) = (commit_de(f), x["commit"].as_str().filter(|c| c.len() >= 7));
            match dicho.or(pedidas[rama].as_str()) {
                None => { mal.push(format!("{rama}: es nueva desde que se pidió la revisión; mírala y di su commit")); continue }
                Some(c) if !ahora.starts_with(c) => { mal.push(format!("{rama}: ha cambiado desde que se pidió la revisión (ahora está en {}); míralo y di ese commit", &ahora[..ahora.len().min(9)])); continue }
                _ => {}
            }
            if grupo == "listo" {
                if f["pr"]["estado"] != "OPEN" { mal.push(format!("{rama}: sin un PR abierto no hay nada que fusionar; ponla en duda")); continue }
                if f["pr"]["borrador"] == true { mal.push(format!("{rama}: su PR es un borrador; ponla en duda")); continue }
                if f["sin_subir"].as_u64().unwrap_or(0) > 0 { mal.push(format!("{rama}: tiene commits sin subir, que no se fusionarían; ponla en duda")); continue }
            }
            g[rama] = json!({"grupo": grupo, "motivo": motivo, "commit": ahora});
            pedidas[rama] = json!(ahora);
        }
    }
    // Uno encadenado no puede entrar sin los de debajo.
    for (rama, d) in g.as_object().into_iter().flatten().filter(|(_, d)| d["grupo"] == "listo") {
        let Some(s) = fila(p, rama).and_then(|f| f["cadena"]["sobre"].as_u64()) else { continue };
        let debajo = filas(p).find(|f| f["pr"]["estado"] == "OPEN" && f["pr"]["numero"] == s).and_then(|f| f["clave"].as_str()).unwrap_or("");
        if d["grupo"] == "listo" && g[debajo]["grupo"] != "listo" { mal.push(format!("{rama}: va encima del PR #{s}, que no está listo")); }
    }
    if mal.is_empty() { Ok((g, pedidas)) } else {
        let resto = mal.len().saturating_sub(20);
        mal.truncate(20);
        Err(format!("No he apuntado nada:\n- {}{}", mal.join("\n- "), if resto > 0 { format!("\n- y {resto} más") } else { String::new() }))
    }
}

/// Lo que llega de la herramienta `revision_abierto`.
pub fn apuntar(e: &Estado, v: &Value) -> Result<Value, String> {
    let (raiz, sis, nombre) = conocida(e, v["raiz"].as_str().unwrap_or(""))?;
    let k = raiz.to_string_lossy().to_string();
    let p = mirar(e, &raiz, false)?;
    let mut r = leer(e)?["revisiones"][&k].clone();
    if !r.is_object() {
        // Se lo pidieron hablando, sin el botón: se revisa lo que espera ahora.
        let pedidas: serde_json::Map<String, Value> = por_revisar(&p).iter().map(|f| (f["clave"].as_str().unwrap_or("").to_string(), json!(commit_de(f)))).collect();
        r = json!({"ts": ts(), "consola": null, "pid": null, "pedidas": pedidas, "grupos": {}, "resumen": ""});
    }
    let (g, pedidas) = juntar(&p, &r, &v["grupos"])?;
    r["grupos"] = g;
    r["pedidas"] = pedidas;
    if let Some(t) = v["resumen"].as_str().map(str::trim).filter(|t| !t.is_empty()) { r["resumen"] = json!(t.chars().take(1500).collect::<String>()); }
    let x = vista(&p, &r, true);
    cambiar(e, |a| {
        if !a["revisiones"].is_object() { a["revisiones"] = json!({}); }
        a["revisiones"][&k] = r;
    })?;
    e.emitir("abierto", &json!({}));
    let n = |g: &str| x["grupos"][g].as_array().map_or(0, Vec::len);
    let cuenta = format!("{} para fusionar, {} con dudas y {} que sobran", n("listo"), n("duda"), n("sobra"));
    let faltan: Vec<&str> = x["faltan"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if faltan.is_empty() {
        e.senal(json!({"sis": sis, "texto": format!("He revisado lo que te esperaba en {nombre}: {cuenta}. Decide en Abierto.")}), None);
        return Ok(json!({"texto": format!("Apuntado: {cuenta}. Ya está todo: la persona lo decide en Abierto.")}));
    }
    Ok(json!({"texto": format!("Apuntado: {cuenta}. Faltan {}: {}{}", faltan.len(), faltan.iter().take(40).cloned().collect::<Vec<_>>().join(", "), if faltan.len() > 40 { "…" } else { "" })}))
}

/// Un PR que se va a fusionar: su número, el commit que se revisó, a qué rama va y encima de cuál está.
#[derive(Clone, Debug, PartialEq)]
struct Paso { clave: String, numero: u64, cabeza: String, destino: String, sobre: Option<u64>, titulo: String }

/// Los elegidos de un grupo, tal como los vio la persona: si uno ya no está en ese grupo o ha cambiado, no se hace nada.
fn elegidos<'a>(p: &'a Value, x: &Value, grupo: &str, claves: &Value) -> Result<Vec<&'a Value>, String> {
    let hay: HashMap<&str, &str> = x["grupos"][grupo].as_array().into_iter().flatten().filter_map(|c| Some((c["clave"].as_str()?, c["commit"].as_str()?))).collect();
    let mut l = Vec::new();
    for c in claves.as_array().into_iter().flatten() {
        let k = c["clave"].as_str().unwrap_or("");
        if hay.get(k).is_none_or(|s| c["commit"] != *s) { return Err(format!("{k} ha cambiado desde que lo viste: míralo otra vez.")) }
        l.extend(fila(p, k));
    }
    if l.is_empty() { return Err("No has elegido nada.".into()) }
    l.sort_by_key(|f| puesto(f));
    Ok(l)
}

fn pasos(l: &[&Value]) -> Result<Vec<Paso>, String> {
    let van: HashSet<u64> = l.iter().filter_map(|f| f["pr"]["numero"].as_u64()).collect();
    l.iter().map(|f| {
        let (numero, sobre) = (f["pr"]["numero"].as_u64().ok_or("Uno de los trabajos no tiene PR.")?, f["cadena"]["sobre"].as_u64());
        if let Some(s) = sobre.filter(|s| !van.contains(s)) { return Err(format!("El PR #{numero} va encima del #{s}, que no está entre los que fusionas.")) }
        Ok(Paso { clave: f["clave"].as_str().unwrap_or("").into(), numero, cabeza: commit_de(f).into(), destino: f["pr"]["destino"].as_str().unwrap_or("").into(), sobre, titulo: f["pr"]["titulo"].as_str().unwrap_or("").into() })
    }).collect()
}

/// Fusiona un PR en la rama a la que va su cadena. GitHub tarda unos segundos en recalcular si se puede tras fusionar el
/// de debajo o cambiarle la base: se espera, como mucho un minuto.
fn fusionar_uno(raiz: &Path, repo: &str, p: &Paso) -> Result<Value, String> {
    let n = p.numero.to_string();
    let mut err = String::new();
    for i in 0..20 {
        if i > 0 { std::thread::sleep(Duration::from_secs(3)); }
        let x = crate::github::ver_pr(repo, &n, "state,baseRefName,headRefOid")?;
        // Ya entró (lo fusionó otro): vale, si es lo mismo que se revisó.
        if x["state"] == "MERGED" && x["headRefOid"] == p.cabeza.as_str() && x["baseRefName"] == p.destino.as_str() { return Ok(json!({"ya": true})) }
        if x["state"] == "OPEN" && x["baseRefName"] != p.destino.as_str() {
            if x["headRefOid"] != p.cabeza.as_str() { return Err("ha cambiado desde que se revisó".into()) }
            crate::github::cambiar_base(raiz, repo, p.numero, &p.destino)?;
        }
        match crate::github::fusionar(raiz, repo, p.numero, &p.cabeza) {
            Err(m) if ["aún está calculando", "Base branch was modified", "is not mergeable"].iter().any(|t| m.contains(t)) => err = m,
            r => return r,
        }
    }
    Err(err)
}

/// Fusiona los listos que la persona acaba de aprobar. Va por detrás, uno a uno y en orden; si uno falla, los que van
/// encima no se tocan.
pub fn fusionar(e: &Arc<Estado>, v: &Value) -> Result<Value, String> {
    let (raiz, sis, nombre) = conocida(e, v["raiz"].as_str().unwrap_or(""))?;
    let k = raiz.to_string_lossy().to_string();
    let p = mirar(e, &raiz, false)?;
    let repo = p["repo"].as_str().ok_or("Ese repositorio no está en GitHub.")?.to_string();
    let r = leer(e)?["revisiones"][&k].clone();
    let l = pasos(&elegidos(&p, &vista(&p, &r, false), "listo", &v["claves"])?)?;
    let total = l.len();
    {
        let mut f = FUSIONES.lock().unwrap();
        if f.get(&k).is_some_and(|x| x["viva"] == true) { return Err("Ya se están fusionando PR de ese proyecto.".into()) }
        f.insert(k.clone(), json!({"viva": true, "total": total, "hechas": 0, "no": [], "ahora": null, "parar": false}));
    }
    let e = e.clone();
    std::thread::spawn(move || {
        let apunta = |f: &dyn Fn(&mut Value)| { if let Some(x) = FUSIONES.lock().unwrap().get_mut(&k) { f(x); } e.emitir("abierto", &json!({})); };
        let mut fallidos: HashSet<u64> = HashSet::new();
        let (mut hechas, mut parada) = (0, false);
        for p in &l {
            if FUSIONES.lock().unwrap().get(&k).is_some_and(|x| x["parar"] == true) { parada = true; break }
            let r = match p.sobre.filter(|s| fallidos.contains(s)) {
                Some(s) => Err(format!("va encima del PR #{s}, que no se ha fusionado")),
                None => { apunta(&|x| x["ahora"] = json!({"numero": p.numero, "titulo": p.titulo})); fusionar_uno(&raiz, &repo, p) }
            };
            match r {
                Ok(mut x) => {
                    hechas += 1;
                    if x["ya"] != true { crate::servidor::tras_fusionar(&e, &sis, &mut x); }
                    marcar_pr(&repo, p.numero, "MERGED", Some(&p.destino));
                    apunta(&|x| x["hechas"] = json!(hechas));
                }
                Err(m) => { fallidos.insert(p.numero); apunta(&|x| if let Some(l) = x["no"].as_array_mut() { l.push(json!({"clave": p.clave, "numero": p.numero, "motivo": m})) }); }
            }
        }
        apunta(&|x| { x["viva"] = json!(false); x["ahora"] = Value::Null; x["parada"] = json!(parada); });
        let _ = mirar(&e, &raiz, true);
        e.senal(json!({"sis": sis, "texto": format!("{} de {total} PR fusionados en {nombre}.{}", hechas, if parada { " Lo has parado tú." } else if fallidos.is_empty() { "" } else { " Los demás no: el motivo está en Abierto." })}), None);
        e.emitir("abierto", &json!({}));
    });
    Ok(json!({"ok": true, "total": total}))
}

/// Para la fusión en marcha al acabar el PR que tiene entre manos.
pub fn parar(v: &Value) -> Result<Value, String> {
    let mut f = FUSIONES.lock().unwrap();
    let x = f.get_mut(v["raiz"].as_str().unwrap_or("")).filter(|x| x["viva"] == true).ok_or("No se está fusionando nada.")?;
    x["parar"] = json!(true);
    Ok(json!({"ok": true}))
}

/// Cierra lo que sobra, cuando la persona lo aprueba: su PR se cierra sin fusionar (se puede volver a abrir) y su rama
/// pasa a Terminado, desde donde se quita. No borra nada.
pub fn sobran(e: &Estado, v: &Value) -> Result<Value, String> {
    let (raiz, _, _) = conocida(e, v["raiz"].as_str().unwrap_or(""))?;
    let k = raiz.to_string_lossy().to_string();
    let p = mirar(e, &raiz, false)?;
    let r = leer(e)?["revisiones"][&k].clone();
    let l = elegidos(&p, &vista(&p, &r, false), "sobra", &v["claves"])?;
    let yo = if l.iter().any(|f| f["pr"]["estado"] == "OPEN") { crate::github::cuentas() } else { vec![] };
    let (mut hechas, mut no) = (Vec::new(), Vec::new());
    for f in l {
        let clave = f["clave"].as_str().unwrap_or("");
        let r = (|| -> Result<(), String> {
            if f["pr"]["estado"] == "OPEN" {
                let autor = f["pr"]["autor"].as_str().unwrap_or("");
                if !yo.iter().any(|c| c.eq_ignore_ascii_case(autor)) { return Err(format!("su PR es de {autor}: ciérralo tú en GitHub si estás de acuerdo")) }
                let n = f["pr"]["numero"].as_u64().unwrap_or(0);
                crate::github::cerrar_pr(&raiz, p["repo"].as_str().unwrap_or(""), n, commit_de(f))?;
                marcar_pr(p["repo"].as_str().unwrap_or(""), n, "CLOSED", None);
            }
            if clave.starts_with("pr:") { return Ok(()) }
            crate::abierto::apuntar(e, &json!({"raiz": k, "clave": clave, "tipo": "descartado", "sha": f["sha"], "motivo": r["grupos"][clave]["motivo"]})).map(|_| ())
        })();
        match r { Ok(()) => hechas.push(clave), Err(m) => no.push(json!({"clave": clave, "motivo": m})) }
    }
    e.emitir("abierto", &json!({}));
    Ok(json!({"cerradas": hechas, "no": no}))
}

/// La carpeta de un proyecto de `abierto` para la herramienta: la que dice el agente o, si el sistema solo tiene una, esa.
pub fn raiz_de(v: &Value, sis: &str, carpeta: Option<&str>) -> Result<PathBuf, String> {
    let l: Vec<&str> = v["proyectos"].as_array().into_iter().flatten().filter(|p| p["sistema"] == sis).filter_map(|p| p["raiz"].as_str()).collect();
    match (carpeta.filter(|c| !c.is_empty()), l.as_slice()) {
        (_, []) => Err("Ese sistema no tiene nada abierto.".into()),
        (Some(c), _) => l.iter().find(|r| Path::new(r) == Path::new(c)).map(PathBuf::from).ok_or(format!("Ese sistema no tiene esa carpeta. Tiene: {}", l.join(", "))),
        (None, [r]) => Ok(r.into()),
        (None, _) => Err(format!("Ese sistema tiene varias carpetas; di cuál: {}", l.join(", "))),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn pr(n: u64, clave: &str, hondo: u64, sobre: Option<u64>) -> Value {
        json!({"clave": clave, "sha": format!("{clave}-0000"), "estado": "te_espera", "sin_subir": 0, "cadena": {"primero": 1, "hondo": hondo, "sobre": sobre},
            "pr": {"numero": n, "titulo": clave, "estado": "OPEN", "borrador": false, "cabeza": format!("{clave}-0000"), "base": "x", "destino": "main", "autor": "yo"}})
    }
    /// Una cadena de tres (a, b encima, c encima) y una rama olvidada sin PR.
    fn caso() -> (Value, Value) {
        let p = json!({"filas": [pr(3, "c", 2, Some(2)), pr(1, "a", 0, None), pr(2, "b", 1, Some(1)), {"clave": "vieja", "sha": "vieja-0000", "estado": "olvidado", "pr": null}]});
        let pedidas: serde_json::Map<String, Value> = por_revisar(&p).iter().map(|f| (f["clave"].as_str().unwrap().into(), json!(commit_de(f)))).collect();
        (p, json!({"pedidas": pedidas, "grupos": {}}))
    }
    fn di(grupo: &str, ramas: &[&str]) -> Value { json!({"grupo": grupo, "motivo": "porque sí", "ramas": ramas}) }

    #[test]
    fn la_ia_reparte_y_la_persona_ve_que_falta() {
        let (p, mut r) = caso();
        let (g, ped) = juntar(&p, &r, &json!([di("listo", &["a", "b"])])).unwrap();
        r["grupos"] = g; r["pedidas"] = ped;
        let v = vista(&p, &r, true);
        assert_eq!((v["estado"].as_str(), v["faltan"].as_array().unwrap().len()), (Some("trabajando"), 2));
        assert_eq!(vista(&p, &r, false)["estado"], "a medias");
        let (g, ped) = juntar(&p, &r, &json!([di("duda", &["c"]), di("sobra", &["vieja"])])).unwrap();
        r["grupos"] = g; r["pedidas"] = ped;
        let v = vista(&p, &r, false);
        assert_eq!(v["estado"], "lista");
        assert_eq!(v["grupos"]["listo"].as_array().unwrap().iter().map(|c| c["clave"].as_str().unwrap()).collect::<Vec<_>>(), ["a", "b"]);
        // Lo que cambia después ya no vale; lo que ya no está, no sale.
        let mut p2 = p.clone();
        p2["filas"][1]["pr"]["cabeza"] = json!("a-1111");
        assert_eq!(vista(&p2, &r, false)["cambiaron"], json!(["a"]));
        assert!(vista(&json!({"filas": []}), &r, false).is_null());
    }

    #[test]
    fn lo_que_no_cuadra_no_se_apunta() {
        let (p, r) = caso();
        let mal = |g: Value| juntar(&p, &r, &g).unwrap_err();
        assert!(mal(json!([di("listo", &["a", "c"]), di("duda", &["b"])])).contains("encima del PR #2"), "sin los de debajo no");
        assert!(mal(json!([di("listo", &["vieja"])])).contains("sin un PR"));
        assert!(mal(json!([di("duda", &["no-esta"])])).contains("no está entre lo abierto"));
        assert!(mal(json!([{"grupo": "listo", "ramas": ["a"]}])).contains("motivo"));
        assert!(mal(json!([{"grupo": "fusionar", "motivo": "x", "ramas": ["a"]}])).contains("grupo"));
        assert!(mal(json!([{"grupo": "listo", "motivo": "x", "ramas": ["a"], "commit": "otro-commit"}])).contains("ha cambiado"));
        let mut p2 = p.clone();
        p2["filas"][1]["pr"]["cabeza"] = json!("a-1111");
        assert!(juntar(&p2, &r, &json!([di("listo", &["a"])])).unwrap_err().contains("ha cambiado"));
        p2["filas"][1] = pr(1, "a", 0, None);
        p2["filas"][1]["sin_subir"] = json!(2);
        assert!(juntar(&p2, &r, &json!([di("listo", &["a"])])).unwrap_err().contains("sin subir"));
    }

    #[test]
    fn se_fusiona_de_abajo_arriba_y_solo_lo_que_se_vio() {
        let (p, mut r) = caso();
        r["grupos"] = juntar(&p, &r, &json!([di("listo", &["c", "b", "a"])])).unwrap().0;
        let x = vista(&p, &r, false);
        let c = |l: &[&str]| json!(l.iter().map(|k| json!({"clave": k, "commit": format!("{k}-0000")})).collect::<Vec<_>>());
        let l = pasos(&elegidos(&p, &x, "listo", &c(&["c", "a", "b"])).unwrap()).unwrap();
        assert_eq!(l.iter().map(|p| (p.numero, p.destino.as_str())).collect::<Vec<_>>(), [(1, "main"), (2, "main"), (3, "main")]);
        assert!(pasos(&elegidos(&p, &x, "listo", &c(&["a", "c"])).unwrap()).unwrap_err().contains("encima del #2"));
        assert!(elegidos(&p, &x, "listo", &json!([{"clave": "a", "commit": "otro"}])).is_err());
        assert!(elegidos(&p, &x, "sobra", &c(&["a"])).is_err(), "no está en ese grupo");
        assert!(elegidos(&p, &x, "listo", &json!([])).is_err());
    }
}
