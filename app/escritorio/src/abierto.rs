//! La página "Abierto" (nucleo::abierto): por proyecto, una fila por trabajo con su rama, su carpeta, su PR y
//! quién está en ella. Aquí se junta con GitHub, con las consolas y con lo que la persona apunta (aparcado, a quién
//! espera, dejar siempre, dar por terminado), y se cierra lo terminado cuando ella lo pide o, si lo enciende, solo.
//!
//! Lo apuntado y lo cerrado viven en `abierto.json`, en la carpeta de datos. Cada cierre se apunta antes de borrar, con
//! su commit, y se puede recuperar.

use crate::servidor::Estado;
use nucleo::abierto::{Contexto, Dentro};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Los PR cambian poco y leerlos todos cuesta varios segundos.
const DURA: Duration = Duration::from_secs(300);
/// Si GitHub falló (con muchos PR a veces corta), se vuelve a probar antes.
const DURA_FALLO: Duration = Duration::from_secs(30);
/// Lo cerrado que se recuerda, para recuperarlo.
const RECORDADAS: usize = 1000;
/// Solo se cierra a solas lo que lleva este rato quieto: la persona puede estar aún mirándolo.
const REPOSO_AUTO: u64 = 24 * 3600;

type Prs = Option<Arc<Vec<Value>>>;
static PRS: Mutex<Option<HashMap<String, (Instant, Prs)>>> = Mutex::new(None);
static LEYENDO: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Un cierre cada vez, y nadie toca `abierto.json` a la vez que otro.
static CIERRE: Mutex<()> = Mutex::new(());
static FICHERO: Mutex<()> = Mutex::new(());

fn fichero(e: &Estado) -> PathBuf {
    e.datos.join("abierto.json")
}

pub(crate) fn leer(e: &Estado) -> Result<Value, String> {
    match std::fs::read_to_string(fichero(e)) {
        Ok(t) => serde_json::from_str(&t).map_err(|x| format!("{} está dañado: {x}", fichero(e).display())),
        Err(x) if x.kind() == std::io::ErrorKind::NotFound => Ok(json!({"notas": {}, "cerradas": [], "auto": false})),
        Err(x) => Err(x.to_string()),
    }
}

/// Cambia `abierto.json` entero o no lo cambia: si estaba dañado no lo pisa.
pub(crate) fn cambiar(e: &Estado, f: impl FnOnce(&mut Value)) -> Result<(), String> {
    let _c = FICHERO.lock().unwrap_or_else(|x| x.into_inner());
    let mut v = leer(e)?;
    f(&mut v);
    let tmp = fichero(e).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v).unwrap()).map_err(|x| x.to_string())?;
    std::fs::rename(&tmp, fichero(e)).map_err(|x| x.to_string())
}

fn guardados(repo: &str) -> Option<(bool, Prs)> {
    PRS.lock().unwrap().as_ref().and_then(|c| c.get(repo)).map(|(t, v)| (t.elapsed() < if v.is_some() { DURA } else { DURA_FALLO }, v.clone()))
}

fn leer_prs(repo: &str) -> Prs {
    let v = crate::github::prs_todos(repo).ok().map(Arc::new);
    let mut c = PRS.lock().unwrap();
    let c = c.get_or_insert_with(HashMap::new);
    // Si GitHub falla ahora, vale lo que se leyó antes.
    let v = v.or_else(|| c.get(repo).and_then(|x| x.1.clone()));
    c.insert(repo.into(), (Instant::now(), v.clone()));
    v
}

/// Apunta en lo ya leído que un PR se acaba de fusionar o cerrar desde aquí: volver a leerlos todos tarda.
pub(crate) fn marcar_pr(repo: &str, numero: u64, estado: &str, base: Option<&str>) {
    let mut c = PRS.lock().unwrap();
    let Some(l) = c.as_mut().and_then(|c| c.get_mut(repo)).and_then(|x| x.1.as_mut()) else { return };
    for p in Arc::make_mut(l).iter_mut().filter(|p| p["number"] == numero) {
        p["state"] = json!(estado);
        if let Some(b) = base { p["baseRefName"] = json!(b); }
    }
}

/// Lee los PR de unos repositorios en segundo plano, tres a la vez, y avisa a la pantalla al acabar cada uno.
fn leer_detras(e: &Arc<Estado>, repos: Vec<String>) {
    let faltan: Vec<String> = {
        let mut l = LEYENDO.lock().unwrap();
        let l = l.get_or_insert_with(HashSet::new);
        repos.into_iter().filter(|r| l.insert(r.clone())).collect()
    };
    if faltan.is_empty() { return }
    let cola = Arc::new(Mutex::new(faltan));
    for _ in 0..3 {
        let (e, cola) = (e.clone(), cola.clone());
        std::thread::spawn(move || loop {
            let Some(r) = cola.lock().unwrap().pop() else { return };
            leer_prs(&r);
            if let Some(l) = LEYENDO.lock().unwrap().as_mut() { l.remove(&r); }
            e.emitir("abierto", &json!({"repo": r}));
        });
    }
}

fn dentro(e: &Estado) -> Vec<Dentro> {
    let mut v = nucleo::abierto::procesos();
    for t in e.terminales.lista().as_array().into_iter().flatten().filter(|t| t["viva"] == true) {
        if let Some(c) = t["cwd"].as_str() { v.push(Dentro { cwd: c.into(), agente: t["orden"] != "shell" }); }
    }
    v
}

fn protegidas(e: &Estado) -> Vec<PathBuf> {
    // También la carpeta en la que se compiló este programa: la copia de desarrollo arranca compilándose allí.
    let mut v = vec![e.base.clone(), e.carpeta_propia(), PathBuf::from(env!("CARGO_MANIFEST_DIR"))];
    v.extend(std::env::current_exe());
    v.extend(v.clone().iter().filter_map(|p| p.canonicalize().ok()));
    v
}

fn repositorios(e: &Estado) -> Vec<(PathBuf, String, String)> {
    let m: Vec<Value> = e.modelos.lock().unwrap().values().cloned().collect();
    nucleo::abierto::repositorios(&m)
}

/// Lo abierto de todos los proyectos. No espera a GitHub: con lo que ya se sabe, y lo que falte se lee detrás.
pub fn lista(e: &Arc<Estado>, fresco: bool) -> Value {
    let guardado = leer(e);
    let vacio = json!({});
    let g = guardado.as_ref().unwrap_or(&vacio);
    let (dentro, prot) = (dentro(e), protegidas(e));
    let mut faltan = Vec::new();
    let mut hay = Vec::new();
    for (raiz, sis, nombre) in repositorios(e) {
        let repo = crate::github::remoto(&raiz);
        let sabido = repo.as_deref().and_then(guardados);
        if let Some(r) = &repo { if fresco || !sabido.as_ref().is_some_and(|s| s.0) { faltan.push(r.clone()); } }
        hay.push((raiz, sis, nombre, repo, sabido));
    }
    leer_detras(e, faltan);
    let leyendo = |r: &Option<String>| r.as_ref().is_some_and(|r| LEYENDO.lock().unwrap().as_ref().is_some_and(|l| l.contains(r)));
    // Cada repositorio, en su hilo: casi todo el rato se espera a git. Ocho a la vez.
    let mut proyectos: Vec<Value> = Vec::new();
    for grupo in hay.chunks(8) {
        proyectos.extend(std::thread::scope(|s| {
            let h: Vec<_> = grupo.iter().map(|(raiz, sis, nombre, repo, sabido)| {
                let (dentro, prot) = (&dentro, &prot);
                s.spawn(move || {
                    let prs = sabido.as_ref().and_then(|x| x.1.clone());
                    let cx = Contexto { prs: prs.as_ref().map(|p| p.as_slice()), dentro, protegidas: prot, notas: g["notas"].get(raiz.to_string_lossy().as_ref()) };
                    let mut v = nucleo::abierto::repo(raiz, &cx)?;
                    v["sistema"] = json!(sis);
                    v["nombre"] = json!(nombre);
                    v["repo"] = json!(repo);
                    Some(v)
                })
            }).collect();
            h.into_iter().filter_map(|h| h.join().ok().flatten()).collect::<Vec<_>>()
        }));
    }
    crate::revision::poner(e, g, &mut proyectos);
    for p in proyectos.iter_mut() {
        let r = p["repo"].as_str().map(String::from);
        p["leyendo"] = json!(leyendo(&r));
        p["sin_github"] = json!(r.is_some() && p["sin_github"] == true);
    }
    let cerradas: Vec<&Value> = g["cerradas"].as_array().into_iter().flatten().rev().take(40).collect();
    json!({"proyectos": proyectos, "cerradas": cerradas, "auto": g["auto"] == true, "error": guardado.as_ref().err()})
}

/// El sistema de una raíz que PactoCode conoce: lo que llega de la página no elige carpetas a su antojo.
pub(crate) fn conocida(e: &Estado, raiz: &str) -> Result<(PathBuf, String, String), String> {
    repositorios(e).into_iter().find(|r| r.0.to_string_lossy() == raiz).ok_or("PactoCode no conoce ese repositorio.".into())
}

/// Lo abierto de un repositorio, ahora, con sus PR (se leen si no se sabían hace poco, o siempre con `fresco`).
pub(crate) fn mirar(e: &Estado, raiz: &Path, fresco: bool) -> Result<Value, String> {
    let g = leer(e)?;
    let repo = crate::github::remoto(raiz);
    let prs = repo.as_deref().and_then(|r| match guardados(r) { Some((true, Some(v))) if !fresco => Some(v), _ => leer_prs(r) });
    let (dentro, prot) = (dentro(e), protegidas(e));
    let cx = Contexto { prs: prs.as_ref().map(|p| p.as_slice()), dentro: &dentro, protegidas: &prot, notas: g["notas"].get(raiz.to_string_lossy().as_ref()) };
    let mut v = nucleo::abierto::repo(raiz, &cx).ok_or("Ese repositorio ya no tiene nada abierto.")?;
    v["repo"] = json!(repo);
    Ok(v)
}

/// Apunta cómo está un trabajo, o quita lo apuntado (tipo vacío).
pub fn apuntar(e: &Estado, v: &Value) -> Result<Value, String> {
    let (raiz, _, _) = conocida(e, v["raiz"].as_str().unwrap_or(""))?;
    let clave = v["clave"].as_str().filter(|c| !c.is_empty()).ok_or("Falta qué trabajo.")?.to_string();
    let tipo = v["tipo"].as_str().unwrap_or("");
    if !["", "aparcado", "espera", "fija", "descartado"].contains(&tipo) { return Err(format!("No conozco el estado «{tipo}».")) }
    let corto = |k: &str| v[k].as_str().unwrap_or("").trim().chars().take(200).collect::<String>();
    let (quien, motivo, sha) = (corto("quien"), corto("motivo"), corto("sha"));
    if tipo == "espera" && quien.is_empty() { return Err("Falta a quién espera.".into()) }
    if tipo == "descartado" && sha.is_empty() { return Err("Falta el commit que se da por terminado.".into()) }
    let k = raiz.to_string_lossy().to_string();
    cambiar(e, |g| {
        if !g["notas"].is_object() { g["notas"] = json!({}); }
        if !g["notas"][&k].is_object() { g["notas"][&k] = json!({}); }
        if tipo.is_empty() {
            if let Some(o) = g["notas"][&k].as_object_mut() { o.remove(&clave); }
        } else {
            g["notas"][&k][&clave] = json!({"tipo": tipo, "quien": quien, "motivo": motivo, "sha": sha, "ts": crate::servidor::ts()});
        }
    })?;
    e.emitir("abierto", &json!({}));
    Ok(json!({"ok": true}))
}

/// Cierra trabajos terminados de un repositorio. `claves`: [{"clave", "sha", "perder": lo que se acepta perder}].
pub fn cerrar(e: &Estado, raiz: &str, claves: &Value, quien: &str) -> Result<Value, String> {
    let _uno = CIERRE.lock().unwrap_or_else(|x| x.into_inner());
    let (raiz, sis, _) = conocida(e, raiz)?;
    let g = leer(e)?;
    let prs = crate::github::remoto(&raiz).and_then(|r| match guardados(&r) { Some((true, v)) => v, _ => leer_prs(&r) });
    let (dentro, prot) = (dentro(e), protegidas(e));
    let cx = Contexto { prs: prs.as_ref().map(|p| p.as_slice()), dentro: &dentro, protegidas: &prot, notas: g["notas"].get(raiz.to_string_lossy().as_ref()) };
    let claves: Vec<nucleo::abierto::Pedido> = claves.as_array().into_iter().flatten().filter_map(|c| Some(nucleo::abierto::Pedido {
        clave: c["clave"].as_str()?.into(), sha: c["sha"].as_str()?.into(),
        perder: c["perder"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect(),
    })).collect();
    if claves.is_empty() { return Err("No hay nada que cerrar.".into()) }
    let r = nucleo::abierto::cerrar(&raiz, &claves, &cx, |f| cambiar(e, |g| {
        let mut f = f.clone();
        f["ts"] = json!(crate::servidor::ts());
        f["sistema"] = json!(sis);
        f["por"] = json!(quien);
        if !g["cerradas"].is_array() { g["cerradas"] = json!([]); }
        let l = g["cerradas"].as_array_mut().unwrap();
        l.push(f);
        let sobra = l.len().saturating_sub(RECORDADAS);
        l.drain(..sobra);
    }))?;
    // Lo que al final no se pudo cerrar no queda como cerrado; lo apuntado de lo cerrado ya no hace falta.
    let k = raiz.to_string_lossy().to_string();
    let hechas: HashSet<&str> = r["cerradas"].as_array().into_iter().flatten().filter_map(|f| f["clave"].as_str()).collect();
    let fallidas: HashSet<(&str, &str)> = claves.iter().filter(|p| !hechas.contains(p.clave.as_str())).map(|p| (p.clave.as_str(), p.sha.as_str())).collect();
    cambiar(e, |g| {
        // Si la rama falló a medio cerrar (la carpeta sí se quitó), se deja apuntada: el dato vale para recuperarla.
        if let Some(l) = g["cerradas"].as_array_mut() {
            l.retain(|c| !(c["raiz"] == k.as_str() && fallidas.contains(&(c["clave"].as_str().unwrap_or(""), c["sha"].as_str().unwrap_or("")))
                && c["carpeta"].as_str().is_none_or(|d| Path::new(d).is_dir())));
        }
        if let Some(o) = g["notas"][&k].as_object_mut() { o.retain(|c, _| !hechas.contains(c.as_str())); }
    })?;
    e.emitir("abierto", &json!({}));
    Ok(r)
}

/// Vuelve a crear la rama de algo cerrado. Solo lo que está apuntado como cerrado.
pub fn recuperar(e: &Estado, v: &Value) -> Result<Value, String> {
    let g = leer(e)?;
    let c = g["cerradas"].as_array().into_iter().flatten().find(|c| c["raiz"] == v["raiz"] && c["sha"] == v["sha"] && c["rama"] == v["rama"])
        .ok_or("Eso no está entre lo cerrado.")?.clone();
    let rama = c["rama"].as_str().ok_or("Era una carpeta sin rama: su commit sigue en la rama principal.")?;
    nucleo::abierto::recuperar(Path::new(c["raiz"].as_str().unwrap_or("")), rama, c["sha"].as_str().unwrap_or(""))?;
    cambiar(e, |g| if let Some(l) = g["cerradas"].as_array_mut() { l.retain(|x| *x != c) })?;
    e.emitir("abierto", &json!({}));
    Ok(json!({"ok": true, "rama": rama}))
}

pub fn poner_auto(e: &Estado, si: bool) -> Result<Value, String> {
    cambiar(e, |g| g["auto"] = json!(si))?;
    e.emitir("abierto", &json!({}));
    Ok(json!({"auto": si}))
}

/// Abre el agente del proyecto en la carpeta de un trabajo, para seguirlo o cerrarlo con él.
pub fn abrir_consola(e: &Arc<Estado>, v: &Value) -> Result<Value, String> {
    let (raiz, sis, _) = conocida(e, v["raiz"].as_str().unwrap_or(""))?;
    let r = nucleo::abierto::repo(&raiz, &Contexto::default()).ok_or("Ese repositorio ya no tiene nada abierto.")?;
    let f = r["filas"].as_array().into_iter().flatten().find(|f| f["clave"] == v["clave"]).ok_or("Ese trabajo ya no está.")?;
    let carpeta = f["carpeta"].as_str().map(PathBuf::from).filter(|c| c.is_dir()).unwrap_or(raiz);
    let rama = f["rama"].as_str().unwrap_or("sin rama");
    let primer = format!("Retoma este trabajo: la rama {rama}, en {}. Mira qué lleva (git log contra la rama principal, git status, su PR si lo tiene) y dime en pocas líneas \
qué es, si sigue haciendo falta y qué le queda para cerrarse. No borres, subas ni fusiones nada sin que te lo diga.", carpeta.display());
    crate::terminal::abrir_en(e, &sis, "agente", Some(carpeta), Some(format!("Retomar {rama}")), Some(primer))
}

/// Lo que se cierra solo de un proyecto: terminado, sin nada que perder, quieto desde hace un día y con su trabajo en la
/// principal. Lo que la persona dio por terminado se cierra a mano.
fn para_auto(p: &Value) -> Vec<Value> {
    p["filas"].as_array().into_iter().flatten().filter(|f| f["cerrable"] == true && f["nota"]["tipo"] != "descartado" && f["edad"].as_u64().is_some_and(|s| s > REPOSO_AUTO))
        .map(|f| json!({"clave": f["clave"], "sha": f["sha"]})).collect()
}

/// Una pasada del cierre a solas: si la persona lo ha encendido, cierra lo terminado y lo cuenta en la bandeja de avisos.
fn pasada(e: &Arc<Estado>) {
    if !leer(e).is_ok_and(|g| g["auto"] == true) { return }
    for p in lista(e, false)["proyectos"].as_array().into_iter().flatten() {
        let l = para_auto(p);
        if l.is_empty() { continue }
        let Ok(r) = cerrar(e, p["raiz"].as_str().unwrap_or(""), &json!(l), "solo") else { continue };
        let hechas: Vec<&str> = r["cerradas"].as_array().into_iter().flatten().filter_map(|f| f["clave"].as_str()).collect();
        if hechas.is_empty() { continue }
        let nombres = hechas.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
        e.senal(json!({"sis": p["sistema"], "texto": format!("He cerrado {}: {nombres}{}. Se pueden recuperar desde Abierto.",
            if hechas.len() == 1 { "un trabajo terminado".into() } else { format!("{} trabajos terminados", hechas.len()) },
            if hechas.len() > 5 { format!(" y {} más", hechas.len() - 5) } else { String::new() })}), None);
    }
}

/// Una pasada cada diez minutos.
pub fn vigilar(e: Arc<Estado>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(600));
        pasada(&e);
    });
}

/// Lo mismo, como texto para la IA. Con un sistema, fila a fila; sin él, una línea por proyecto.
pub fn texto(v: &Value, sis: Option<&str>) -> String {
    let mut o = String::from("# Lo abierto, por proyecto (como en la página Abierto)\n");
    let l: Vec<&Value> = v["proyectos"].as_array().into_iter().flatten().filter(|p| sis.is_none_or(|s| p["sistema"] == s)).collect();
    if l.is_empty() { return o + "Nada abierto.\n" }
    for p in l {
        o += &nucleo::abierto::frase(p, sis.is_some());
        if p["sin_github"] == true { o += "  (Sin los datos de GitHub: aún se leen o no contesta. Puede faltar lo fusionado aplastado.)\n"; }
    }
    o + "\nCerrar lo terminado lo hace la persona desde Abierto: no borres tú ramas ni carpetas. Si sabes por qué está parado un trabajo tuyo, apúntalo con apuntar_abierto."
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn solo_se_cierra_a_solas_lo_quieto_y_ya_en_la_principal() {
        let f = |c: &str, cerrable: bool, edad: u64, tipo: &str| json!({"clave": c, "sha": "x", "cerrable": cerrable, "edad": edad, "nota": {"tipo": tipo}});
        let p = json!({"filas": [f("si", true, 90_000, ""), f("reciente", true, 10_000, ""), f("no", false, 90_000, ""), f("descartada", true, 90_000, "descartado")]});
        assert_eq!(json!(para_auto(&p)), json!([{"clave": "si", "sha": "x"}]));
    }

    #[test]
    fn lo_apuntado_se_guarda_y_un_fichero_danado_no_se_pisa() {
        let d = std::env::temp_dir().join(format!("pactocode-abierto-notas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(nucleo::orden("git").arg("-C").arg(&repo).args(["init", "-q"]).status().unwrap().success());
        let repo = repo.canonicalize().unwrap();
        let e = Estado::nuevo(d.clone(), d.clone(), 0);
        e.modelos.lock().unwrap().insert("x".into(), json!({"sistema": {"id": "x", "nombre": "X", "fuente": {"ruta": repo}}}));
        let r = repo.to_string_lossy().to_string();
        assert!(apuntar(&e, &json!({"raiz": "/otra", "clave": "a", "tipo": "aparcado"})).is_err(), "una carpeta que no conoce");
        assert!(apuntar(&e, &json!({"raiz": r, "clave": "a", "tipo": "espera"})).is_err(), "sin decir a quién");
        apuntar(&e, &json!({"raiz": r, "clave": "a", "tipo": "espera", "quien": "Ana", "motivo": "que lo pruebe"})).unwrap();
        assert_eq!(leer(&e).unwrap()["notas"][&r]["a"]["quien"], "Ana");
        apuntar(&e, &json!({"raiz": r, "clave": "a", "tipo": ""})).unwrap();
        assert!(leer(&e).unwrap()["notas"][&r].get("a").is_none());
        std::fs::write(fichero(&e), "{roto").unwrap();
        assert!(apuntar(&e, &json!({"raiz": r, "clave": "a", "tipo": "aparcado"})).is_err());
        assert_eq!(std::fs::read_to_string(fichero(&e)).unwrap(), "{roto");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn la_carpeta_en_la_que_se_compila_esta_protegida() {
        let d = std::env::temp_dir().join(format!("pactocode-abierto-prot-{}", std::process::id()));
        let e = Estado::nuevo(d.clone(), d.clone(), 0);
        assert!(protegidas(&e).iter().any(|p| p.ends_with("app/escritorio")));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn la_pasada_a_solas_solo_actua_encendida_y_lo_cuenta() {
        let d = std::env::temp_dir().join(format!("pactocode-abierto-auto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let repo = d.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let (repo, wt) = (repo.canonicalize().unwrap(), d.canonicalize().unwrap().join("wt"));
        let g = |c: &Path, a: &[&str]| {
            let o = nucleo::orden("git").arg("-C").arg(c).args(["-c", "user.name=p", "-c", "user.email=p@p"]).args(a)
                .env("GIT_AUTHOR_DATE", "2026-01-05T10:00:00Z").env("GIT_COMMITTER_DATE", "2026-01-05T10:00:00Z").output().unwrap();
            assert!(o.status.success(), "git {a:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        g(&repo, &["init", "-q", "-b", "main"]);
        g(&repo, &["commit", "-q", "--allow-empty", "-m", "uno"]);
        g(&repo, &["worktree", "add", "-q", "-b", "hecho", wt.to_str().unwrap()]);
        g(&wt, &["commit", "-q", "--allow-empty", "-m", "dos"]);
        g(&repo, &["merge", "-q", "--no-ff", "-m", "fusion", "hecho"]);
        g(&repo, &["branch", "a-medias"]);
        g(&repo, &["checkout", "-q", "a-medias"]);
        g(&repo, &["commit", "-q", "--allow-empty", "-m", "tres"]);
        g(&repo, &["checkout", "-q", "main"]);
        let e = Estado::nuevo(d.clone(), d.join("datos"), 0);
        e.modelos.lock().unwrap().insert("x".into(), json!({"sistema": {"id": "x", "nombre": "X", "fuente": {"ruta": repo}}}));
        pasada(&e);
        assert!(wt.is_dir(), "apagado no toca nada");
        poner_auto(&e, true).unwrap();
        pasada(&e);
        assert!(!wt.exists());
        let v = lista(&e, false);
        assert!(v["proyectos"][0]["filas"].as_array().unwrap().iter().any(|f| f["clave"] == "a-medias"), "lo que está a medias sigue: {v}");
        assert_eq!((v["cerradas"][0]["rama"].as_str(), v["cerradas"][0]["por"].as_str()), (Some("hecho"), Some("solo")));
        assert!(e.senales()[0]["texto"].as_str().unwrap().contains("hecho"));
        let _ = std::fs::remove_dir_all(d);
    }
}
