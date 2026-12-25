//! Trabajo sin cerrar: lo que está en tu máquina y no en GitHub. Con muchos proyectos a la vez es fácil olvidar un
//! cambio sin commit, unos commits sin subir, una rama que nunca llegó a GitHub, una rama subida a la que nunca se le
//! abrió su PR (aquí solo las candidatas: si tienen PR lo mira `escritorio::github::sin_pr`) o un `git stash`. Aquí se cuenta, por
//! repositorio (cada uno una vez aunque varios sistemas lo compartan), en todas sus carpetas de trabajo (`git worktree`,
//! también las de las tareas). Solo lee: `git worktree list`, `status --porcelain`, `for-each-ref`, `rev-list`, `log`,
//! `remote` y `stash list`.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Lo que lleva sin cerrar más de esto (en segundos) ya no es trabajo en curso: es lo que se olvida.
pub const OLVIDO: u64 = 24 * 3600;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let o = crate::orden("git").arg("-C").arg(dir).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

fn ahora() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "hace 3 h", "hace 5 días".
pub fn hace(seg: u64) -> String {
    match seg / 3600 {
        0 => format!("hace {} min", (seg / 60).max(1)),
        h if h < 48 => format!("hace {h} h"),
        h => format!("hace {} días", h / 24),
    }
}

/// Cambios sin commit de una carpeta de trabajo: cuántos ficheros y cuánto hace que cambió el más viejo de ellos.
fn sin_commit(dir: &Path) -> (u64, u64) {
    let st = git(dir, &["status", "--porcelain", "--untracked-files=normal"]).unwrap_or_default();
    let (mut n, mut viejo) = (0, 0);
    let t0 = ahora();
    for l in st.lines().filter(|l| l.len() > 3) {
        n += 1;
        // "R  viejo -> nuevo": vale el nuevo. Un fichero borrado no tiene fecha.
        let f = l[3..].rsplit(" -> ").next().unwrap_or("").trim_matches('"');
        let t = std::fs::symlink_metadata(dir.join(f)).and_then(|m| m.modified()).ok()
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs());
        if let Some(t) = t { viejo = viejo.max(t0.saturating_sub(t)); }
    }
    (n, viejo)
}

/// Lo pendiente de un repositorio, o None si no es un repositorio de git o no tiene nada sin cerrar.
pub fn repo(dir: &Path) -> Option<Value> {
    let raiz = PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"])?);
    let t0 = ahora();
    let con_remoto = !git(&raiz, &["remote"]).unwrap_or_default().trim().is_empty();
    let mut viejo = 0u64;

    // Cada carpeta de trabajo (la principal y las de `git worktree add`), con su rama.
    let mut carpetas = Vec::new();
    let lista = git(&raiz, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    for bloque in lista.split("\n\n") {
        let mut ruta = None;
        let mut rama = String::new();
        for l in bloque.lines() {
            if let Some(r) = l.strip_prefix("worktree ") { ruta = Some(PathBuf::from(r)); }
            if let Some(r) = l.strip_prefix("branch refs/heads/") { rama = r.to_string(); }
            if l == "detached" { rama = "(sin rama)".into(); }
        }
        let Some(ruta) = ruta.filter(|r| r.is_dir()) else { continue };
        let (n, edad) = sin_commit(&ruta);
        if n == 0 { continue }
        viejo = viejo.max(edad);
        carpetas.push(json!({"carpeta": ruta, "principal": ruta == raiz, "rama": rama, "ficheros": n, "edad": edad}));
    }

    // Ramas con commits que no están en GitHub: por delante de su rama remota, o sin rama remota y con commits que no
    // tiene ninguna rama remota (las ya fusionadas y borradas en GitHub no cuentan: su trabajo está allí).
    let mut ramas = Vec::new();
    if con_remoto {
        let refs = git(&raiz, &["for-each-ref", "--format=%(refname:short)\t%(upstream:short)\t%(upstream:track)", "refs/heads"]).unwrap_or_default();
        for l in refs.lines() {
            let c: Vec<&str> = l.split('\t').collect();
            let (rama, arriba, pista) = (c[0], c.get(1).copied().unwrap_or(""), c.get(2).copied().unwrap_or(""));
            let sin_remota = arriba.is_empty() || pista.contains("gone");
            let rango = if sin_remota { None } else { Some(format!("{arriba}..{rama}")) };
            let args: Vec<&str> = match &rango { Some(r) => vec!["log", "--format=%ct", r.as_str()], None => vec!["log", "--format=%ct", rama, "--not", "--remotes"] };
            let fechas: Vec<u64> = git(&raiz, &args).unwrap_or_default().lines().filter_map(|x| x.trim().parse().ok()).collect();
            if fechas.is_empty() { continue }
            let edad = t0.saturating_sub(*fechas.iter().min().unwrap());
            viejo = viejo.max(edad);
            ramas.push(json!({"rama": rama, "commits": fechas.len(), "sin_remota": sin_remota, "edad": edad}));
        }
    }

    // Ramas subidas con trabajo que no está en la rama principal de GitHub: candidatas a "en GitHub sin PR" (se trabaja
    // con PR, no subiendo a la principal). Aquí no se sabe si tienen PR; no cuentan para la edad hasta que se compruebe.
    let mut subidas = Vec::new();
    let principal = if con_remoto { rama_principal(&raiz) } else { None };
    if let Some(pr) = &principal {
        let corto = pr.split_once('/').map(|x| x.1).unwrap_or(pr);
        let refs = git(&raiz, &["for-each-ref", "--format=%(refname:short)\t%(upstream:short)\t%(upstream:track)", "refs/heads"]).unwrap_or_default();
        for l in refs.lines() {
            let c: Vec<&str> = l.split('\t').collect();
            let (rama, arriba, pista) = (c[0], c.get(1).copied().unwrap_or(""), c.get(2).copied().unwrap_or(""));
            if rama == corto || arriba.is_empty() || pista.contains("gone") || arriba == pr.as_str() { continue }
            let rango = format!("{pr}..{arriba}");
            let fechas: Vec<u64> = git(&raiz, &["log", "--format=%ct", &rango]).unwrap_or_default().lines().filter_map(|x| x.trim().parse().ok()).collect();
            if fechas.is_empty() { continue }
            subidas.push(json!({"rama": rama, "remota": arriba, "commits": fechas.len(), "edad": t0.saturating_sub(*fechas.iter().min().unwrap())}));
        }
    }

    // git stash: lo que se apartó "un momento".
    let stash = git(&raiz, &["stash", "list", "--format=%ct"]).unwrap_or_default();
    let stashes: Vec<u64> = stash.lines().filter_map(|x| x.trim().parse().ok()).collect();
    if let Some(t) = stashes.iter().min() { viejo = viejo.max(t0.saturating_sub(*t)); }

    if carpetas.is_empty() && ramas.is_empty() && stashes.is_empty() && subidas.is_empty() { return None }
    let principal = principal.map(|p| p.split_once('/').map(|x| x.1.to_string()).unwrap_or(p));
    Some(json!({
        "raiz": raiz, "con_remoto": con_remoto, "carpetas": carpetas, "ramas": ramas, "stashes": stashes.len(),
        "subidas": subidas, "principal": principal, "edad_base": viejo, "edad": viejo, "olvidado": viejo > OLVIDO,
    }))
}

/// La rama principal en el remoto ("origin/main"): la que dice origin/HEAD o, sin ella, origin/main u origin/master.
fn rama_principal(raiz: &Path) -> Option<String> {
    if let Some(h) = git(raiz, &["rev-parse", "--abbrev-ref", "origin/HEAD"]).filter(|h| h != "origin/HEAD" && !h.is_empty()) {
        return Some(h);
    }
    ["origin/main", "origin/master"].into_iter().find(|r| git(raiz, &["rev-parse", "--verify", "-q", r]).is_some()).map(String::from)
}

/// Tras quitar de `subidas` las ramas que ya tienen PR: rehace la edad y dice si al repositorio le queda algo sin cerrar.
pub fn recontar(p: &mut Value) -> bool {
    let sub = p["subidas"].as_array().map(|v| v.iter().filter_map(|s| s["edad"].as_u64()).max().unwrap_or(0)).unwrap_or(0);
    let viejo = p["edad_base"].as_u64().unwrap_or(0).max(sub);
    p["edad"] = json!(viejo);
    p["olvidado"] = json!(viejo > OLVIDO);
    let vacio = |k: &str| p[k].as_array().is_none_or(|v| v.is_empty());
    !(vacio("carpetas") && vacio("ramas") && vacio("subidas") && p["stashes"].as_u64().unwrap_or(0) == 0)
}

/// Las carpetas de código de un sistema: su fuente y las que van junto a ella.
pub(crate) fn carpetas_de(m: &Value) -> Vec<PathBuf> {
    let f = &m["sistema"]["fuente"];
    f["ruta"].as_str().into_iter().chain(f["junto"].as_array().into_iter().flatten().filter_map(Value::as_str))
        .map(PathBuf::from).filter(|p| p.is_dir()).collect()
}

/// Las carpetas de un sistema con lo lejos que queda de cada una, para saber de quién es un repositorio que usan varios:
/// gana quien lo tiene como fuente, y entre ellos el de carpeta menos honda; citarlo en "junto" solo cuenta si nadie más
/// lo tiene.
pub(crate) fn cercania(m: &Value) -> Vec<(PathBuf, usize)> {
    let ruta = m["sistema"]["fuente"]["ruta"].as_str().map(PathBuf::from);
    carpetas_de(m).into_iter().map(|c| { let n = c.as_os_str().len() + if Some(&c) == ruta.as_ref() { 0 } else { 1 << 20 }; (c, n) }).collect()
}

/// El sistema que se llama como el repositorio y no dice dónde está su código (id y nombre): es suyo aunque otros lo usen.
pub(crate) fn tocayo<'a>(modelos: &[&'a Value], raiz: &Path) -> Option<(&'a str, &'a str)> {
    let n = crate::detectar::slug(raiz.file_name()?.to_str()?);
    modelos.iter().map(|m| &m["sistema"]).find(|s| s["id"] == n.as_str() && s["fuente"]["ruta"].as_str().is_none_or(str::is_empty))
        .and_then(|s| { let id = s["id"].as_str()?; Some((id, s["nombre"].as_str().unwrap_or(id))) })
}

/// Lo pendiente de todos los repositorios de unos sistemas. Cada repositorio sale una vez, con el sistema más cercano a
/// su raíz (ver cercania) y los demás que lo comparten. De más viejo a más nuevo.
pub fn todos<'a>(modelos: impl IntoIterator<Item = &'a Value>) -> Vec<Value> {
    let modelos: Vec<&Value> = modelos.into_iter().collect();
    // raíz -> (cercanía del sistema, id, nombre), y los sistemas que la comparten
    let mut duenos: BTreeMap<String, ((usize, String, String), Vec<String>)> = BTreeMap::new();
    for m in &modelos {
        let id = m["sistema"]["id"].as_str().unwrap_or("").to_string();
        if id.is_empty() || id == "agentes" { continue }
        let nombre = m["sistema"]["nombre"].as_str().unwrap_or(&id).to_string();
        for (c, lejos) in cercania(m) {
            let Some(raiz) = git(&c, &["rev-parse", "--show-toplevel"]) else { continue };
            let d = (lejos, id.clone(), nombre.clone());
            let e = duenos.entry(raiz).or_insert_with(|| (d.clone(), Vec::new()));
            if d.0 < e.0 .0 { e.0 = d; }
            if !e.1.contains(&id) { e.1.push(id.clone()); }
        }
    }
    let mut v: Vec<Value> = duenos.into_iter().filter_map(|(raiz, ((lejos, mut id, mut nombre), mut sistemas))| {
        let mut p = repo(Path::new(&raiz))?;
        if let Some((i, n)) = tocayo(&modelos, Path::new(&raiz)).filter(|_| lejos != raiz.len()) {
            (id, nombre) = (i.to_string(), n.to_string());
            sistemas.push(id.clone());
        }
        p["sistema"] = json!(id);
        p["nombre"] = json!(nombre);
        p["sistemas"] = json!(sistemas);
        Some(p)
    }).collect();
    v.sort_by_key(|p| std::cmp::Reverse(p["edad"].as_u64().unwrap_or(0)));
    v
}

/// Una frase por repositorio, para Claude y la terminal: "AmiCachy (/ruta): 42 ficheros sin commit (el más viejo, hace 5
/// días); pr1: 2 commits sin rama en GitHub; 1 stash".
pub fn frase(p: &Value) -> String {
    let mut partes = Vec::new();
    for c in p["carpetas"].as_array().into_iter().flatten() {
        let n = c["ficheros"].as_u64().unwrap_or(0);
        let donde = if c["principal"] == true { String::new() } else { format!(" en la carpeta de la rama {} ({})", c["rama"].as_str().unwrap_or(""), c["carpeta"].as_str().unwrap_or("")) };
        partes.push(format!("{n} {} sin commit{donde} (el más viejo cambió {})", if n == 1 { "fichero" } else { "ficheros" }, hace(c["edad"].as_u64().unwrap_or(0))));
    }
    for r in p["ramas"].as_array().into_iter().flatten() {
        let n = r["commits"].as_u64().unwrap_or(0);
        let que = if r["sin_remota"] == true { "sin rama en GitHub" } else { "sin subir" };
        partes.push(format!("{}: {n} {} {que} (desde {})", r["rama"].as_str().unwrap_or(""), if n == 1 { "commit" } else { "commits" }, hace(r["edad"].as_u64().unwrap_or(0))));
    }
    let base = p["principal"].as_str().unwrap_or("la rama principal");
    for r in p["subidas"].as_array().into_iter().flatten() {
        let n = r["commits"].as_u64().unwrap_or(0);
        partes.push(format!("{}: en GitHub sin PR ({n} {} que no {} en {base}, desde {})", r["rama"].as_str().unwrap_or(""),
            if n == 1 { "commit" } else { "commits" }, if n == 1 { "está" } else { "están" }, hace(r["edad"].as_u64().unwrap_or(0))));
    }
    match p["stashes"].as_u64().unwrap_or(0) { 0 => {} 1 => partes.push("1 git stash".into()), n => partes.push(format!("{n} git stash")) }
    if p["con_remoto"] == false { partes.push("el repositorio no tiene remoto: nada de esto está fuera de esta máquina".into()); }
    format!("{} ({}): {}", p["nombre"].as_str().unwrap_or(""), p["raiz"].as_str().unwrap_or(""), partes.join("; "))
}

/// El encargo para la consola de Claude Code que abre "Ciérralo": qué hay sin cerrar en ese repositorio y cómo cerrarlo
/// sin decidir por la persona. Los commits, tras su visto bueno; subir, borrar y tirar, nunca sin preguntar. Se trabaja
/// con PR: lo que se sube va en su rama y con su PR, nunca directo a la rama principal; fusionar lo decide la persona.
pub fn encargo(p: &Value) -> String {
    let otras: Vec<String> = p["carpetas"].as_array().into_iter().flatten().filter(|c| c["principal"] != true)
        .map(|c| format!("{} (rama {})", c["carpeta"].as_str().unwrap_or(""), c["rama"].as_str().unwrap_or(""))).collect();
    let mut t = format!("Ciérralo: hay trabajo sin cerrar en este repositorio. {}.\n\n", frase(p));
    if !otras.is_empty() {
        t += &format!("Hay cambios en otras carpetas de trabajo (git worktree) del mismo repositorio: {}. Míralas con git -C.\n\n", otras.join("; "));
    }
    t += "Qué te pido:\n\
1. Mira git status, git diff, las ramas y los git stash de arriba (git log de cada rama contra su remota o contra origin). Cuéntame en pocas líneas qué es cada cosa: trabajo a medias, algo listo, pruebas o restos.\n\
2. Propón cómo cerrarlo: commits agrupados por tema, cada uno con su mensaje; en qué rama va cada trabajo y qué PR abrir; qué parece sobrar. No borres nada.\n\
3. Haz los commits cuando te diga que sí. Respeta los ganchos de git: si uno lo impide por horario, no lo saltes; dime a qué hora se podrá.\n\
4. Trabajamos con PR: lo que se sube va en su propia rama (git push -u origin <rama>) y con su PR (gh pr create), nunca directo a la rama principal. Si hay commits sin subir en la principal, propón pasarlos a una rama nueva. Fusionar un PR lo decido yo.\n\
5. Subir (push), abrir un PR, crear ramas en GitHub, borrar ramas o carpetas y tirar un stash, solo si te lo confirmo uno a uno.\n";
    if p["subidas"].as_array().is_some_and(|v| !v.is_empty()) {
        t += "6. Las ramas que están en GitHub sin PR: dime qué lleva cada una y propón abrir su PR (título y descripción) o, si sobra, borrarla.\n";
    }
    if p["con_remoto"] == false {
        t += "7. Este repositorio no tiene remoto: todo está solo en esta máquina. Dímelo y propón dónde guardarlo (por ejemplo, un repositorio privado en GitHub), pero no lo crees tú.\n";
    }
    t
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn g(dir: &Path, args: &[&str]) {
        let o = crate::orden("git").arg("-C").arg(dir).args(args)
            .env("GIT_AUTHOR_NAME", "p").env("GIT_AUTHOR_EMAIL", "p@p").env("GIT_COMMITTER_NAME", "p").env("GIT_COMMITTER_EMAIL", "p@p")
            .output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    #[test]
    fn cuenta_lo_que_no_esta_en_el_remoto() {
        let base = std::env::temp_dir().join(format!("pactocode-pendiente-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (remoto, local) = (base.join("remoto.git"), base.join("local"));
        std::fs::create_dir_all(&base).unwrap();
        g(&base, &["init", "-q", "--bare", "-b", "main", remoto.to_str().unwrap()]);
        g(&base, &["clone", "-q", remoto.to_str().unwrap(), local.to_str().unwrap()]);
        g(&local, &["checkout", "-q", "-b", "main"]);
        std::fs::write(local.join("a.txt"), "1").unwrap();
        g(&local, &["add", "."]);
        g(&local, &["commit", "-q", "-m", "uno"]);
        g(&local, &["push", "-q", "-u", "origin", "main"]);
        // Limpio: nada pendiente.
        assert!(repo(&local).is_none());

        // Un commit sin subir, un fichero sin commit, una rama solo local y una carpeta de tarea con cambios.
        std::fs::write(local.join("a.txt"), "2").unwrap();
        g(&local, &["commit", "-q", "-am", "dos"]);
        std::fs::write(local.join("b.txt"), "nuevo").unwrap();
        g(&local, &["branch", "solo-aqui"]);
        let tarea = base.join("tarea");
        g(&local, &["worktree", "add", "-q", "-b", "tarea/x", tarea.to_str().unwrap()]);
        std::fs::write(tarea.join("c.txt"), "t").unwrap();

        let p = repo(&local).unwrap();
        let carpetas = p["carpetas"].as_array().unwrap();
        assert_eq!(carpetas.len(), 2);
        assert!(carpetas.iter().any(|c| c["principal"] == true && c["ficheros"] == 1));
        assert!(carpetas.iter().any(|c| c["rama"] == "tarea/x" && c["ficheros"] == 1));
        let ramas = p["ramas"].as_array().unwrap();
        assert!(ramas.iter().any(|r| r["rama"] == "main" && r["commits"] == 1 && r["sin_remota"] == false));
        assert!(ramas.iter().any(|r| r["rama"] == "solo-aqui" && r["sin_remota"] == true));
        assert!(ramas.iter().any(|r| r["rama"] == "tarea/x" && r["sin_remota"] == true));
        assert_eq!(p["olvidado"], false);
        let f = frase(&json!({"nombre": "X", "raiz": "/x", "carpetas": p["carpetas"], "ramas": p["ramas"], "stashes": 0}));
        assert!(f.contains("1 fichero sin commit") && f.contains("main: 1 commit sin subir"), "{f}");
        let mut q = p.clone();
        q["nombre"] = json!("X");
        let t = encargo(&q);
        assert!(t.contains("tarea/x") && t.contains("no lo saltes") && t.contains("uno a uno") && t.contains("gh pr create") && !t.contains("no tiene remoto"), "{t}");
        assert!(p["subidas"].as_array().unwrap().is_empty(), "{p}");

        // Una rama subida con trabajo que no está en main: candidata a "en GitHub sin PR". La principal no cuenta.
        g(&local, &["checkout", "-q", "-b", "arreglo"]);
        std::fs::write(local.join("d.txt"), "d").unwrap();
        g(&local, &["add", "d.txt"]);
        g(&local, &["commit", "-q", "-m", "arreglo"]);
        g(&local, &["push", "-q", "-u", "origin", "arreglo"]);
        g(&local, &["checkout", "-q", "main"]);
        let mut p = repo(&local).unwrap();
        let sub = p["subidas"].as_array().unwrap();
        assert_eq!(sub.len(), 1, "{p}");
        assert_eq!(sub[0]["rama"], "arreglo");
        // Sale de main con el commit "dos" sin subir: lleva los dos.
        assert_eq!(sub[0]["commits"], 2);
        assert_eq!(p["principal"], "main");
        let mut q = p.clone();
        q["nombre"] = json!("X");
        assert!(frase(&q).contains("arreglo: en GitHub sin PR (2 commits que no están en main"), "{}", frase(&q));
        assert!(encargo(&q).contains("sin PR: dime qué lleva"));
        // Si ya tiene PR, se quita y lo demás sigue contando.
        p["subidas"] = json!([]);
        assert!(recontar(&mut p));
        let _ = std::fs::remove_dir_all(&base);
    }
}
