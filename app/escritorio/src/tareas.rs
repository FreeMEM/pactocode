//! Tareas: cada encargo en su propia carpeta, un `git worktree` del repositorio de su proyecto con su rama
//! (`tarea/<nombre>`), y su consola de Claude Code abierta allí con el encargo como primer mensaje. Así varias sesiones
//! trabajan a la vez sin pisarse los ficheros. Las carpetas van en la de datos de PactoCode (`tareas/<sistema>/<nombre>`),
//! nunca dentro de los repos; lo que se sabe de cada tarea, en `tareas.json`.
//!
//! Fase 1 (UX.md, "Lo que tomamos de Orca"): crear, listar y abrir. Revisar, fusionar y descartar vienen después.

use crate::servidor::Estado;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn fichero(e: &Estado) -> PathBuf {
    e.datos.join("tareas.json")
}

fn leer(e: &Estado) -> Vec<Value> {
    std::fs::read_to_string(fichero(e)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn guardar(e: &Estado, l: &[Value]) -> Result<(), String> {
    let tmp = fichero(e).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(l).unwrap()).map_err(|x| x.to_string())?;
    std::fs::rename(&tmp, fichero(e)).map_err(|x| x.to_string())
}

/// Una orden de git en `dir`; su salida, sin el salto final.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = nucleo::orden("git").arg("-C").arg(dir).args(args).output().map_err(|x| format!("No puedo lanzar git: {x}"))?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

/// Un nombre de tarea vale como rama y como carpeta: minúsculas, cifras y guiones, de 2 a 40.
fn nombre_valido(n: &str) -> bool {
    (2..=40).contains(&n.len()) && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && !n.ends_with('-')
}

pub fn crear(e: &Arc<Estado>, sis: &str, nombre: &str, encargo: &str) -> Result<Value, String> {
    if !nombre_valido(nombre) {
        return Err("El nombre de la tarea: minúsculas, cifras y guiones (de 2 a 40), como proyectos-a-mano.".into());
    }
    let encargo = encargo.trim();
    if encargo.is_empty() {
        return Err("Falta el encargo: qué tiene que hacer y cuándo ha terminado.".into());
    }
    let (ruta, nombre_sis) = {
        let m = e.modelos.lock().unwrap().get(sis).cloned().ok_or(format!("No conozco el sistema {sis}."))?;
        let r = m["sistema"]["fuente"]["ruta"].as_str().ok_or("Este sistema no dice dónde está su código.")?.to_string();
        (PathBuf::from(r), m["sistema"]["nombre"].as_str().unwrap_or(sis).to_string())
    };
    let ruta = ruta.canonicalize().map_err(|_| format!("La carpeta {} no existe.", ruta.display()))?;
    if !ruta.is_dir() {
        return Err("Las tareas necesitan una carpeta con código (no un fichero suelto).".into());
    }
    let repo = PathBuf::from(git(&ruta, &["rev-parse", "--show-toplevel"]).map_err(|_| format!("{} no es un repositorio git.", ruta.display()))?);
    let rama = format!("tarea/{nombre}");
    if git(&repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{rama}")]).is_ok() {
        return Err(format!("Ya hay una rama {rama} en ese repositorio: elige otro nombre."));
    }
    let base = git(&repo, &["rev-parse", "HEAD"])?;
    let desde = git(&repo, &["symbolic-ref", "--short", "-q", "HEAD"]).unwrap_or_else(|_| base[..base.len().min(8)].to_string());
    let carpeta = e.datos.join("tareas").join(sis).join(nombre);
    if carpeta.exists() {
        return Err(format!("Ya existe la carpeta {}.", carpeta.display()));
    }
    std::fs::create_dir_all(carpeta.parent().unwrap()).map_err(|x| x.to_string())?;
    git(&repo, &["worktree", "add", "-b", &rama, &carpeta.to_string_lossy(), &base]).map_err(|x| format!("git worktree: {x}"))?;
    // Si el código del sistema es una subcarpeta del repositorio, la consola se abre en la misma subcarpeta.
    let dentro = ruta.strip_prefix(&repo).map(|r| carpeta.join(r)).unwrap_or_else(|_| carpeta.clone());
    let mut t = json!({"nombre": nombre, "sis": sis, "encargo": encargo, "rama": rama, "desde": desde, "base": base,
        "repo": repo, "carpeta": carpeta, "cwd": dentro, "creada": crate::servidor::ts(), "estado": "abierta"});
    let mut l = leer(e);
    l.push(t.clone());
    guardar(e, &l)?;
    // La consola, con el encargo como primer mensaje. Si no se puede abrir, la tarea queda y se abre luego a mano.
    let primer = format!("{encargo}\n\n(Tarea \"{nombre}\" de {nombre_sis}: trabajas en la rama {rama}, en una carpeta propia; \
        no cambies de rama ni toques la carpeta principal del proyecto. Haz commits en esta rama; fusionar lo decide la persona en PactoCode.)");
    match crate::terminal::abrir_en(e, sis, "agente", Some(dentro), Some(format!("Tarea {nombre}")), Some(primer)) {
        Ok(c) => {
            // En una carpeta nueva, Claude Code pregunta primero si te fías de ella, y ahí sus ganchos aún no avisan:
            // el aviso lo pone PactoCode. Si ya era de confianza, el gancho del primer mensaje ("sigue") lo quita.
            if let Some(id) = c["id"].as_u64() {
                e.poner_aviso(id, "espera", "puede que te pregunte si te fías de la carpeta de la tarea: contéstale en su consola");
            }
            t["consola"] = c["id"].clone();
            if let Some(x) = l.iter_mut().find(|x| x["sis"] == sis && x["nombre"] == nombre) {
                x["consola"] = c["id"].clone();
            }
            guardar(e, &l)?;
        }
        Err(err) => t["aviso"] = json!(format!("La tarea está creada, pero no se pudo abrir su consola: {err}")),
    }
    e.emitir("tareas", &lista(e));
    Ok(t)
}

/// Las tareas, cada una con cómo va: si su carpeta sigue, cuántos commits lleva, qué ficheros ha cambiado contra la
/// base (con lo que aún no está en un commit) y si su consola está viva.
pub fn lista(e: &Estado) -> Value {
    let cons = e.terminales.lista();
    json!(leer(e).into_iter().map(|mut t| {
        let carpeta = PathBuf::from(t["carpeta"].as_str().unwrap_or(""));
        let base = t["base"].as_str().unwrap_or("").to_string();
        if carpeta.is_dir() && !base.is_empty() {
            let commits = git(&carpeta, &["rev-list", "--count", &format!("{base}..HEAD")]).ok().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
            let ficheros: Vec<String> = git(&carpeta, &["diff", "--name-only", &base]).unwrap_or_default().lines().map(String::from).collect();
            let nuevos: Vec<String> = git(&carpeta, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default().lines().map(String::from).collect();
            let corto = git(&carpeta, &["diff", "--shortstat", &base]).unwrap_or_default();
            let sucio = !git(&carpeta, &["status", "--porcelain"]).unwrap_or_default().is_empty();
            t["commits"] = json!(commits);
            t["cambios"] = json!(corto.trim());
            t["ficheros"] = json!(ficheros.iter().chain(nuevos.iter()).take(200).collect::<Vec<_>>());
            t["sin_commit"] = json!(sucio);
        } else {
            t["estado"] = json!("sin carpeta");
        }
        let c = t["consola"].as_u64().and_then(|id| cons.as_array()?.iter().find(|x| x["id"].as_u64() == Some(id)).cloned());
        t["consola_viva"] = json!(c.as_ref().is_some_and(|c| c["viva"] == true));
        if c.is_none() {
            t["consola"] = Value::Null;
        }
        t
    }).collect::<Vec<_>>())
}

/// Tras reabrir las consolas (un apagón), la de una tarea tiene otro número.
pub fn cambiar_consola(e: &Estado, viejo: u64, nuevo: u64) {
    let mut l = leer(e);
    let mut cambia = false;
    for t in l.iter_mut().filter(|t| t["consola"].as_u64() == Some(viejo)) {
        t["consola"] = json!(nuevo);
        cambia = true;
    }
    if cambia {
        let _ = guardar(e, &l);
    }
}

/// Abre otra consola de Claude Code en la carpeta de una tarea (la suya se cerró).
pub fn abrir_consola(e: &Arc<Estado>, sis: &str, nombre: &str) -> Result<Value, String> {
    let mut l = leer(e);
    let t = l.iter_mut().find(|x| x["sis"] == sis && x["nombre"] == nombre).ok_or("No conozco esa tarea.")?;
    let cwd = PathBuf::from(t["cwd"].as_str().unwrap_or(""));
    if !cwd.is_dir() {
        return Err("La carpeta de la tarea ya no existe.".into());
    }
    let c = crate::terminal::abrir_en(e, sis, "agente", Some(cwd), Some(format!("Tarea {nombre}")), None)?;
    t["consola"] = c["id"].clone();
    guardar(e, &l)?;
    e.emitir("tareas", &lista(e));
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres() {
        assert!(nombre_valido("proyectos-a-mano") && nombre_valido("v2"));
        assert!(!nombre_valido("a") && !nombre_valido("Con-Mayus") && !nombre_valido("-x") && !nombre_valido("x-") && !nombre_valido("a/b") && !nombre_valido("con espacio"));
    }
}
