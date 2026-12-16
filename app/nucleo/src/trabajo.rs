//! Una carpeta que solo tiene worktrees de git (una por tarea, como parques-wt) no es un sistema: es el trabajo en
//! curso de otros repositorios. Se enseña así: cada carpeta es una rama, agrupada por lo que toca hacer con ella
//! (sigue viva, se puede borrar, o se puede borrar pero tiene cambios sin guardar). Todo con git de solo lectura.

use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Si al menos dos tercios de las carpetas (y un mínimo de dos) son worktrees, el modelo del trabajo en curso.
pub fn worktrees(raiz: &Path, id: &str, ahora: i64) -> Option<Value> {
    let mut dirs: Vec<_> = std::fs::read_dir(raiz).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir())
        .filter(|p| !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'))).collect();
    dirs.sort();
    let es_wt = |p: &Path| std::fs::read_to_string(p.join(".git")).is_ok_and(|t| t.starts_with("gitdir:") && t.contains("/worktrees/"));
    let wts: Vec<_> = dirs.iter().filter(|p| es_wt(p)).cloned().collect();
    if wts.len() < 2 || wts.len() * 3 < dirs.len() * 2 {
        return None;
    }
    let (mut piezas, mut repos) = (Vec::new(), std::collections::BTreeMap::<String, usize>::new());
    let (mut borrables, mut sucias, mut paradas) = (Vec::new(), Vec::new(), Vec::new());
    for d in &wts {
        let carpeta = d.file_name().unwrap().to_string_lossy().to_string();
        let comun = git(d, &["rev-parse", "--git-common-dir"]).unwrap_or_default();
        let repo = Path::new(&comun).parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "?".into());
        *repos.entry(repo.clone()).or_default() += 1;
        let rama = git(d, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
        let principal = ["origin/HEAD", "origin/main", "origin/master"].into_iter().find(|r| git(d, &["rev-parse", "--verify", "-q", r]).is_some());
        let principal_nombre = principal.and_then(|p| git(d, &["rev-parse", "--abbrev-ref", p])).unwrap_or_else(|| "la rama principal".into());
        // Cambios de la rama que no están en la principal, ni siquiera con otro hash (squash o cherry-pick).
        let propios = principal.and_then(|p| git(d, &["cherry", p, "HEAD"])).map(|t| t.lines().filter(|l| l.starts_with('+')).count());
        let sin_guardar = git(d, &["status", "--porcelain"]).map(|t| t.lines().count()).unwrap_or(0);
        let fecha: i64 = git(d, &["log", "-1", "--format=%ct"]).and_then(|t| t.parse().ok()).unwrap_or(0);
        let dias = if fecha > 0 { (ahora - fecha) / 86400 } else { -1 };
        let pid = crate::detectar::slug(&carpeta);
        let (capa, estado) = match (propios, sin_guardar) {
            (Some(0), 0) => { borrables.push(pid.clone()); ("borrar", "ya está en ".to_string() + &principal_nombre + ": se puede borrar") }
            (Some(0), n) => { sucias.push(pid.clone()); ("mirar", format!("ya está en {principal_nombre}, pero tiene {n} ficheros con cambios sin guardar")) }
            (Some(n), _) => { if dias > 14 { paradas.push(pid.clone()) } ("viva", format!("{n} cambios que no están en {principal_nombre}")) }
            (None, _) => ("viva", "sin rama principal con la que comparar".to_string()),
        };
        let mut que = format!("Rama {} de {repo}: {estado}.", if rama == "HEAD" { "suelta (sin nombre)".to_string() } else { rama.clone() });
        if dias >= 0 { que += &format!(" Último cambio hace {} días.", dias) }
        if sin_guardar > 0 && capa == "viva" { que += &format!(" {sin_guardar} ficheros sin guardar.") }
        piezas.push(json!({"id": pid, "nombre": carpeta, "tipo": "rama", "capa": capa, "que": que, "origen": "analisis",
            "codigo": [{"ruta": format!("{carpeta}/.git"), "linea": 1}]}));
    }
    let nom = |ids: &[String]| ids.iter().take(8).cloned().collect::<Vec<_>>().join(", ") + if ids.len() > 8 { "…" } else { "" };
    let mut hallazgos = Vec::new();
    if !borrables.is_empty() {
        hallazgos.push(json!({"tipo": "muerto", "gravedad": "baja", "auto": true, "verificado": true, "origen": "analisis", "piezas": borrables,
            "frase": format!("{} carpetas de trabajo ya están en la rama principal y no tienen cambios sin guardar: se pueden borrar ({}).", borrables.len(), nom(&borrables)),
            "arreglo": "git worktree remove CARPETA desde su repositorio, o /limpieza para hacerlo con todas a la vez. Borrar es cosa tuya: PactoCode no borra nada."}));
    }
    if !sucias.is_empty() {
        hallazgos.push(json!({"tipo": "incompleto", "gravedad": "baja", "auto": true, "verificado": true, "origen": "analisis", "piezas": sucias,
            "frase": format!("{} carpetas ya fusionadas tienen cambios sin guardar ({}): hay que mirarlos antes de borrarlas, o se pierden.", sucias.len(), nom(&sucias)),
            "arreglo": "git status y git diff en cada una: guardar lo que valga en una rama nueva o descartarlo."}));
    }
    if !paradas.is_empty() {
        hallazgos.push(json!({"tipo": "incompleto", "gravedad": "baja", "auto": true, "verificado": true, "origen": "analisis", "piezas": paradas,
            "frase": if paradas.len() == 1 { format!("La rama {} tiene trabajo sin fusionar y nadie la toca desde hace más de dos semanas.", paradas[0]) } else { format!("{} ramas tienen trabajo sin fusionar y nadie las toca desde hace más de dos semanas ({}).", paradas.len(), nom(&paradas)) },
            "arreglo": "Decidir si se terminan, se abren como PR o se abandonan."}));
    }
    let n_viva = piezas.iter().filter(|p| p["capa"] == "viva").count();
    let nombre = raiz.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| id.to_string());
    let lista_repos = repos.iter().map(|(r, n)| format!("{r} ({n})")).collect::<Vec<_>>().join(", ");
    Some(json!({
        "version": 0,
        "sistema": {"id": id, "nombre": nombre, "trabajo": true,
            "que": format!("Trabajo en curso: {} carpetas de trabajo (worktrees) de {lista_repos}. {n_viva} con cambios propios, {} se pueden borrar y {} tienen cambios sin guardar.", wts.len(), borrables.len(), sucias.len()),
            "fuente": {"ruta": raiz.to_string_lossy(), "repo": nombre}},
        "capas": [{"id": "viva", "nombre": "Con trabajo propio"}, {"id": "mirar", "nombre": "Fusionadas, con cambios sin guardar"}, {"id": "borrar", "nombre": "Fusionadas: se pueden borrar"}],
        "piezas": piezas, "conexiones": [], "datos": [], "promesas": [], "roles": [], "recorridos": [], "cambios": [], "hallazgos": hallazgos
    }))
}
