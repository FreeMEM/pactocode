//! Lo abierto: una fila por trabajo. Con muchos proyectos a la vez se acumulan ramas, carpetas (`git worktree`) y PR, y
//! casi todo son restos de algo ya fusionado. Aquí se junta cada rama con su carpeta, su PR y quién trabaja en ella, y se
//! dice cómo está: en marcha, te espera, espera a otro, aparcado, olvidado o terminado. Lo terminado se puede cerrar
//! (quitar la carpeta y la rama locales) solo si no se pierde nada: `cerrar` lo comprueba otra vez y apunta el commit
//! para poder recuperarlo. Las ramas de GitHub no se tocan nunca.
//!
//! `pendiente` cuenta lo contrario: lo que está en esta máquina y no en GitHub.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Sin moverse más de esto (en segundos) y sin motivo apuntado, está olvidado.
pub const OLVIDADO: u64 = 3 * 24 * 3600;
/// Recién tocado: aunque esté fusionado, puede haber alguien trabajando desde otra carpeta. No se cierra.
const RECIENTE: u64 = 2 * 3600;
/// Una rama sin commits propios más nueva que esto es un trabajo que empieza, no uno terminado.
const RECIEN_CREADA: u64 = 24 * 3600;

/// Ramas que duran siempre: no son un trabajo que se termina.
const FIJAS: [&str; 12] = ["main", "master", "devel", "develop", "development", "dev", "desarrollo", "staging", "production", "produccion", "release", "gh-pages"];

/// Lo que git ignora y se rehace solo: borrarlo con la carpeta no pierde nada.
const REGENERABLES: [&str; 35] = ["install-state.gz", "e2e-report", "staticfiles", "dev-dist", ".yarn", "test-results", "playwright-report", ".vite", ".angular", "node_modules", "target", "dist", "build", "__pycache__", ".venv", "venv", ".pytest_cache", ".mypy_cache", ".ruff_cache",
    ".next", ".nuxt", ".turbo", ".parcel-cache", ".cache", "coverage", ".coverage", "htmlcov", ".codegraph", ".gradle", ".dart_tool", ".expo",
    ".DS_Store", ".eslintcache", "tsconfig.tsbuildinfo", ".tox"];

/// Un programa abierto dentro de una carpeta: su directorio y si es un agente (o una consola de PactoCode).
#[derive(Clone, Debug)]
pub struct Dentro {
    pub cwd: PathBuf,
    pub agente: bool,
}

/// Un trabajo que se pide cerrar: su clave, el commit que se vio y lo ignorado por git que se acepta perder.
#[derive(Clone, Debug, Default)]
pub struct Pedido {
    pub clave: String,
    pub sha: String,
    pub perder: Vec<String>,
}

/// Lo que hace falta saber de fuera de git para juzgar un repositorio.
#[derive(Default)]
pub struct Contexto<'a> {
    /// Los PR del repositorio (`gh pr list --state all`), o None si no se pudo leer GitHub.
    pub prs: Option<&'a [Value]>,
    pub dentro: &'a [Dentro],
    /// Carpetas que nunca se cierran (el código del que arranca este PactoCode).
    pub protegidas: &'a [PathBuf],
    /// Lo que la persona apuntó: rama -> {"tipo": "aparcado" | "espera" | "fija" | "descartado", "quien", "motivo",
    /// "sha" (lo que se dio por terminado)}.
    pub notas: Option<&'a Value>,
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    // Sin candados opcionales: mirar no debe estorbar a un agente que está usando git en esa carpeta.
    let o = crate::orden("git").env("GIT_OPTIONAL_LOCKS", "0").arg("-C").arg(dir).args(args).output().map_err(|e| format!("No puedo lanzar git: {e}"))?;
    if !o.status.success() { return Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
    Ok(String::from_utf8_lossy(&o.stdout).trim_end().to_string())
}

fn ahora() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// La carpeta principal del repositorio de `dir` (la primera de `git worktree list`): la misma para todas sus carpetas.
pub fn principal_de(dir: &Path) -> Option<PathBuf> {
    git(dir, &["worktree", "list", "--porcelain"]).ok()?.lines().find_map(|l| l.strip_prefix("worktree ").map(PathBuf::from))
}

/// La rama contra la que se mide lo fusionado: la principal de GitHub o, sin remoto, main o master.
fn base(raiz: &Path) -> Option<String> {
    git(raiz, &["rev-parse", "--abbrev-ref", "origin/HEAD"]).ok().filter(|h| h != "origin/HEAD" && !h.is_empty())
        .or_else(|| ["origin/main", "origin/master", "main", "master"].into_iter()
            .find(|r| git(raiz, &["rev-parse", "--verify", "-q", r]).is_ok()).map(String::from))
}

struct Carpeta { ruta: PathBuf, rama: Option<String>, sha: String, bloqueada: bool, principal: bool }

fn carpetas(raiz: &Path) -> Vec<Carpeta> {
    let mut v = Vec::new();
    for (i, b) in git(raiz, &["worktree", "list", "--porcelain"]).unwrap_or_default().split("\n\n").enumerate() {
        let campo = |p: &str| b.lines().find_map(|l| l.strip_prefix(p)).map(String::from);
        let Some(ruta) = campo("worktree ") else { continue };
        if b.lines().any(|l| l == "bare") { continue }
        v.push(Carpeta { ruta: ruta.into(), rama: campo("branch refs/heads/"), sha: campo("HEAD ").unwrap_or_default(),
            bloqueada: b.lines().any(|l| l == "locked" || l.starts_with("locked ")), principal: i == 0 });
    }
    v
}

/// Las fechas de un reflog (la primera y la última) y si solo dice que la rama se creó.
fn reflog(f: &Path) -> Option<(u64, u64, bool)> {
    let t = std::fs::read_to_string(f).ok()?;
    let fecha = |l: &str| l.split('\t').next()?.rsplit(' ').nth(1)?.parse::<u64>().ok();
    let ls: Vec<&str> = t.lines().filter(|l| !l.is_empty()).collect();
    let creada = ls.iter().all(|l| l.split('\t').nth(1).is_some_and(|m| m.starts_with("branch: Created")));
    Some((fecha(ls.first()?)?, fecha(ls.last()?)?, creada))
}

/// Lo que hay en una carpeta de trabajo y no está en un commit.
#[derive(Default)]
struct Suelto {
    /// Ficheros sin commit, y cuándo cambió el más nuevo.
    ficheros: u64,
    nuevo: u64,
    /// Lo que git ignora.
    ignorado: Vec<String>,
    /// Enlaces a cosas que se rehacen (un node_modules prestado de otra carpeta) que git no ignora: no son trabajo.
    enlaces: Vec<String>,
    error: Option<String>,
}

fn regenerable(f: &str) -> bool {
    let f = f.trim_end_matches('/');
    let nombre = f.rsplit('/').next().unwrap_or("");
    // Las sesiones que guardan las pruebas de navegador: solo dentro de e2e, que en otro sitio pueden ser otra cosa.
    REGENERABLES.contains(&nombre) || nombre.ends_with(".pyc") || nombre.ends_with(".egg-info") || f.ends_with("e2e/.sesiones")
}

fn es_enlace(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn suelto(dir: &Path) -> Suelto {
    let st = match git(dir, &["status", "--porcelain", "--ignored", "--untracked-files=normal"]) {
        Ok(s) => s,
        Err(e) => return Suelto { error: Some(e), ..Default::default() },
    };
    let mut s = Suelto::default();
    // `git` recorta el final, no el principio: la primera línea conserva su espacio.
    for l in st.lines().filter(|l| l.len() > 3) {
        let f = l[3..].rsplit(" -> ").next().unwrap_or("").trim_matches('"');
        if l.starts_with("!! ") { s.ignorado.push(f.into()); continue }
        if l.starts_with("?? ") && regenerable(f) && es_enlace(&dir.join(f)) { s.enlaces.push(f.into()); continue }
        s.ficheros += 1;
        if let Some(t) = std::fs::symlink_metadata(dir.join(f)).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()) {
            s.nuevo = s.nuevo.max(t.as_secs());
        }
    }
    s
}

/// Si al borrar `f` se perdería algo que no se rehace solo ni está igual en la carpeta principal (el .env de siempre).
/// Ante la duda (una carpeta enorme, un fichero que no se puede leer), sí.
fn se_perderia(f: &Path, en_principal: &Path, quedan: &mut u32) -> bool {
    if regenerable(&f.to_string_lossy()) { return false }
    if *quedan == 0 { return true }
    *quedan -= 1;
    let Ok(m) = std::fs::symlink_metadata(f) else { return true };
    if m.file_type().is_symlink() { return false }
    if m.is_dir() {
        let Ok(d) = std::fs::read_dir(f) else { return true };
        return d.flatten().any(|e| se_perderia(&e.path(), &en_principal.join(e.file_name()), quedan));
    }
    !(std::fs::metadata(en_principal).is_ok_and(|p| p.len() == m.len()) && std::fs::read(f).ok().is_some_and(|a| std::fs::read(en_principal).is_ok_and(|b| a == b)))
}

/// El nombre de una rama o el título de un PR sin la coletilla de "la copia para devel": con la rama hermana comparte trabajo.
fn sin_devel(t: &str) -> String {
    let mut t = t.trim().to_lowercase();
    for c in ["-a-devel", "-devel", "-a-develop", "-develop", "(a devel)", "(devel)", "→ devel", "· devel"] {
        if let Some(x) = t.strip_suffix(c) { t = x.trim_end().to_string(); }
    }
    t
}

/// Un PR abierto en una cadena: PR que van uno encima de otro, porque la base de cada uno es la rama del anterior. Es un
/// solo trabajo partido en piezas, y solo se puede fusionar en orden.
struct Eslabon { primero: u64, hondo: u64, sobre: Option<u64> }

/// Las cadenas de los PR abiertos, por número de PR. Los sueltos no están.
fn cadenas(prs: &[Value]) -> HashMap<u64, Eslabon> {
    let n = |p: &Value| p["number"].as_u64().unwrap_or(0);
    let abiertos: Vec<&Value> = prs.iter().filter(|p| p["state"] == "OPEN" && p["isCrossRepository"] != true).collect();
    let mut de_rama: HashMap<&str, &Value> = HashMap::new();
    for p in &abiertos {
        let r = de_rama.entry(p["headRefName"].as_str().unwrap_or("")).or_insert(p);
        if n(p) < n(r) { *r = p; }
    }
    let encima = |p: &Value| de_rama.get(p["baseRefName"].as_str().unwrap_or("")).copied().filter(|b| n(b) != n(p));
    let mut v: HashMap<u64, Eslabon> = HashMap::new();
    for p in &abiertos {
        let (mut x, mut hondo) = (*p, 0u64);
        // Con tope: dos PR pueden apuntarse uno a otro.
        while let Some(b) = encima(x).filter(|_| hondo <= abiertos.len() as u64) { x = b; hondo += 1; }
        v.insert(n(p), Eslabon { primero: n(x), hondo, sobre: encima(p).map(n) });
    }
    let mut largo: HashMap<u64, u64> = HashMap::new();
    for e in v.values() { *largo.entry(e.primero).or_default() += 1; }
    v.retain(|_, e| largo[&e.primero] > 1);
    v
}

/// La rama a la que tiene que llegar un PR: la de debajo de toda su cadena. También si la de debajo ya se fusionó y él
/// sigue apuntando a ella: fusionarlo ahí lo dejaría en una rama muerta.
fn destino(prs: &[Value], base: &str) -> String {
    let mut b = base.to_string();
    for _ in 0..=prs.len() {
        if FIJAS.contains(&b.as_str()) { break }
        let de = |estado: &str| prs.iter().filter(|p| p["isCrossRepository"] != true && p["state"] == estado && p["headRefName"] == b.as_str())
            .filter_map(|p| p["baseRefName"].as_str()).find(|x| *x != b).map(String::from);
        match de("OPEN").or_else(|| de("MERGED")) { Some(x) => b = x, None => break }
    }
    b
}

fn plural(n: u64, uno: &str, varios: &str) -> String {
    format!("{n} {}", if n == 1 { uno } else { varios })
}

/// Lo abierto de un repositorio: sus filas, de lo que pide algo a lo terminado, o None si no es de git o no hay nada.
pub fn repo(dir: &Path, cx: &Contexto) -> Option<Value> {
    let t0 = ahora();
    let cs = carpetas(dir);
    let raiz = cs.iter().find(|c| c.principal).map(|c| c.ruta.clone()).or_else(|| principal_de(dir))?;
    let comun = PathBuf::from(git(&raiz, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?);
    let base = base(&raiz);
    let base_corta = base.as_deref().map(|b| b.strip_prefix("origin/").unwrap_or(b).to_string()).unwrap_or_default();
    let fija = |r: &str| r == base_corta || FIJAS.contains(&r);
    let fusionadas: HashSet<String> = base.as_deref().and_then(|b| git(&raiz, &["for-each-ref", "--merged", b, "--format=%(refname:short)", "refs/heads"]).ok())
        .unwrap_or_default().lines().map(String::from).collect();
    let con_remoto = git(&raiz, &["remote"]).is_ok_and(|r| !r.is_empty());

    // Los PR por rama. Uno de una bifurcación puede llamarse igual que una rama de aquí: no es ella.
    let mut por_rama: HashMap<&str, Vec<&Value>> = HashMap::new();
    for p in cx.prs.into_iter().flatten().filter(|p| p["isCrossRepository"] != true) {
        por_rama.entry(p["headRefName"].as_str().unwrap_or("")).or_default().push(p);
    }
    let cubre = |p: &Value, sha: &str| p["headRefOid"].as_str().is_some_and(|c| c == sha || git(&raiz, &["merge-base", "--is-ancestor", sha, c]).is_ok());

    let refs = git(&raiz, &["for-each-ref", "--format=%(refname:short)%09%(objectname)%09%(committerdate:unix)%09%(contents:subject)", "refs/heads"]).unwrap_or_default();
    let mut trabajos: Vec<(Option<String>, String, u64, String, Option<&Carpeta>)> = refs.lines().filter_map(|l| {
        let c: Vec<&str> = l.splitn(4, '\t').collect();
        let r = c.first()?.to_string();
        let en = cs.iter().find(|x| x.rama.as_deref() == Some(r.as_str()));
        Some((Some(r), c.get(1)?.to_string(), c.get(2)?.parse().unwrap_or(0), c.get(3).unwrap_or(&"").to_string(), en))
    }).collect();
    // Las carpetas sin rama (HEAD suelto) también ocupan sitio.
    for c in cs.iter().filter(|c| c.rama.is_none() && !c.principal) {
        let t = git(&raiz, &["log", "-1", "--format=%ct%x09%s", &c.sha]).unwrap_or_default();
        let (f, s) = t.split_once('\t').unwrap_or(("0", ""));
        trabajos.push((None, c.sha.clone(), f.parse().unwrap_or(0), s.to_string(), Some(c)));
    }

    let sueltos: HashMap<&Path, Suelto> = std::thread::scope(|s| {
        let hilos: Vec<_> = cs.iter().filter(|c| c.ruta.is_dir()).map(|c| (c.ruta.as_path(), s.spawn(|| suelto(&c.ruta)))).collect();
        hilos.into_iter().map(|(r, h)| (r, h.join().unwrap_or_else(|_| Suelto { error: Some("no se pudo mirar".into()), ..Default::default() }))).collect()
    });
    // Quién toma prestado algo de quién: (carpeta con el enlace, a dónde lleva).
    let prestado: Vec<(&Path, PathBuf)> = sueltos.iter().flat_map(|(d, s)| s.enlaces.iter().chain(&s.ignorado).map(|f| d.join(f.trim_end_matches('/')))
        .filter(|p| es_enlace(p)).filter_map(|p| p.canonicalize().ok()).map(|a| (*d, a))).filter(|(d, a)| !a.starts_with(d)).collect();
    let nada = Suelto::default();
    let mut filas = Vec::new();
    let mut locales = HashSet::new();
    for (rama, sha, fecha, asunto, carpeta) in trabajos {
        if let Some(r) = &rama { locales.insert(r.clone()); }
        let existe = carpeta.is_some_and(|c| c.ruta.is_dir());
        let sue = carpeta.and_then(|c| sueltos.get(c.ruta.as_path())).unwrap_or(&nada);
        let ficheros = sue.ficheros;
        let es_fija = rama.as_deref().is_some_and(fija);
        let solo_aqui = |r: &str| if con_remoto { git(&raiz, &["rev-list", "--count", r, "--not", "--remotes"]).ok().and_then(|n| n.parse().ok()).unwrap_or(0) } else { 0u64 };
        let en_base = match &rama { Some(r) => fusionadas.contains(r), None => base.as_deref().is_some_and(|b| git(&raiz, &["merge-base", "--is-ancestor", &sha, b]).is_ok()) };
        let sin_subir = if en_base { 0 } else { solo_aqui(&sha) };
        // Una rama de las de siempre solo sale si tiene algo sin guardar o sin subir.
        if es_fija && ficheros == 0 && sin_subir == 0 { continue }
        let log = rama.as_ref().and_then(|r| reflog(&comun.join("logs/refs/heads").join(r)));
        // Lo último que pasó en la carpeta (commit, cambio de rama): su propio HEAD.
        let cabeza = carpeta.filter(|_| existe).and_then(|c| {
            let g = c.ruta.join(".git");
            let g = if g.is_dir() { g } else { PathBuf::from(std::fs::read_to_string(&g).ok()?.strip_prefix("gitdir: ")?.trim()) };
            reflog(&g.join("logs/HEAD")).map(|x| x.1)
        }).unwrap_or(0);
        let ultimo = fecha.max(sue.nuevo).max(cabeza).max(log.map(|l| l.1).unwrap_or(0));
        let quieto = t0.saturating_sub(ultimo);

        let mis = rama.as_deref().and_then(|r| por_rama.get(r)).cloned().unwrap_or_default();
        let abierto = mis.iter().find(|p| p["state"] == "OPEN").copied();
        let por_pr = mis.iter().find(|p| p["state"] == "MERGED" && p["baseRefName"] == base_corta.as_str() && cubre(p, &sha)).copied();
        let en_otra = mis.iter().find(|p| p["state"] == "MERGED" && p["baseRefName"] != base_corta.as_str() && p["baseRefName"].as_str().is_some_and(fija) && cubre(p, &sha)).copied();
        let nueva = en_base && log.is_some_and(|(creada, _, sola)| sola && t0.saturating_sub(creada) < RECIEN_CREADA);
        // Su trabajo ya entró en la principal con otros commits (aplastado, o traído suelto). Con fusiones dentro no se
        // sabe: al resolver un choque puede haber cambios que solo estén ahí.
        let igual = !en_base && !es_fija && base.as_deref().is_some_and(|b| {
            git(&raiz, &["rev-list", "--count", "--merges", &format!("{b}..{sha}")]).is_ok_and(|n| n == "0")
                && git(&raiz, &["cherry", b, &sha]).is_ok_and(|c| !c.is_empty() && c.lines().all(|l| l.starts_with('-')))
        });
        // La copia para devel de un trabajo que va a la principal por su cuenta: con llegar a devel ha terminado.
        let hermana = en_otra.and_then(|p| cx.prs.into_iter().flatten().find(|o| o["number"] != p["number"] && o["baseRefName"] == base_corta.as_str()
            && (o["state"] == "MERGED" || o["state"] == "OPEN") && {
                let (r, t) = (|x: &Value| sin_devel(x["headRefName"].as_str().unwrap_or("")), |x: &Value| sin_devel(x["title"].as_str().unwrap_or("")));
                r(o) == r(p) || t(o) == t(p)
            }));
        let clave = rama.clone().unwrap_or_else(|| format!("carpeta:{}", carpeta.map(|c| c.ruta.display().to_string()).unwrap_or_default()));
        let nota = cx.notas.map(|n| n[&clave].clone()).unwrap_or(Value::Null);
        // Lo que la persona dio por terminado vale para lo que vio: si después hay commits, ya no.
        let descartado = nota["tipo"] == "descartado" && nota["sha"] == sha.as_str();
        let terminado = !es_fija && (descartado || (!nueva && abierto.is_none() && (en_base || por_pr.is_some() || igual || hermana.is_some())));

        let dentro: Vec<&Dentro> = carpeta.map(|c| cx.dentro.iter().filter(|d| d.cwd.starts_with(&c.ruta)
            // Dentro de la principal puede haber otras carpetas de trabajo: quien está allí no está aquí.
            && !cs.iter().any(|o| o.ruta != c.ruta && o.ruta.starts_with(&c.ruta) && d.cwd.starts_with(&o.ruta))).collect()).unwrap_or_default();
        let agente = dentro.iter().any(|d| d.agente);

        let mut porque = Vec::new();
        let estado = if agente { porque.push("hay un agente trabajando".to_string()); "marcha" }
            else if nota["tipo"] == "fija" { "fija" }
            else if terminado { "terminado" }
            else if nota["tipo"] == "aparcado" { "aparcado" }
            else if nota["tipo"] == "espera" { "espera" }
            else if abierto.is_some_and(|p| p["isDraft"] != true) { "te_espera" }
            else if en_otra.is_some() { "te_espera" }
            else if quieto < OLVIDADO { "marcha" }
            else { "olvidado" };
        if terminado {
            porque.push(if en_base { format!("todo está en {base_corta}") }
                else if let Some(p) = por_pr { format!("fusionado en {base_corta} con el PR #{}", p["number"]) }
                else if igual { format!("los mismos cambios ya están en {base_corta} con otros commits") }
                else if let (Some(p), Some(h)) = (en_otra, hermana) { format!("ya está en {}; a {base_corta} {} con el PR #{}", p["baseRefName"].as_str().unwrap_or(""), if h["state"] == "OPEN" { "va" } else { "fue" }, h["number"]) }
                else { "lo has dado por terminado".into() });
        } else if let Some(p) = abierto {
            porque.push(format!("PR #{} abierto{}", p["number"], if p["isDraft"] == true { ", en borrador" } else { "" }));
        } else if let Some(p) = en_otra {
            porque.push(format!("ya está en {}, falta llevarlo a {base_corta}", p["baseRefName"].as_str().unwrap_or("")));
        } else if nueva {
            porque.push("recién creada, aún sin commits".into());
        } else if es_fija {
        } else if let Some(p) = mis.iter().find(|p| p["state"] == "CLOSED") {
            porque.push(format!("su PR #{} se cerró sin fusionar", p["number"]));
        } else if let Some(p) = mis.iter().find(|p| p["state"] == "MERGED" && p["baseRefName"] == base_corta.as_str()) {
            porque.push(format!("tiene commits nuevos después de fusionarse el PR #{}", p["number"]));
        } else if con_remoto {
            porque.push("sin PR".into());
        }

        // Lo que impide cerrar algo terminado, en palabras de la persona. Vacío: se puede cerrar sin perder nada.
        let mut impide = Vec::new();
        let mut perderia: Vec<&String> = Vec::new();
        if terminado {
            if let Some(c) = carpeta {
                if c.principal { impide.push("es la carpeta principal del repositorio: cámbiala antes a otra rama".to_string()); }
                if c.bloqueada { impide.push("la carpeta está bloqueada con git worktree lock".into()); }
                if cx.protegidas.iter().any(|p| p.starts_with(&c.ruta)) { impide.push("PactoCode arranca desde esta carpeta".into()); }
                if ficheros > 0 { impide.push(format!("tiene {} sin guardar", plural(ficheros, "fichero", "ficheros"))); }
                if !dentro.is_empty() { impide.push(if agente { "hay un agente dentro".into() } else { "hay un programa abierto dentro".to_string() }); }
                if let Some(e) = &sue.error { impide.push(format!("git no contesta en su carpeta: {e}")); }
                if let Some((d, _)) = prestado.iter().find(|(d, a)| *d != c.ruta && a.starts_with(&c.ruta)) {
                    impide.push(format!("la carpeta {} usa ficheros de esta", d.file_name().unwrap_or_default().to_string_lossy()));
                }
                if existe && !c.principal && impide.is_empty() {
                    perderia = sue.ignorado.iter().filter(|f| { let f = f.trim_end_matches('/'); se_perderia(&c.ruta.join(f), &raiz.join(f), &mut 2000) }).collect();
                }
            }
            if quieto < RECIENTE { impide.push("se ha tocado hace menos de dos horas".into()); }
            if nota["tipo"] == "fija" { impide.push("la has marcado para dejarla siempre".into()); }
            // Lo último: si es lo único, la persona puede aceptarlo tras ver qué es.
            if !impide.is_empty() { perderia.clear(); }
            if !perderia.is_empty() {
                impide.push(format!("se perdería algo que git ignora: {}{}", perderia.iter().take(3).map(|x| x.as_str()).collect::<Vec<_>>().join(", "),
                    if perderia.len() > 3 { format!(" y {} más", perderia.len() - 3) } else { String::new() }));
            }
        }
        let delante: u64 = if en_base { 0 } else { base.as_deref().and_then(|b| git(&raiz, &["rev-list", "--count", &format!("{b}..{sha}")]).ok()).and_then(|n| n.parse().ok()).unwrap_or(0) };
        let pr = abierto.or(por_pr).or(en_otra).or(mis.first().copied());
        filas.push(json!({
            "clave": clave, "rama": rama, "sha": sha, "asunto": asunto, "estado": estado, "porque": porque.join("; "),
            "carpeta": carpeta.map(|c| &c.ruta), "carpeta_falta": carpeta.is_some() && !existe, "principal": carpeta.is_some_and(|c| c.principal),
            "ficheros": ficheros, "commits": delante, "sin_subir": sin_subir, "edad": quieto, "nota": nota,
            "pr": pr.map(|p| json!({"numero": p["number"], "titulo": p["title"], "url": p["url"], "estado": p["state"], "borrador": p["isDraft"], "autor": p["author"]["login"],
                "cabeza": p["headRefOid"], "base": p["baseRefName"]})),
            "cerrable": terminado && impide.is_empty() && estado == "terminado", "impide": impide, "guardar_commit": !en_base, "enlaces": sue.enlaces, "perderia": perderia,
        }));
    }
    // Los PR abiertos de ramas que no están en esta máquina (los de otra persona, sobre todo).
    for p in cx.prs.into_iter().flatten().filter(|p| p["state"] == "OPEN" && (p["isCrossRepository"] == true || !locales.contains(p["headRefName"].as_str().unwrap_or("")))) {
        let rama = p["headRefName"].as_str().unwrap_or("");
        let clave = format!("pr:{}", p["number"]);
        let nota = cx.notas.map(|n| n[&clave].clone()).unwrap_or(Value::Null);
        let autor = p["author"]["login"].as_str().unwrap_or("");
        let piden = p["reviewDecision"] == "CHANGES_REQUESTED";
        let estado = match nota["tipo"].as_str() { Some("aparcado") => "aparcado", Some("espera") => "espera", _ if p["isDraft"] == true || piden => "espera", _ => "te_espera" };
        filas.push(json!({"clave": clave, "rama": rama, "sha": p["headRefOid"], "asunto": p["title"], "estado": estado,
            "porque": format!("PR #{} de {autor}{}, no está en esta máquina", p["number"], if p["isDraft"] == true { ", en borrador" } else if piden { ", con cambios pedidos" } else { "" }),
            "carpeta": null, "carpeta_falta": false, "principal": false, "ficheros": 0, "commits": 0, "sin_subir": 0, "edad": null, "nota": nota,
            "pr": {"numero": p["number"], "titulo": p["title"], "url": p["url"], "estado": "OPEN", "borrador": p["isDraft"], "autor": autor,
                "cabeza": p["headRefOid"], "base": p["baseRefName"]},
            "cerrable": false, "impide": [], "guardar_commit": false}));
    }
    if filas.is_empty() { return None }
    let todos = cx.prs.unwrap_or(&[]);
    let cad = cadenas(todos);
    for f in filas.iter_mut().filter(|f| f["pr"]["estado"] == "OPEN") {
        f["pr"]["destino"] = json!(destino(todos, f["pr"]["base"].as_str().unwrap_or("")));
        if let Some(c) = f["pr"]["numero"].as_u64().and_then(|n| cad.get(&n)) {
            f["cadena"] = json!({"primero": c.primero, "hondo": c.hondo, "sobre": c.sobre});
        }
    }
    let orden = |e: &str| ["te_espera", "olvidado", "marcha", "espera", "aparcado", "terminado", "fija"].iter().position(|x| *x == e).unwrap_or(9);
    filas.sort_by_key(|f| (orden(f["estado"].as_str().unwrap_or("")), f["cerrable"] == true, std::cmp::Reverse(f["edad"].as_u64().unwrap_or(0))));
    let mut cuenta: BTreeMap<String, u64> = BTreeMap::new();
    // Una cadena de PR es un trabajo, no tantos como piezas tiene. Lo terminado se cierra rama a rama: eso sí se cuenta.
    let mut contadas = HashSet::new();
    for f in &filas {
        let e = f["estado"].as_str().unwrap_or("");
        if f["cadena"]["primero"].as_u64().is_some_and(|p| e != "terminado" && !contadas.insert((e, p))) { continue }
        *cuenta.entry(e.into()).or_default() += 1;
    }
    let cerrables = filas.iter().filter(|f| f["cerrable"] == true).count();
    Some(json!({"raiz": raiz, "base": base_corta, "filas": filas, "cuenta": cuenta, "cerrables": cerrables, "sin_github": cx.prs.is_none()}))
}

/// Cierra trabajos terminados: quita su carpeta y su rama locales. `claves` trae la clave y el commit que vio la persona;
/// se vuelve a mirar todo antes, y si algo ha cambiado no se toca. `apunta` guarda qué era (rama y commit) antes de
/// borrar: si no se puede apuntar, no se borra. Devuelve lo cerrado y lo que no, con su motivo.
pub fn cerrar(dir: &Path, claves: &[Pedido], cx: &Contexto, mut apunta: impl FnMut(&Value) -> Result<(), String>) -> Result<Value, String> {
    let v = repo(dir, cx).ok_or("Ese repositorio ya no tiene nada abierto.")?;
    let raiz = PathBuf::from(v["raiz"].as_str().unwrap_or(""));
    let (mut hechas, mut no) = (Vec::new(), Vec::new());
    for Pedido { clave, sha, perder } in claves {
        let r = (|| -> Result<Value, String> {
            let f = v["filas"].as_array().into_iter().flatten().find(|f| f["clave"] == clave.as_str()).ok_or("ya no está")?;
            if f["sha"] != sha.as_str() { return Err("ha cambiado desde que la viste".into()) }
            // Lo que se perdería se acepta solo si es lo mismo que vio la persona.
            let p: Vec<&str> = f["perderia"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if f["cerrable"] != true && (p.is_empty() || !p.iter().all(|x| perder.iter().any(|y| y == x))) {
                let i: Vec<&str> = f["impide"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                return Err(if i.is_empty() { "ya no está terminada".into() } else { i.join("; ") });
            }
            if let Some(r) = f["rama"].as_str() {
                if git(&raiz, &["rev-parse", "--verify", "-q", &format!("refs/heads/{r}")])? != *sha { return Err("ha cambiado mientras se cerraba".into()) }
            }
            apunta(&json!({"raiz": raiz, "clave": clave, "rama": f["rama"], "sha": sha, "carpeta": f["carpeta"], "asunto": f["asunto"], "pr": f["pr"]}))?;
            // Lo fusionado aplastado (squash) no está en la principal con su commit: una referencia lo guarda de la limpieza de git.
            if let (true, Some(r)) = (f["guardar_commit"] == true, f["rama"].as_str()) {
                git(&raiz, &["update-ref", &format!("refs/pactocode/cerradas/{r}"), sha])?;
            }
            // Sin --force: si entre tanto apareció algo sin guardar, git se niega.
            // Los enlaces prestados se quitan antes (el enlace, no a lo que lleva): para git son ficheros sin guardar.
            if let Some(c) = f["carpeta"].as_str() {
                for l in f["enlaces"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    let l = Path::new(c).join(l);
                    if es_enlace(&l) { std::fs::remove_file(&l).map_err(|e| e.to_string())?; }
                }
            }
            if let Some(c) = f["carpeta"].as_str() { git(&raiz, &["worktree", "remove", c])?; }
            if let Some(r) = f["rama"].as_str() { git(&raiz, &["branch", "-D", "--", r])?; }
            Ok(f.clone())
        })();
        match r { Ok(f) => hechas.push(f), Err(e) => no.push(json!({"clave": clave, "motivo": e})) }
    }
    Ok(json!({"cerradas": hechas, "no": no}))
}

/// Vuelve a crear la rama de un trabajo cerrado, en el commit en el que estaba. La carpeta no vuelve.
pub fn recuperar(raiz: &Path, rama: &str, sha: &str) -> Result<(), String> {
    git(raiz, &["branch", "--", rama, sha]).map(|_| ())
}

/// Los repositorios de unos sistemas, cada uno una vez aunque varios lo compartan o apunten a otra carpeta suya:
/// carpeta principal, y el sistema al que pertenece (id y nombre).
pub fn repositorios<'a>(modelos: impl IntoIterator<Item = &'a Value>) -> Vec<(PathBuf, String, String)> {
    let modelos: Vec<&Value> = modelos.into_iter().collect();
    let mut v: BTreeMap<PathBuf, (usize, String, String)> = BTreeMap::new();
    for m in &modelos {
        let id = m["sistema"]["id"].as_str().unwrap_or("");
        if id.is_empty() || id == "agentes" { continue }
        for (c, lejos) in crate::pendiente::cercania(m) {
            let Some(raiz) = principal_de(&c) else { continue };
            let d = (lejos, id.to_string(), m["sistema"]["nombre"].as_str().unwrap_or(id).to_string());
            match v.get_mut(&raiz) { Some(x) if x.0 <= d.0 => {} Some(x) => *x = d, None => { v.insert(raiz, d); } }
        }
    }
    v.into_iter().map(|(r, (n, i, nom))| match crate::pendiente::tocayo(&modelos, &r) {
        Some((i, nom)) if n != r.as_os_str().len() => (r, i.to_string(), nom.to_string()),
        _ => (r, i, nom),
    }).collect()
}

/// Dónde hay programas abiertos: el directorio de cada proceso de esta persona y las carpetas que un contenedor en
/// marcha tiene montadas. Solo en Linux; en otros sistemas se cuenta con las consolas de PactoCode.
pub fn procesos() -> Vec<Dentro> {
    #[cfg(target_os = "linux")]
    {
        let mut v = Vec::new();
        let montajes = |f: &str| -> Vec<(String, String, String)> { std::fs::read_to_string(f).unwrap_or_default().lines().filter_map(|l| {
            let c: Vec<&str> = l.split(' ').collect();
            Some((c.get(2)?.to_string(), c.get(3)?.replace("\\040", " "), c.get(4)?.replace("\\040", " ")))
        }).collect() };
        let mios = montajes("/proc/self/mountinfo");
        let ns = |p: &str| std::fs::read_link(format!("/proc/{p}/ns/mnt")).ok();
        let mut vistos: HashSet<PathBuf> = ns("self").into_iter().collect();
        for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let pid = e.file_name().to_string_lossy().to_string();
            if !pid.bytes().all(|b| b.is_ascii_digit()) { continue }
            let nuevo = ns(&pid).filter(|n| vistos.insert(n.clone()));
            if nuevo.is_some() {
                // Lo montado en otro espacio (un contenedor), devuelto a la ruta de aquí por disco y raíz.
                for (disco, dentro, _) in montajes(&format!("/proc/{pid}/mountinfo")) {
                    for (d, r, punto) in &mios {
                        if *d != disco { continue }
                        if let Ok(resto) = Path::new(&dentro).strip_prefix(r) {
                            if !resto.as_os_str().is_empty() { v.push(Dentro { cwd: Path::new(punto).join(resto), agente: false }); }
                        }
                    }
                }
            }
            let Ok(cwd) = std::fs::read_link(e.path().join("cwd")) else { continue };
            let nombre = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
            v.push(Dentro { cwd, agente: ["claude", "codex", "gemini"].contains(&nombre.trim()) });
        }
        v
    }
    #[cfg(not(target_os = "linux"))]
    { Vec::new() }
}

/// Una línea por repositorio para los agentes, y debajo lo que pide algo a la persona.
pub fn frase(r: &Value, todo: bool) -> String {
    let n = |k: &str| r["cuenta"][k].as_u64().unwrap_or(0);
    let partes: Vec<String> = [("te_espera", "espera a la persona", "esperan a la persona"), ("olvidado", "olvidado", "olvidados"), ("marcha", "en marcha", "en marcha"),
        ("espera", "espera a otro", "esperan a otro"), ("aparcado", "aparcado", "aparcados"), ("terminado", "terminado", "terminados")]
        .iter().filter(|(k, _, _)| n(k) > 0).map(|(k, u, v)| {
            let filas = r["filas"].as_array().into_iter().flatten().filter(|f| f["estado"] == *k).count() as u64;
            plural(n(k), u, v) + &if filas > n(k) { format!(" ({filas} ramas: hay PR encadenados, que cuentan como un trabajo)") } else { String::new() }
        }).collect();
    let mut o = format!("- {} ({}): {}", r["nombre"].as_str().unwrap_or(""), r["raiz"].as_str().unwrap_or(""), partes.join(", "));
    if let Some(c) = r["cerrables"].as_u64().filter(|c| *c > 0) { o += &format!("; {c} se pueden cerrar ya sin perder nada"); }
    o += "\n";
    if !todo { return o }
    for f in r["filas"].as_array().into_iter().flatten() {
        let mut extra = Vec::new();
        if let Some(x) = f["ficheros"].as_u64().filter(|x| *x > 0) { extra.push(plural(x, "fichero sin guardar", "ficheros sin guardar")); }
        if let Some(x) = f["sin_subir"].as_u64().filter(|x| *x > 0) { extra.push(plural(x, "commit sin subir", "commits sin subir")); }
        if let Some(n) = f["cadena"]["sobre"].as_u64() { extra.push(format!("va encima del PR #{n}")); }
        if let Some(q) = f["nota"]["quien"].as_str().filter(|q| !q.is_empty()) { extra.push(format!("espera a {q}")); }
        if let Some(q) = f["nota"]["motivo"].as_str().filter(|q| !q.is_empty()) { extra.push(q.to_string()); }
        if let Some(e) = f["edad"].as_u64() { extra.push(format!("última actividad {}", crate::pendiente::hace(e))); }
        o += &format!("  - [{}] {}: {}{}\n", f["estado"].as_str().unwrap_or("").replace('_', " "), f["clave"].as_str().unwrap_or(""), f["porque"].as_str().unwrap_or(""),
            if extra.is_empty() { String::new() } else { format!(" ({})", extra.join("; ")) });
    }
    o
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const VIEJO: &str = "2026-01-05T10:00:00Z";

    fn g_en(dir: &Path, args: &[&str], fecha: Option<&str>) -> String {
        let mut c = crate::orden("git");
        c.arg("-C").arg(dir).args(["-c", "user.name=p", "-c", "user.email=p@p"]).args(args);
        if let Some(f) = fecha { c.env("GIT_AUTHOR_DATE", f).env("GIT_COMMITTER_DATE", f); }
        let o = c.output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }
    /// Todo pasó hace mucho: los reflog también, porque la fecha del committer es la suya.
    fn g(dir: &Path, args: &[&str]) -> String { g_en(dir, args, Some(VIEJO)) }

    struct Caso { base: PathBuf, local: PathBuf }
    impl Drop for Caso { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.base); } }

    fn caso(nombre: &str) -> Caso {
        let base = std::env::temp_dir().join(format!("pactocode-abierto-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let (remoto, local) = (base.join("remoto.git"), base.join("local"));
        g(&base, &["init", "-q", "--bare", "-b", "main", remoto.to_str().unwrap()]);
        g(&base, &["clone", "-q", remoto.to_str().unwrap(), local.to_str().unwrap()]);
        g(&local, &["checkout", "-q", "-B", "main"]);
        std::fs::write(local.join(".gitignore"), ".env\nnode_modules/\nnotas.txt\n").unwrap();
        g(&local, &["add", "."]);
        g(&local, &["commit", "-q", "-m", "uno"]);
        g(&local, &["push", "-q", "-u", "origin", "main"]);
        Caso { base, local }
    }
    /// Una carpeta nueva con su rama y un commit.
    fn trabajo(c: &Caso, rama: &str) -> PathBuf {
        let d = c.base.join(rama.replace('/', "-"));
        g(&c.local, &["worktree", "add", "-q", "-b", rama, d.to_str().unwrap()]);
        std::fs::write(d.join(format!("{}.txt", rama.replace('/', "-"))), "x").unwrap();
        g(&d, &["add", "."]);
        g(&d, &["commit", "-q", "-m", &format!("trabajo de {rama}")]);
        d
    }
    fn fusionar(c: &Caso, rama: &str) {
        g(&c.local, &["merge", "-q", "--no-ff", "-m", "fusion", rama]);
        g(&c.local, &["push", "-q", "origin", "main"]);
    }
    fn pedido(clave: &str, sha: String) -> Pedido { Pedido { clave: clave.into(), sha, perder: Vec::new() } }
    fn fila(v: &Value, clave: &str) -> Value {
        v["filas"].as_array().unwrap().iter().find(|f| f["clave"] == clave).unwrap_or_else(|| panic!("falta {clave} en {v}")).clone()
    }
    fn pr(n: u64, rama: &str, estado: &str, base: &str, sha: &str) -> Value {
        json!({"number": n, "title": format!("PR {n}"), "headRefName": rama, "headRefOid": sha, "baseRefName": base, "state": estado, "isDraft": false,
            "isCrossRepository": false, "url": "u", "author": {"login": "yo"}, "reviewDecision": ""})
    }

    #[test]
    fn lo_fusionado_se_cierra_y_se_puede_recuperar() {
        let c = caso("cierra");
        let d = trabajo(&c, "hecho");
        fusionar(&c, "hecho");
        trabajo(&c, "a-medias");
        let v = repo(&c.local, &Contexto::default()).unwrap();
        let f = fila(&v, "hecho");
        assert_eq!((f["estado"].as_str(), f["cerrable"].as_bool()), (Some("terminado"), Some(true)), "{f}");
        let m = fila(&v, "a-medias");
        assert_eq!((m["estado"].as_str(), m["cerrable"].as_bool(), m["sin_subir"].as_u64()), (Some("olvidado"), Some(false), Some(1)), "{m}");
        assert!(v["filas"].as_array().unwrap().iter().all(|f| f["clave"] != "main"), "la principal limpia no es un trabajo");
        // Se cierra lo terminado; lo que está a medias se niega aunque se pida.
        let sha = |f: &Value| f["sha"].as_str().unwrap().to_string();
        let mut apuntado = Vec::new();
        let r = cerrar(&c.local, &[pedido("hecho", sha(&f)), pedido("a-medias", sha(&m))], &Contexto::default(), |x| { apuntado.push(x.clone()); Ok(()) }).unwrap();
        assert_eq!(r["cerradas"].as_array().unwrap().len(), 1, "{r}");
        assert_eq!(r["no"][0]["clave"], "a-medias");
        assert_eq!(apuntado.len(), 1);
        assert!(!d.exists() && c.base.join("a-medias").exists());
        assert!(git(&c.local, &["rev-parse", "--verify", "-q", "refs/heads/hecho"]).is_err());
        recuperar(&c.local, "hecho", &sha(&f)).unwrap();
        assert_eq!(g(&c.local, &["rev-parse", "hecho"]), sha(&f));
    }

    #[test]
    fn los_pr_encadenados_son_un_trabajo() {
        let p = |n: u64, rama: &str, base: &str, estado: &str| json!({"number": n, "headRefName": rama, "baseRefName": base, "state": estado, "headRefOid": "x", "title": rama, "author": {"login": "yo"}});
        let prs = [p(1, "a", "main", "OPEN"), p(2, "b", "a", "OPEN"), p(3, "c", "b", "OPEN"), p(4, "d", "b", "OPEN"), p(5, "suelto", "main", "OPEN"),
            p(6, "hecha", "main", "MERGED"), p(7, "huerfana", "hecha", "OPEN"), p(8, "devel", "main", "MERGED"), p(9, "a-devel", "devel", "OPEN"), p(10, "x", "y", "OPEN"), p(11, "y", "x", "OPEN")];
        let c = cadenas(&prs);
        let v = |n: u64| c.get(&n).map(|e| (e.primero, e.hondo, e.sobre));
        assert_eq!((v(1), v(2), v(3), v(4)), (Some((1, 0, None)), Some((1, 1, Some(1))), Some((1, 2, Some(2))), Some((1, 2, Some(2)))));
        assert!(v(5).is_none() && v(7).is_none() && v(9).is_none());
        // El de debajo ya se fusionó: va a main, no a su rama. Uno que va a devel, a devel, aunque devel también se fusione.
        assert_eq!((destino(&prs, "b"), destino(&prs, "hecha"), destino(&prs, "devel"), destino(&prs, "main")), ("main".into(), "main".into(), "devel".into(), "main".into()));
        let k = caso("cadena");
        let r = repo(&k.local, &Contexto { prs: Some(&prs[..5]), ..Default::default() }).unwrap();
        assert_eq!(r["cuenta"]["te_espera"], 2, "la cadena de cuatro y el suelto: {r}");
        assert_eq!(fila(&r, "pr:3")["pr"]["destino"], "main");
        assert!(frase(&r, true).contains("2 esperan a la persona (5 ramas") && frase(&r, true).contains("va encima del PR #2"), "{}", frase(&r, true));
    }

    #[test]
    fn lo_que_dejan_las_pruebas_se_rehace_solo() {
        for f in ["frontend/e2e/.sesiones/", "frontend/e2e-report/", ".yarn/install-state.gz", "node_modules/"] { assert!(regenerable(f), "{f}"); }
        for f in [".sesiones/", "datos/.sesiones/", ".env", "app/migrations/0013_x.py"] { assert!(!regenerable(f), "{f}"); }
    }

    #[test]
    fn no_se_cierra_si_se_perderia_algo() {
        let c = caso("impide");
        for r in ["sucio", "con-env", "env-igual", "con-agente", "protegida", "cerrojo"] { trabajo(&c, r); }
        for r in ["sucio", "con-env", "env-igual", "con-agente", "protegida", "cerrojo"] { fusionar(&c, r); }
        std::fs::write(c.local.join(".env"), "A=1").unwrap();
        std::fs::write(c.base.join("sucio/nuevo.txt"), "x").unwrap();
        std::fs::write(c.base.join("con-env/.env"), "A=2").unwrap();
        std::fs::write(c.base.join("env-igual/.env"), "A=1").unwrap();
        std::fs::create_dir_all(c.base.join("env-igual/node_modules/x")).unwrap();
        std::fs::write(c.base.join("env-igual/node_modules/x/i.js"), "x").unwrap();
        g(&c.local, &["worktree", "lock", c.base.join("cerrojo").to_str().unwrap()]);
        let dentro = [Dentro { cwd: c.base.join("con-agente"), agente: true }];
        let prot = [c.base.join("protegida/app")];
        let cx = Contexto { dentro: &dentro, protegidas: &prot, ..Default::default() };
        let v = repo(&c.local, &cx).unwrap();
        let cierra = |k: &str| fila(&v, k)["cerrable"] == true;
        assert!(!cierra("sucio") && !cierra("con-env") && !cierra("con-agente") && !cierra("protegida") && !cierra("cerrojo"), "{v}");
        assert!(cierra("env-igual"), "un .env igual que el de la principal y node_modules no se pierden: {}", fila(&v, "env-igual"));
        assert_eq!(fila(&v, "con-agente")["estado"], "marcha");
        assert!(fila(&v, "con-env")["impide"][0].as_str().unwrap().contains(".env"));
        // Y pedirlo a la fuerza tampoco.
        let sha = fila(&v, "con-env")["sha"].as_str().unwrap().to_string();
        let r = cerrar(&c.local, &[pedido("con-env", sha), pedido("env-igual", "0".repeat(40))], &cx, |_| Ok(())).unwrap();
        assert!(r["cerradas"].as_array().unwrap().is_empty(), "{r}");
        assert!(c.base.join("con-env/.env").exists() && c.base.join("env-igual").exists());
        // Salvo que se acepte perder justo eso.
        let sha = fila(&v, "con-env")["sha"].as_str().unwrap().to_string();
        let pide = |p: &str| [Pedido { clave: "con-env".into(), sha: sha.clone(), perder: vec![p.into()] }];
        assert!(cerrar(&c.local, &pide("otro"), &cx, |_| Ok(())).unwrap()["cerradas"].as_array().unwrap().is_empty());
        assert_eq!(cerrar(&c.local, &pide(".env"), &cx, |_| Ok(())).unwrap()["cerradas"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn cada_repositorio_es_de_su_proyecto_y_no_de_quien_lo_cita() {
        let c = caso("duenos");
        let sub = c.local.join("docker");
        std::fs::create_dir_all(&sub).unwrap();
        let nombre = crate::detectar::slug(c.local.file_name().unwrap().to_str().unwrap());
        // "ajeno" va antes por orden y lo cita; "propio" lo tiene como fuente; "dentro", una carpeta suya.
        let ajeno = json!({"sistema": {"id": "ajeno", "nombre": "Ajeno", "fuente": {"ruta": "/no-esta", "junto": [c.local]}}});
        let dentro = json!({"sistema": {"id": "dentro", "nombre": "Dentro", "fuente": {"ruta": sub}}});
        let propio = json!({"sistema": {"id": "propio", "nombre": "Propio", "fuente": {"ruta": c.local}}});
        let tocayo = json!({"sistema": {"id": nombre, "nombre": "Tocayo", "fuente": {"commit": "x"}}});
        let de = |l: &[&Value]| repositorios(l.iter().copied()).into_iter().map(|r| r.2).collect::<Vec<_>>();
        assert_eq!(de(&[&ajeno]), ["Ajeno"]);
        assert_eq!(de(&[&ajeno, &dentro]), ["Dentro"]);
        assert_eq!(de(&[&ajeno, &dentro, &tocayo]), ["Tocayo"]);
        assert_eq!(de(&[&ajeno, &dentro, &tocayo, &propio]), ["Propio"]);
        std::fs::write(c.local.join("a-medias.txt"), "x").unwrap();
        let p = crate::pendiente::todos([&ajeno, &dentro, &tocayo]);
        assert_eq!((p.len(), p[0]["nombre"].as_str()), (1, Some("Tocayo")));
    }

    #[test]
    fn si_no_se_puede_apuntar_no_se_borra() {
        let c = caso("apunta");
        let d = trabajo(&c, "hecho");
        fusionar(&c, "hecho");
        let sha = g(&c.local, &["rev-parse", "hecho"]);
        let r = cerrar(&c.local, &[pedido("hecho", sha.clone())], &Contexto::default(), |_| Err("disco lleno".into())).unwrap();
        assert_eq!(r["no"][0]["motivo"], "disco lleno");
        assert!(d.exists() && g(&c.local, &["rev-parse", "hecho"]) == sha);
    }

    #[test]
    fn los_pr_dicen_como_va() {
        let c = caso("prs");
        for r in ["aplastado", "abierto", "en-devel", "sigue"] { trabajo(&c, r); }
        let s = |r: &str| g(&c.local, &["rev-parse", r]);
        let viejo = s("sigue");
        std::fs::write(c.base.join("sigue/otro.txt"), "y").unwrap();
        g(&c.base.join("sigue"), &["add", "."]);
        g(&c.base.join("sigue"), &["commit", "-q", "-m", "después"]);
        let mut ajeno = pr(5, "de-otra", "OPEN", "main", "abc");
        ajeno["author"]["login"] = json!("otra");
        // Uno de una bifurcación que se llama igual que una rama de aquí no la da por fusionada.
        let mut bifurcado = pr(6, "sigue", "MERGED", "main", &s("sigue"));
        bifurcado["isCrossRepository"] = json!(true);
        let prs = [pr(1, "aplastado", "MERGED", "main", &s("aplastado")), pr(2, "abierto", "OPEN", "main", &s("abierto")),
            pr(3, "en-devel", "MERGED", "devel", &s("en-devel")), pr(4, "sigue", "MERGED", "main", &viejo), ajeno, bifurcado];
        let notas = json!({"abierto": {"tipo": "espera", "quien": "Ana", "motivo": "que lo pruebe"}});
        let mut cx = Contexto { prs: Some(&prs), ..Default::default() };
        let v = repo(&c.local, &cx).unwrap();
        let e = |k: &str| fila(&v, k)["estado"].as_str().unwrap().to_string();
        assert_eq!((e("aplastado"), e("abierto"), e("en-devel"), e("sigue"), e("pr:5")),
            ("terminado".into(), "te_espera".into(), "te_espera".into(), "olvidado".into(), "te_espera".into()));
        assert!(fila(&v, "en-devel")["porque"].as_str().unwrap().contains("falta llevarlo a main"));
        assert!(fila(&v, "sigue")["porque"].as_str().unwrap().contains("commits nuevos después"), "{}", fila(&v, "sigue"));
        cx.notas = Some(&notas);
        let v = repo(&c.local, &cx).unwrap();
        assert_eq!(fila(&v, "abierto")["estado"], "espera");
        assert!(frase(&v, true).contains("espera a Ana"));
        // Aplastado: su commit no está en main; se guarda una referencia para poder recuperarlo.
        let r = cerrar(&c.local, &[pedido("aplastado", s("aplastado"))], &cx, |_| Ok(())).unwrap();
        assert_eq!(r["cerradas"].as_array().unwrap().len(), 1, "{r}");
        assert!(git(&c.local, &["rev-parse", "--verify", "-q", "refs/pactocode/cerradas/aplastado"]).is_ok());
    }

    #[test]
    fn la_copia_para_devel_lo_ya_traido_y_lo_descartado() {
        let c = caso("gemelas");
        for r in ["mapa-devel", "traido", "sin-futuro"] { trabajo(&c, r); }
        let s = |r: &str| g(&c.local, &["rev-parse", r]);
        // "traido" entra en main con otro commit; "mapa-devel" es la copia para devel de "mapa".
        std::fs::write(c.local.join("algo.txt"), "z").unwrap();
        g(&c.local, &["add", "."]);
        g(&c.local, &["commit", "-q", "-m", "otra cosa"]);
        g(&c.local, &["cherry-pick", "traido"]);
        g(&c.local, &["push", "-q", "origin", "main"]);
        let prs = [pr(1, "mapa-devel", "MERGED", "devel", &s("mapa-devel")), pr(2, "mapa", "MERGED", "main", "abc")];
        let v = repo(&c.local, &Contexto { prs: Some(&prs), ..Default::default() }).unwrap();
        assert!(fila(&v, "mapa-devel")["porque"].as_str().unwrap().contains("a main fue con el PR #2"), "{}", fila(&v, "mapa-devel"));
        assert!(fila(&v, "traido")["porque"].as_str().unwrap().contains("con otros commits"), "{}", fila(&v, "traido"));
        assert_eq!(fila(&v, "sin-futuro")["estado"], "olvidado");
        // Dado por terminado: se puede cerrar, y su commit queda guardado. Con otro commit después, ya no vale.
        let mut notas = json!({"sin-futuro": {"tipo": "descartado", "sha": s("sin-futuro")}});
        let v = repo(&c.local, &Contexto { notas: Some(&notas), ..Default::default() }).unwrap();
        assert_eq!(fila(&v, "sin-futuro")["cerrable"], true, "{}", fila(&v, "sin-futuro"));
        notas["sin-futuro"]["sha"] = json!("otro");
        let v = repo(&c.local, &Contexto { notas: Some(&notas), ..Default::default() }).unwrap();
        assert_eq!(fila(&v, "sin-futuro")["estado"], "olvidado");
    }

    #[cfg(unix)]
    #[test]
    fn un_node_modules_prestado_no_estorba_pero_no_se_quita_al_que_lo_presta() {
        let c = caso("prestado");
        let (a, b) = (trabajo(&c, "presta"), trabajo(&c, "toma"));
        fusionar(&c, "presta");
        fusionar(&c, "toma");
        std::fs::create_dir_all(a.join("node_modules/x")).unwrap();
        std::fs::write(a.join("node_modules/x/i.js"), "x").unwrap();
        std::os::unix::fs::symlink(a.join("node_modules"), b.join("node_modules")).unwrap();
        let v = repo(&c.local, &Contexto::default()).unwrap();
        assert!(fila(&v, "presta")["impide"][0].as_str().unwrap().contains("toma"), "{}", fila(&v, "presta"));
        assert_eq!((fila(&v, "toma")["cerrable"].as_bool(), fila(&v, "toma")["ficheros"].as_u64()), (Some(true), Some(0)), "{}", fila(&v, "toma"));
        let sha = fila(&v, "toma")["sha"].as_str().unwrap().to_string();
        let r = cerrar(&c.local, &[pedido("toma", sha)], &Contexto::default(), |_| Ok(())).unwrap();
        assert_eq!(r["cerradas"].as_array().unwrap().len(), 1, "{r}");
        assert!(!b.exists() && a.join("node_modules/x/i.js").exists());
        assert_eq!(fila(&repo(&c.local, &Contexto::default()).unwrap(), "presta")["cerrable"], true);
    }

    #[test]
    fn lo_que_empieza_y_lo_de_siempre_no_estan_terminados() {
        let c = caso("nueva");
        let d = c.base.join("nueva");
        g_en(&c.local, &["worktree", "add", "-q", "-b", "nueva", d.to_str().unwrap()], None);
        g(&c.local, &["branch", "desarrollo"]);
        let v = repo(&c.local, &Contexto::default()).unwrap();
        assert_eq!(fila(&v, "nueva")["estado"], "marcha", "recién creada: {v}");
        assert_eq!(v["filas"].as_array().unwrap().len(), 1, "desarrollo es de las de siempre: {v}");
        // Con algo sin guardar, la principal sí sale, y nunca se puede cerrar.
        std::fs::write(c.local.join("x.txt"), "x").unwrap();
        let v = repo(&c.local, &Contexto::default()).unwrap();
        assert_eq!((fila(&v, "main")["ficheros"].as_u64(), fila(&v, "main")["cerrable"].as_bool()), (Some(1), Some(false)));
    }
}
