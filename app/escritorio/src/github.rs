//! GitHub de un sistema, solo para leer: pull requests abiertos (con las piezas que tocan), issues abiertas (con las
//! piezas que nombran) y las últimas ejecuciones de despliegue. Usa `gh`, con la sesión que ya tenga la persona.
//!
//! Lo único que se escribe en GitHub desde aquí es fusionar un PR (`fusionar`, con `cambiar_base` si va encima de otro ya
//! fusionado) y cerrar uno que sobra (`cerrar_pr`), y solo cuando la persona lo aprueba en PactoCode: uno a uno, escribiendo
//! su número, o un grupo que revisó la IA (revision.rs). Comentar, abrir issues o desplegar lo hace el agente con la aprobación de la persona,
//! o la persona misma.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static CACHE: Mutex<Option<HashMap<String, (Instant, Value)>>> = Mutex::new(None);
const DURA: Duration = Duration::from_secs(120);

/// `git@github.com-alias:dueño/repo.git` o `https://github.com/dueño/repo` -> `dueño/repo`.
pub fn slug(url: &str) -> Option<String> {
    let u = url.trim().trim_end_matches(".git").trim_end_matches('/');
    let resto = if let Some(i) = u.find("github.com") {
        let r = &u[i + "github.com".len()..];
        // Un alias de ssh (github.com-secundaria) va antes de ':'.
        r.split_once(':').map(|x| x.1).unwrap_or(r).trim_start_matches('/')
    } else {
        return None;
    };
    let partes: Vec<&str> = resto.split('/').filter(|x| !x.is_empty()).collect();
    (partes.len() >= 2).then(|| format!("{}/{}", partes[partes.len() - 2], partes[partes.len() - 1]))
}

pub fn remoto(dir: &Path) -> Option<String> {
    let o = nucleo::orden("git").arg("-C").arg(dir).args(["remote", "get-url", "origin"]).output().ok()?;
    slug(&String::from_utf8_lossy(&o.stdout))
}

/// Los repos de una carpeta: ella misma si es un repo, si no los que cuelgan de ella (como parques, con varios).
/// Cada uno con su prefijo dentro de la carpeta.
pub fn repos(ruta: &Path) -> Vec<(String, String)> {
    if ruta.join(".git").exists() {
        return remoto(ruta).map(|s| vec![(String::new(), s)]).unwrap_or_default();
    }
    // El sistema es una subcarpeta de un repo (la infraestructura en parques-backend/docker): el prefijo "-sub/" dice
    // qué hay que quitar a las rutas del repo.
    if let Some(r) = ruta.ancestors().skip(1).take(4).find(|a| a.join(".git").exists()) {
        if let (Some(s), Ok(sub)) = (remoto(r), ruta.strip_prefix(r)) {
            return vec![(format!("-{}/", sub.to_string_lossy().replace('\\', "/")), s)];
        }
    }
    let mut v = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(ruta).into_iter().flatten().flatten().map(|d| d.path())
        .filter(|p| p.join(".git").is_dir()).collect();
    dirs.sort();
    for d in dirs.into_iter().take(12) {
        if let (Some(s), Some(n)) = (remoto(&d), d.file_name().and_then(|n| n.to_str())) {
            if !v.iter().any(|(_, x): &(String, String)| *x == s) {
                v.push((format!("{n}/"), s));
            }
        }
    }
    v
}

/// Las cuentas de gh en github.com, la activa primero.
pub(crate) fn cuentas() -> Vec<String> {
    let Ok(o) = nucleo::orden("gh").args(["auth", "status", "--json", "hosts"]).output() else { return Vec::new() };
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
    let mut l: Vec<(bool, String)> = v["hosts"]["github.com"].as_array().into_iter().flatten()
        .filter(|a| a["state"] == "success").filter_map(|a| Some((a["active"] != true, a["login"].as_str()?.to_string()))).collect();
    l.sort();
    l.into_iter().map(|x| x.1).collect()
}

/// Llama a gh. Si la cuenta activa no ve el repo, o lo ve y no puede hacer eso en él, prueba con las otras cuentas de la
/// persona: el token se pasa a gh por el entorno y no sale de aquí.
fn gh(args: &[&str]) -> Result<Value, String> {
    gh_texto(args).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
}

/// Si gh ha fallado porque esa cuenta no ve el repo o no tiene permiso: entonces no ha hecho nada, y otra quizá pueda.
fn es_de_la_cuenta(error: &str) -> bool {
    ["Could not resolve", "Not Found", "HTTP 404", "does not have the correct permissions"].iter().any(|t| error.contains(t))
}

fn gh_texto(args: &[&str]) -> Result<String, String> {
    gh_con(args, None).or_else(|mut e| {
        if !es_de_la_cuenta(&e) {
            return Err(e);
        }
        for c in cuentas().into_iter().skip(1) {
            let Ok(t) = nucleo::orden("gh").args(["auth", "token", "-u", &c]).output() else { continue };
            let t = String::from_utf8_lossy(&t.stdout).trim().to_string();
            match gh_con(args, Some(&t)) {
                Ok(v) => return Ok(v),
                // La que sí puede no lo ha conseguido: lo que importa es por qué.
                Err(otro) if !es_de_la_cuenta(&otro) => e = otro,
                Err(_) => {}
            }
        }
        Err(e)
    })
}

fn gh_con(args: &[&str], token: Option<&str>) -> Result<String, String> {
    let mut c = nucleo::orden("gh");
    c.args(args);
    if let Some(t) = token {
        c.env("GH_TOKEN", t);
    }
    let o = c.output().map_err(|e| format!("No encuentro gh: {e}"))?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("gh falló").to_string());
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Un PR tal como está ahora en GitHub, con los campos pedidos (`gh pr view --json`). Solo lee.
pub fn ver_pr(repo: &str, numero: &str, campos: &str) -> Result<Value, String> {
    gh(&["pr", "view", numero, "-R", repo, "--json", campos])
}

/// Un pull request contado en el mapa: qué piezas toca y cuánto, dependencias nuevas o quitadas entre piezas, tablas,
/// rutas, servicios de fuera y configuración nuevos, y migraciones. Lee el diff con `gh pr diff`; no cambia nada.
pub fn pr(ruta: &Path, fusionado: &Value, repo: &str, numero: u64) -> Result<Value, String> {
    let pre = repos(ruta).into_iter().find(|(_, r)| r == repo).map(|x| x.0).ok_or_else(|| format!("{repo} no es un repo de este sistema"))?;
    let n = numero.to_string();
    let diff = gh_texto(&["pr", "diff", &n, "-R", repo, "--color", "never"])?;
    let mut v = nucleo::diferencia::en_el_mapa(ruta, fusionado, &diff, &pre);
    v["repo"] = json!(repo);
    v["numero"] = json!(numero);
    Ok(v)
}

/// El PR contado para la IA, en pocas líneas.
pub fn texto_pr(v: &Value, m: &Value) -> String {
    let nom = |id: &str| m["piezas"].as_array().into_iter().flatten().find(|p| p["id"] == id).and_then(|p| p["nombre"].as_str()).unwrap_or(id).to_string();
    let cod = |c: &Value| format!("{}:{}", c["ruta"].as_str().unwrap_or(""), c["linea"]);
    let mut t = format!("# {}#{} en el mapa ({} ficheros)\n", v["repo"].as_str().unwrap_or(""), v["numero"], v["ficheros"]);
    for p in v["piezas"].as_array().into_iter().flatten() {
        t += &format!("- {}: {} ficheros, +{} −{}\n", nom(p["id"].as_str().unwrap_or("")), p["ficheros"], p["mas"], p["menos"]);
    }
    let sec = |t: &mut String, titulo: &str, l: &Value, f: &dyn Fn(&Value) -> String| {
        if let Some(a) = l.as_array().filter(|a| !a.is_empty()) {
            *t += &format!("## {titulo}\n");
            for x in a {
                *t += &format!("- {}\n", f(x));
            }
        }
    };
    sec(&mut t, "Dependencias nuevas entre piezas", &v["nuevas"], &|x| format!("{} → {} ({}) {}", nom(x["de"].as_str().unwrap_or("")), nom(x["a"].as_str().unwrap_or("")), x["lleva"].as_str().unwrap_or(""), cod(&x["codigo"])));
    sec(&mut t, "Dependencias que se quitan", &v["quitadas"], &|x| format!("{} → {}", nom(x["de"].as_str().unwrap_or("")), nom(x["a"].as_str().unwrap_or(""))));
    sec(&mut t, "Tablas nuevas", &v["datos"], &|x| format!("{} en {} {}", x["nombre"].as_str().unwrap_or(""), nom(x["pieza"].as_str().unwrap_or("")), cod(&x["codigo"])));
    sec(&mut t, "Rutas nuevas", &v["rutas"], &|x| format!("{} en {} {}", x["ruta"].as_str().unwrap_or(""), nom(x["pieza"].as_str().unwrap_or("")), cod(&x["codigo"])));
    sec(&mut t, "Servicios de fuera nuevos", &v["fuera"], &|x| format!("{} desde {} {}", x["host"].as_str().unwrap_or(""), nom(x["pieza"].as_str().unwrap_or("")), cod(&x["codigo"])));
    sec(&mut t, "Configuración nueva", &v["config"], &|x| format!("{} en {} {}", x["variable"].as_str().unwrap_or(""), nom(x["pieza"].as_str().unwrap_or("")), cod(&x["codigo"])));
    if v["migraciones"].as_u64().unwrap_or(0) > 0 {
        t += &format!("## Base de datos\n- {} migraciones nuevas: cambia el esquema.\n", v["migraciones"]);
    }
    if let Some(a) = v["sin_pieza"].as_array().filter(|a| !a.is_empty()) {
        t += &format!("## Sin pieza en el mapa\n- {}\n", a.iter().filter_map(|x| x.as_str()).take(15).collect::<Vec<_>>().join(", "));
    }
    t
}

fn checks(v: &Value) -> &'static str {
    let l = v.as_array().map(Vec::as_slice).unwrap_or(&[]);
    if l.is_empty() {
        return "sin pruebas";
    }
    let r = |c: &Value| c["conclusion"].as_str().or(c["state"].as_str()).unwrap_or("").to_uppercase();
    if l.iter().any(|c| matches!(r(c).as_str(), "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED")) {
        "fallan"
    } else if l.iter().any(|c| r(c).is_empty() || matches!(r(c).as_str(), "PENDING" | "IN_PROGRESS" | "QUEUED" | "EXPECTED")) {
        "en curso"
    } else {
        "pasan"
    }
}

/// Olvida lo leído de GitHub para un sistema: lo siguiente se vuelve a pedir (tras fusionar, para que el PR no siga
/// saliendo como abierto en Te espera ni en la pantalla).
pub fn olvidar(sis: &str) {
    if let Some(c) = CACHE.lock().unwrap().as_mut() {
        c.remove(sis);
    }
}

/// Lo que impide fusionar un PR tal como está ahora en GitHub, o None si se puede. `cabeza` es el último commit que vio
/// la persona: si el PR tiene otro, cambió desde que lo miró.
fn impide_fusionar(p: &Value, cabeza: &str) -> Option<String> {
    Some(match p["state"].as_str() {
        Some("OPEN") => {
            if p["isDraft"] == true {
                "es un borrador.".into()
            } else if p["headRefOid"].as_str() != Some(cabeza) {
                "ha cambiado desde que lo viste (tiene commits nuevos). Míralo otra vez antes de decidir.".into()
            } else if checks(&p["statusCheckRollup"]) == "fallan" {
                "sus pruebas fallan.".into()
            } else if checks(&p["statusCheckRollup"]) == "en curso" {
                "sus pruebas aún no han terminado.".into()
            } else {
                match p["mergeable"].as_str() {
                    Some("MERGEABLE") => return None,
                    Some("CONFLICTING") => "choca con su rama base (hay conflictos): hay que ponerlo al día antes.".into(),
                    _ => "GitHub aún está calculando si se puede fusionar; prueba otra vez en unos segundos.".into(),
                }
            }
        }
        Some("MERGED") => "ya está fusionado.".into(),
        Some("CLOSED") => "está cerrado sin fusionar.".into(),
        _ => "GitHub no dice en qué estado está.".into(),
    })
}

/// Fusiona un PR que la persona acaba de aprobar en PactoCode (pulsando y escribiendo su número). Justo antes vuelve a
/// mirar en GitHub que sigue abierto, que no es borrador, que sus pruebas no fallan ni están en marcha, que GitHub lo da
/// por fusionable y que su último commit es `cabeza`, el que vio la persona. Fusiona con `--match-head-commit`, así que
/// si alguien sube algo entre medias GitHub tampoco lo fusiona. Con un commit de fusión, como los PR de siempre, y sin
/// borrar la rama.
pub fn fusionar(ruta: &Path, repo: &str, numero: u64, cabeza: &str) -> Result<Value, String> {
    if cabeza.len() != 40 || !cabeza.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("No sé qué commit del PR viste: vuelve a leer GitHub y prueba otra vez.".into());
    }
    if !repos(ruta).iter().any(|(_, r)| r == repo) {
        return Err(format!("{repo} no es un repo de este sistema."));
    }
    let n = numero.to_string();
    let p = gh(&["pr", "view", &n, "-R", repo, "--json", "state,isDraft,mergeable,headRefOid,statusCheckRollup,baseRefName,title"])?;
    if let Some(no) = impide_fusionar(&p, cabeza) {
        return Err(format!("No lo he fusionado: {no}"));
    }
    gh_texto(&["pr", "merge", &n, "-R", repo, "--merge", "--match-head-commit", cabeza]).map_err(|e| format!("GitHub no lo ha fusionado: {e}"))?;
    let d = gh(&["pr", "view", &n, "-R", repo, "--json", "state,mergeCommit"]).unwrap_or(Value::Null);
    Ok(json!({"repo": repo, "numero": numero, "titulo": p["title"], "base": p["baseRefName"], "cabeza": cabeza,
        "commit": d["mergeCommit"]["oid"], "estado": d["state"]}))
}

fn es_suyo(ruta: &Path, repo: &str) -> Result<(), String> {
    if repos(ruta).iter().any(|(_, r)| r == repo) { Ok(()) } else { Err(format!("{repo} no es un repo de este sistema.")) }
}

/// Cambia la rama a la que va un PR. Para uno que iba encima de otro: cuando el de debajo entra en la principal, él también
/// tiene que ir a ella, o se fusionaría en una rama que ya no sirve.
pub fn cambiar_base(ruta: &Path, repo: &str, numero: u64, base: &str) -> Result<(), String> {
    es_suyo(ruta, repo)?;
    gh_texto(&["pr", "edit", &numero.to_string(), "-R", repo, "--base", base]).map(|_| ()).map_err(|e| format!("No he podido llevarlo a {base}: {e}"))
}

/// Cierra un PR sin fusionarlo, si sigue como lo vio la persona. Se puede volver a abrir en GitHub; su rama no se toca.
pub fn cerrar_pr(ruta: &Path, repo: &str, numero: u64, cabeza: &str) -> Result<(), String> {
    es_suyo(ruta, repo)?;
    let n = numero.to_string();
    let p = ver_pr(repo, &n, "state,headRefOid")?;
    if p["state"] != "OPEN" { return Ok(()) }
    if p["headRefOid"] != cabeza { return Err("su PR ha cambiado desde que lo viste".into()) }
    gh_texto(&["pr", "close", &n, "-R", repo]).map(|_| ()).map_err(|e| format!("GitHub no ha cerrado su PR: {e}"))
}

/// PR abiertos que se leen de cada repositorio. Con 30, un repositorio con muchos borradores nuevos (uno por bloque de un
/// trabajo en bucle) dejaba fuera los más viejos, también los que esperan a la persona, sin decirlo.
const TOPE_PRS: usize = 300;

/// Todos los PR de un repositorio, también los fusionados y los cerrados: con lo justo para saber qué fue de cada rama.
pub fn prs_todos(repo: &str) -> Result<Vec<Value>, String> {
    gh(&["pr", "list", "-R", repo, "--state", "all", "--limit", "1000", "--json",
         "number,title,headRefName,headRefOid,baseRefName,state,isDraft,isCrossRepository,url,author,reviewDecision"])
        .and_then(|l| l.as_array().cloned().ok_or_else(|| "gh no devolvió una lista".into()))
}

/// Lee GitHub para un sistema. `fusionado` es su modelo completo (para unir ficheros y textos con piezas).
pub fn leer(sis: &str, ruta: &Path, fusionado: &Value, fresco: bool) -> Value {
    if !fresco {
        if let Some((t, v)) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(sis)).cloned() {
            if t.elapsed() < DURA {
                return v;
            }
        }
    }
    let rs = repos(ruta);
    let nombres = nucleo::operar::Nombres::nuevo(fusionado);
    let (mut prs, mut issues, mut despliegues, mut errores) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut fusionados = Vec::new();
    let mut lanzables = Vec::new();
    for (pre, repo) in &rs {
        let sub = pre.starts_with('-');
        match gh(&["pr", "list", "-R", repo, "--state", "open", "--limit", &TOPE_PRS.to_string(), "--json",
                   "number,title,author,headRefName,headRefOid,baseRefName,createdAt,updatedAt,isDraft,url,reviewDecision,files,statusCheckRollup"]) {
            Ok(l) => {
                if l.as_array().is_some_and(|l| l.len() >= TOPE_PRS) {
                    errores.push(format!("{repo}: tiene {TOPE_PRS} PR abiertos o más, y solo se leen los {TOPE_PRS} más nuevos"));
                }
                for p in l.as_array().into_iter().flatten() {
                    let fs: Vec<String> = p["files"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str()).filter_map(|f| nucleo::diferencia::a_la_raiz(pre, f)).collect();
                    // Sistema dentro de un repo más grande: solo los PR que tocan su carpeta.
                    if sub && fs.is_empty() {
                        continue;
                    }
                    let piezas = nucleo::auditar::piezas_de(ruta, fusionado, &fs);
                    prs.push(json!({"repo": repo, "numero": p["number"], "titulo": p["title"], "autor": p["author"]["login"], "rama": p["headRefName"], "cabeza": p["headRefOid"],
                        "base": p["baseRefName"], "borrador": p["isDraft"], "revision": p["reviewDecision"], "checks": checks(&p["statusCheckRollup"]),
                        "url": p["url"], "ficheros": fs.len(), "rutas": fs.iter().take(300).collect::<Vec<_>>(), "piezas": piezas, "creado": p["createdAt"], "actualizado": p["updatedAt"]}));
                }
            }
            Err(e) => errores.push(format!("{repo}: {e}")),
        }
        if let Ok(l) = gh(&["issue", "list", "-R", repo, "--state", "open", "--limit", "50", "--json", "number,title,labels,updatedAt,url,body"]) {
            for i in l.as_array().into_iter().flatten() {
                let cuerpo: String = i["body"].as_str().unwrap_or("").chars().take(3000).collect();
                let piezas = nombres.en(&format!("{} {cuerpo}", i["title"].as_str().unwrap_or("")));
                if sub && piezas.is_empty() {
                    continue;
                }
                issues.push(json!({"repo": repo, "numero": i["number"], "titulo": i["title"], "url": i["url"], "actualizado": i["updatedAt"],
                    "etiquetas": i["labels"].as_array().into_iter().flatten().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>(), "piezas": piezas}));
            }
        }
        // Los despliegues de un repo más grande no son del sistema que vive en una de sus carpetas.
        if sub {
            continue;
        }
        // Los que se pueden lanzar a mano, leídos de la copia local (sin llamar a GitHub).
        for mut f in nucleo::flujos::lanzables(&ruta.join(pre.trim_end_matches('/'))) {
            f["repo"] = json!(repo);
            lanzables.push(f);
        }
        // Los últimos fusionados, con sus ficheros y si la copia local ya los tiene (`git merge-base --is-ancestor`, solo
        // lee): si no los tiene, lo que se analizó o se leyó es de antes, y un problema en esos ficheros puede estar arreglado.
        let carpeta = if sub { ruta.to_path_buf() } else { ruta.join(pre.trim_end_matches('/')) };
        // Fecha del commit local, en UTC, para comparar con mergedAt: lo fusionado antes ya estaba aunque su commit de
        // fusión no exista en local (fusionado en otra rama, o la copia no se ha traído ese objeto).
        let fecha_local = nucleo::orden("git").arg("-C").arg(&carpeta).env("TZ", "UTC").args(["log", "-1", "--format=%cd", "--date=iso-strict-local"])
            .output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().chars().take(19).collect::<String>()).unwrap_or_default();
        // Solo los fusionados en la rama que sigue la copia (la remota de la rama actual, o la actual si no tiene): un PR
        // fusionado en otra (devel, mientras la copia sigue main) no le falta, y "Poner al día" no lo traería nunca.
        let git = |a: &[&str]| nucleo::orden("git").arg("-C").arg(&carpeta).args(a).output().ok()
            .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
        let base = git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).and_then(|u| u.split_once('/').map(|(_, r)| r.to_string()))
            .or_else(|| git(&["branch", "--show-current"]));
        let mut args = vec!["pr", "list", "-R", repo, "--state", "merged", "--limit", "15", "--json", "number,title,mergedAt,files,url,mergeCommit"];
        if let Some(b) = &base {
            args.extend(["--base", b.as_str()]);
        }
        if let Ok(l) = gh(&args) {
            for p in l.as_array().into_iter().flatten() {
                let fs: Vec<String> = p["files"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str()).filter_map(|f| nucleo::diferencia::a_la_raiz(pre, f)).collect();
                if fs.is_empty() { continue }
                let antes = p["mergedAt"].as_str().is_some_and(|f| !fecha_local.is_empty() && f.chars().take(19).collect::<String>() <= fecha_local);
                let en_copia = antes || p["mergeCommit"]["oid"].as_str().is_some_and(|oid| nucleo::orden("git").arg("-C").arg(&carpeta)
                    .args(["merge-base", "--is-ancestor", oid, "HEAD"]).output().is_ok_and(|o| o.status.success()));
                fusionados.push(json!({"repo": repo, "numero": p["number"], "titulo": p["title"], "cuando": p["mergedAt"], "url": p["url"],
                    "rutas": fs.iter().take(300).collect::<Vec<_>>(), "en_copia": en_copia, "copia": fecha_local}));
            }
        }
        if let Ok(l) = gh(&["run", "list", "-R", repo, "--limit", "30", "--json", "workflowName,status,conclusion,createdAt,headBranch,url,event,displayTitle"]) {
            let mut vistos = std::collections::HashSet::new();
            for r in l.as_array().into_iter().flatten() {
                let flujo = r["workflowName"].as_str().unwrap_or("");
                let fl = flujo.to_lowercase();
                // Despliegues: por el nombre del flujo. De cada flujo, solo la última ejecución.
                if !nucleo::flujos::es_despliegue(&fl) || !vistos.insert(flujo.to_string()) {
                    continue;
                }
                despliegues.push(json!({"repo": repo, "flujo": flujo, "estado": r["status"], "resultado": r["conclusion"], "rama": r["headBranch"],
                    "cuando": r["createdAt"], "url": r["url"], "titulo": r["displayTitle"], "evento": r["event"]}));
            }
        }
    }
    // Los PR que revisan los cambios aún sin decidir y que ya no están abiertos (fusionados o cerrados): ya no queda nada
    // que decidir. Se pregunta uno a uno porque `fusionados` solo trae los 15 últimos de la rama que sigue la copia.
    let abiertos: std::collections::HashSet<String> = prs.iter().map(|p| format!("{}#{}", p["repo"].as_str().unwrap_or(""), p["numero"])).collect();
    let mut pr_cerrados = Vec::new();
    for c in fusionado["cambios"].as_array().into_iter().flatten() {
        let Some(id) = c["pr"].as_str() else { continue };
        if c["estado"] == "rechazado" || crate::ya_hecho::cambio_aplicado(c) || abiertos.contains(id) {
            continue;
        }
        let Some((repo, n)) = id.rsplit_once('#') else { continue };
        if !rs.iter().any(|(_, r)| r == repo) {
            continue;
        }
        if let Ok(p) = ver_pr(repo, n, "state,mergedAt,closedAt") {
            if p["state"] == "MERGED" || p["state"] == "CLOSED" {
                pr_cerrados.push(json!({"pr": id, "estado": p["state"], "cuando": if p["state"] == "MERGED" { &p["mergedAt"] } else { &p["closedAt"] }}));
            }
        }
    }
    let v = json!({"repos": rs.iter().map(|x| &x.1).collect::<Vec<_>>(), "prs": prs, "fusionados": fusionados, "pr_cerrados": pr_cerrados, "issues": issues, "despliegues": despliegues, "lanzables": lanzables, "errores": errores,
        "leido": crate::servidor::hora(), "leido_ts": crate::servidor::ts()});
    CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(sis.to_string(), (Instant::now(), v.clone()));
    v
}

/// Cómo va un PR abierto, en pocas palabras: lo que le falta para fusionarse.
pub fn como_va(p: &Value) -> &'static str {
    if p["borrador"] == true { return "borrador" }
    match (p["checks"].as_str().unwrap_or(""), p["revision"].as_str().unwrap_or("")) {
        ("fallan", _) => "las pruebas fallan",
        ("en curso", _) => "pruebas en marcha",
        (_, "CHANGES_REQUESTED") => "piden cambios",
        (_, "APPROVED") => "aprobado, falta fusionarlo",
        ("sin pruebas", _) => "sin pruebas, espera revisión",
        _ => "pasa las pruebas y espera revisión",
    }
}

static CABEZAS: Mutex<Option<HashMap<String, (Instant, std::collections::HashSet<String>)>>> = Mutex::new(None);

/// Las ramas que tienen o tuvieron un PR en un repositorio (abierto, fusionado o cerrado), guardadas 2 minutos.
fn ramas_con_pr(repo: &str) -> Option<std::collections::HashSet<String>> {
    if let Some((t, v)) = CABEZAS.lock().unwrap().as_ref().and_then(|c| c.get(repo)).cloned() {
        if t.elapsed() < DURA { return Some(v) }
    }
    let l = gh(&["pr", "list", "-R", repo, "--state", "all", "--limit", "300", "--json", "headRefName"]).ok()?;
    let v: std::collections::HashSet<String> = l.as_array().into_iter().flatten().filter_map(|p| p["headRefName"].as_str().map(String::from)).collect();
    CABEZAS.lock().unwrap().get_or_insert_with(HashMap::new).insert(repo.to_string(), (Instant::now(), v.clone()));
    Some(v)
}

/// Lo sin cerrar (nucleo::pendiente::todos) con las ramas subidas que de verdad no tienen PR: las que lo tienen o lo
/// tuvieron se quitan. Si GitHub no contesta, no se acusa a ninguna (no se sabe). Los repositorios a los que ya no les
/// queda nada salen de la lista.
pub fn sin_pr(v: Vec<Value>) -> Vec<Value> {
    let mut v: Vec<Value> = v.into_iter().filter_map(|mut p| {
        if p["subidas"].as_array().is_some_and(|s| !s.is_empty()) {
            let con = p["raiz"].as_str().and_then(|r| remoto(Path::new(r))).and_then(|repo| ramas_con_pr(&repo));
            let quedan: Vec<Value> = match con {
                Some(c) => p["subidas"].as_array().into_iter().flatten().filter(|s| !c.contains(s["rama"].as_str().unwrap_or(""))).cloned().collect(),
                None => Vec::new(),
            };
            p["subidas"] = json!(quedan);
        }
        nucleo::pendiente::recontar(&mut p).then_some(p)
    }).collect();
    v.sort_by_key(|p| std::cmp::Reverse(p["edad"].as_u64().unwrap_or(0)));
    v
}

/// Parejas de PR abiertos (no borradores) del mismo repositorio que tocan algún fichero en común, con esos ficheros.
pub fn choques(prs: &[Value]) -> Vec<(i64, i64, Vec<String>)> {
    let rutas = |p: &Value| p["rutas"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>();
    let vivos: Vec<&Value> = prs.iter().filter(|p| p["borrador"] != true).collect();
    let mut out = Vec::new();
    for (i, a) in vivos.iter().enumerate() {
        let ra = rutas(a);
        for b in &vivos[i + 1..] {
            if a["repo"] != b["repo"] { continue }
            let comun: Vec<String> = rutas(b).into_iter().filter(|r| ra.contains(r)).collect();
            if !comun.is_empty() { out.push((a["numero"].as_i64().unwrap_or(0), b["numero"].as_i64().unwrap_or(0), comun)); }
        }
    }
    out
}

/// PR abiertos que cambian el código de un problema abierto y concreto del modelo (hasta tres sitios citados; los que
/// agrupan decenas de ficheros coincidirían con casi todo): número del PR y frases, de más a menos grave.
pub fn problemas_de_prs(prs: &[Value], m: &Value) -> Vec<(i64, Vec<String>)> {
    let peso = |g: &str| match g { "alta" => 0, "media" => 1, "baja" => 2, _ => 3 };
    let mut abiertos: Vec<&Value> = m["hallazgos"].as_array().into_iter().flatten()
        .filter(|h| !["arreglado", "aceptado"].contains(&h["estado"].as_str().unwrap_or("")))
        .filter(|h| h["codigo"].as_array().is_some_and(|c| !c.is_empty() && c.len() <= 3)).collect();
    abiertos.sort_by_key(|h| peso(h["gravedad"].as_str().unwrap_or("")));
    let mut out = Vec::new();
    for p in prs {
        let rutas: Vec<&str> = p["rutas"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let hs: Vec<String> = abiertos.iter().filter(|h| h["codigo"].as_array().into_iter().flatten().any(|c| c["ruta"].as_str().is_some_and(|r| rutas.contains(&r))))
            .map(|h| format!("[{}] {}", h["gravedad"].as_str().unwrap_or("?"), h["frase"].as_str().unwrap_or(""))).collect();
        if !hs.is_empty() { out.push((p["numero"].as_i64().unwrap_or(0), hs)); }
    }
    out
}

/// Lo mismo, como texto corto para la IA.
pub fn texto(v: &Value) -> String {
    let mut o = format!("# GitHub ({})\n", v["repos"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default());
    let l = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    o.push_str(&format!("\n## Pull requests abiertos ({})\n", l("prs").len()));
    for p in l("prs") {
        o.push_str(&format!("- {}#{} {} [{} -> {}] pruebas: {}; revisión: {}; {} ficheros; piezas: {}\n", p["repo"].as_str().unwrap_or(""), p["numero"],
            p["titulo"].as_str().unwrap_or(""), p["rama"].as_str().unwrap_or(""), p["base"].as_str().unwrap_or(""), p["checks"].as_str().unwrap_or(""),
            p["revision"].as_str().filter(|x| !x.is_empty()).unwrap_or("pendiente"), p["ficheros"], lista(&p["piezas"])));
    }
    let ch = choques(&l("prs"));
    if !ch.is_empty() {
        o.push_str("\n## PR que comparten ficheros (el segundo en fusionarse puede chocar; propón un orden)\n");
        for (a, b, fs) in ch {
            o.push_str(&format!("- #{a} y #{b}: {}{}\n", fs.iter().take(5).cloned().collect::<Vec<_>>().join(", "), if fs.len() > 5 { format!(" y {} más", fs.len() - 5) } else { String::new() }));
        }
    }
    o.push_str(&format!("\n## Issues abiertas ({})\n", l("issues").len()));
    for i in l("issues") {
        o.push_str(&format!("- {}#{} {}; piezas: {}\n", i["repo"].as_str().unwrap_or(""), i["numero"], i["titulo"].as_str().unwrap_or(""), lista(&i["piezas"])));
    }
    if !l("despliegues").is_empty() {
        o.push_str("\n## Último despliegue de cada flujo\n");
        for d in l("despliegues") {
            o.push_str(&format!("- {} · {}: {} {} ({}, rama {})\n", d["repo"].as_str().unwrap_or(""), d["flujo"].as_str().unwrap_or(""), d["estado"].as_str().unwrap_or(""),
                d["resultado"].as_str().unwrap_or(""), d["cuando"].as_str().unwrap_or(""), d["rama"].as_str().unwrap_or("")));
        }
    }
    if !l("lanzables").is_empty() {
        o.push_str("\n## Despliegues que se lanzan a mano (solo con aprobación de la persona)\n");
        for d in l("lanzables") {
            o.push_str(&format!("- {} · {} (.github/workflows/{}); entornos: {}; entradas: {}\n", d["repo"].as_str().unwrap_or(""), d["flujo"].as_str().unwrap_or(""),
                d["fichero"].as_str().unwrap_or(""), lista(&d["entornos"]),
                d["entradas"].as_array().map(|a| a.iter().filter_map(|x| x["nombre"].as_str()).collect::<Vec<_>>().join(", ")).filter(|x| !x.is_empty()).unwrap_or("ninguna".into())));
        }
    }
    for e in l("errores") {
        o.push_str(&format!("(aviso: {})\n", e.as_str().unwrap_or("")));
    }
    o
}

fn lista(v: &Value) -> String {
    let l: Vec<&str> = v.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if l.is_empty() { "ninguna reconocida".into() } else { l.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_se_cambia_de_cuenta_si_es_por_la_cuenta() {
        assert!(es_de_la_cuenta("GraphQL: otra does not have the correct permissions to execute `MergePullRequest` (mergePullRequest)"));
        assert!(es_de_la_cuenta("GraphQL: Could not resolve to a Repository with the name 'a/b'. (repository)"));
        assert!(!es_de_la_cuenta("GraphQL: Base branch was modified. Review and try the merge again. (mergePullRequest)"));
    }

    #[test]
    fn pr_que_tocan_problemas() {
        let m = json!({"hallazgos": [{"frase": "secreto", "gravedad": "media", "codigo": [{"ruta": "a.py", "linea": 3}]},
            {"frase": "muchos", "gravedad": "baja", "codigo": [{"ruta": "a.py"}, {"ruta": "b"}, {"ruta": "c"}, {"ruta": "d"}]},
            {"frase": "ya", "gravedad": "alta", "estado": "arreglado", "codigo": [{"ruta": "a.py"}]}]});
        let prs = vec![json!({"numero": 1, "rutas": ["a.py"]}), json!({"numero": 2, "rutas": ["z.py"]})];
        assert_eq!(problemas_de_prs(&prs, &m), vec![(1, vec!["[media] secreto".to_string()])]);
    }

    #[test]
    fn parejas_que_chocan() {
        let prs = vec![json!({"repo": "r", "numero": 1, "rutas": ["a.py", "b.py"]}), json!({"repo": "r", "numero": 2, "rutas": ["b.py"]}),
            json!({"repo": "r", "numero": 3, "rutas": ["b.py"], "borrador": true}), json!({"repo": "otro", "numero": 4, "rutas": ["a.py"]})];
        assert_eq!(choques(&prs), vec![(1, 2, vec!["b.py".to_string()])]);
    }

    #[test]
    fn saca_el_slug() {
        assert_eq!(slug("git@github.com-secundaria:Empresa-Ejemplo-S-L/fichajes-core.git").as_deref(), Some("Empresa-Ejemplo-S-L/fichajes-core"));
        assert_eq!(slug("https://github.com/FreeMEM/dashos").as_deref(), Some("FreeMEM/dashos"));
        assert_eq!(slug("git@gitlab.com:a/b.git"), None);
    }

    #[test]
    fn fusionar_solo_si_nada_cambio() {
        let c = "a".repeat(40);
        let ok = json!({"state": "OPEN", "isDraft": false, "headRefOid": c, "statusCheckRollup": [], "mergeable": "MERGEABLE"});
        // Sin pruebas automáticas se puede: no es lo mismo que "no han terminado".
        assert_eq!(impide_fusionar(&ok, &c), None);
        let con = |k: &str, v: Value| { let mut p = ok.clone(); p[k] = v; impide_fusionar(&p, &c) };
        assert!(con("headRefOid", json!("b".repeat(40))).unwrap().contains("ha cambiado"));
        assert!(con("isDraft", json!(true)).unwrap().contains("borrador"));
        assert!(con("statusCheckRollup", json!([{"conclusion": "FAILURE"}])).unwrap().contains("fallan"));
        assert!(con("statusCheckRollup", json!([{"status": "IN_PROGRESS", "conclusion": ""}])).unwrap().contains("no han terminado"));
        assert!(con("mergeable", json!("CONFLICTING")).unwrap().contains("choca"));
        assert!(con("mergeable", json!("UNKNOWN")).unwrap().contains("calculando"));
        assert!(con("state", json!("MERGED")).unwrap().contains("ya está fusionado"));
        assert_eq!(con("statusCheckRollup", json!([{"conclusion": "SUCCESS"}])), None);
        // Sin el commit que vio la persona, o de otro repo, ni se pregunta a GitHub.
        assert!(fusionar(Path::new("/nada"), "FreeMEM/pactocode", 4, "123").unwrap_err().contains("qué commit"));
        assert!(fusionar(Path::new("/nada"), "FreeMEM/pactocode", 4, &c).unwrap_err().contains("no es un repo de este sistema"));
    }
}
