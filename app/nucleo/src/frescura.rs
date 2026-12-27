//! ¿Sigue valiendo el mapa? Un modelo estudiado cita fichero:línea, pero el código sigue cambiando. Aquí se comprueba
//! cada cita (que el fichero exista y que la línea quepa) y, si el modelo dice en qué commit se hizo
//! (`sistema.fuente.commit`), qué ficheros citados han cambiado desde entonces según git. Los ficheros de otros
//! repositorios del sistema (`sistema.fuente.junto`) se comparan por la fecha de su último commit. Solo lee: `git
//! rev-parse`, `git diff --name-only`, `git rev-list --count`, `git status --porcelain` y `git log -1`.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let o = crate::orden("git").arg("-C").arg(dir).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// El commit de ahora de la carpeta, corto, si es un repositorio de git.
pub fn commit_actual(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--short", "HEAD"])
}

/// ¿Va la copia por detrás de su rama remota? Sin red: cuenta los commits de `@{upstream}` que no tiene `HEAD`, según el
/// último `git fetch`, y da la fecha de ese fetch (si es vieja, puede faltar más). `None` si no hay git, rama remota o
/// no falta nada.
pub fn por_detras(dir: &Path) -> Option<(u64, String)> {
    // Sin rama remota (una rama local, o una ya fusionada y borrada en GitHub): contra la rama principal de origin.
    let n: u64 = git(dir, &["rev-list", "--count", "HEAD..@{upstream}"]).or_else(|| git(dir, &["rev-list", "--count", "HEAD..origin/HEAD"]))?.parse().ok()?;
    if n == 0 { return None }
    let gd = git(dir, &["rev-parse", "--git-common-dir"]).map(|g| dir.join(g))?;
    let fecha = std::fs::metadata(gd.join("FETCH_HEAD")).and_then(|m| m.modified()).ok()
        .and_then(|t| t.elapsed().ok()).map(|e| match e.as_secs() / 3600 { h if h < 48 => format!("hace {h} h"), h => format!("hace {} días", h / 24) })
        .unwrap_or_else(|| "en una fecha desconocida".into());
    Some((n, fecha))
}

/// La raíz del repositorio de git de una carpeta, para no contar dos veces el mismo repositorio.
pub fn raiz_git(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--show-toplevel"])
}

/// La frase de `por_detras` para la IA y la terminal.
pub fn aviso_detras(dir: &Path) -> Option<String> {
    let rama = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let sin_remota = git(dir, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_none() || git(dir, &["rev-parse", "--verify", "-q", "@{upstream}"]).is_none();
    por_detras(dir).map(|(n, f)| if sin_remota {
        format!("Ojo, la copia local está en la rama {rama}, sin rama remota (quizá ya fusionada y borrada), y le faltan {n} commits de la rama principal de origin (según el último fetch, {f}): el código que lees y este mapa son de antes.")
    } else {
        format!("Ojo, la copia local va {n} commits por detrás de su rama remota (según el último fetch, {f}): el código que lees y este mapa son de antes; quien la use puede hacer git pull.")
    })
}

/// Todas las citas `{ruta, linea}` de un modelo, con la pieza a la que pertenecen (la propia pieza, o las piezas de un
/// hallazgo o los extremos de una conexión).
fn citas(m: &Value) -> Vec<(String, usize, Vec<String>)> {
    let mut v = Vec::new();
    // `codigo` es una lista en piezas, conexiones y demás, y un solo objeto en los pasos de un recorrido.
    let refs = |x: &Value| -> Vec<(String, usize)> {
        let lista: Vec<&Value> = match &x["codigo"] { Value::Array(a) => a.iter().collect(), o @ Value::Object(_) => vec![o], _ => vec![] };
        lista.into_iter().filter_map(|c| Some((c["ruta"].as_str()?.to_string(), c["linea"].as_u64().unwrap_or(1) as usize))).collect()
    };
    for p in m["piezas"].as_array().into_iter().flatten() {
        let id = p["id"].as_str().unwrap_or("").to_string();
        for (r, l) in refs(p) {
            v.push((r, l, vec![id.clone()]));
        }
    }
    for c in m["conexiones"].as_array().into_iter().flatten() {
        let ps = ["de", "a"].iter().filter_map(|k| c[*k].as_str().map(String::from)).collect::<Vec<_>>();
        for (r, l) in refs(c) {
            v.push((r, l, ps.clone()));
        }
    }
    for k in ["datos", "promesas", "hallazgos", "tareas", "alertas"] {
        for x in m[k].as_array().into_iter().flatten() {
            let ps: Vec<String> = x["piezas"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(String::from))
                .chain(x["pieza"].as_str().map(String::from)).collect();
            for (r, l) in refs(x) {
                v.push((r, l, ps.clone()));
            }
        }
    }
    for rc in m["recorridos"].as_array().into_iter().flatten() {
        for st in rc["pasos"].as_array().into_iter().flatten() {
            let ps = ["de", "a"].iter().filter_map(|k| st[*k].as_str().map(String::from)).collect::<Vec<_>>();
            for (r, l) in refs(st) {
                v.push((r, l, ps.clone()));
            }
        }
    }
    v
}

/// El informe de frescura, o None si el modelo no dice dónde está su código o esa carpeta no existe. `hecho`: cuándo
/// se guardó el modelo por última vez; sin git ni commit, un fichero citado más nuevo que eso cuenta como cambiado.
pub fn frescura(m: &Value, hecho: Option<std::time::SystemTime>) -> Option<Value> {
    let ruta = PathBuf::from(m["sistema"]["fuente"]["ruta"].as_str()?);
    if !ruta.is_dir() {
        return None;
    }
    let top = git(&ruta, &["rev-parse", "--show-toplevel"]).map(PathBuf::from);
    let desde = m["sistema"]["fuente"]["commit"].as_str().filter(|c| !c.is_empty()).map(String::from);
    let ahora = top.as_ref().and_then(|_| commit_actual(&ruta));
    // Ficheros cambiados en los commits desde el del modelo, relativos a la raíz. Lo que aún no está en git solo cuenta
    // si el fichero es más nuevo que el modelo: los cambios sin guardar de antes de hacerlo ya los vio quien lo hizo.
    let a_fecha = |f: &Path| hecho.is_some_and(|h| fs::metadata(f).and_then(|x| x.modified()).is_ok_and(|t| t > h));
    let (cambiados, commits): (BTreeSet<PathBuf>, Option<u64>) = match (&top, &desde) {
        (Some(t), Some(c)) => {
            let lineas = |x: Option<String>| x.unwrap_or_default().lines().filter(|l| !l.is_empty()).map(|l| t.join(l)).collect::<Vec<_>>();
            let mut v: BTreeSet<PathBuf> = lineas(git(&ruta, &["diff", "--name-only", c, "HEAD"])).into_iter().collect();
            let sin_guardar = lineas(git(&ruta, &["diff", "--name-only", "HEAD"]));
            v.extend(sin_guardar.into_iter().filter(|f| hecho.is_none() || a_fecha(f)));
            let n = git(&ruta, &["rev-list", "--count", &format!("{c}..HEAD")]).and_then(|x| x.parse().ok());
            (v, n)
        }
        _ => (BTreeSet::new(), None),
    };
    let por_fecha = desde.is_none() || top.is_none();
    // Un fichero de otro repositorio del sistema (fuera del principal) no sale en su git diff y no tiene commit apuntado:
    // cuenta como cambiado si su último commit, o el fichero sin guardar, es posterior al modelo.
    let mut otro_repo: HashMap<PathBuf, bool> = HashMap::new();
    let mut cambio_fuera = |f: &Path| -> bool {
        if top.as_ref().is_some_and(|t| f.starts_with(t)) {
            return false;
        }
        *otro_repo.entry(f.to_path_buf()).or_insert_with(|| {
            let Some(h) = hecho else { return false };
            let dir = f.parent().unwrap_or(f);
            let Some(n) = f.file_name().and_then(|x| x.to_str()) else { return false };
            if git(dir, &["rev-parse", "--show-toplevel"]).is_none() {
                return a_fecha(f);
            }
            let sin_guardar = git(dir, &["status", "--porcelain", "--", n]).is_some_and(|x| !x.is_empty());
            if sin_guardar {
                return a_fecha(f);
            }
            let limite = h.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            git(dir, &["log", "-1", "--format=%ct", "--", n]).and_then(|x| x.parse::<u64>().ok()).is_some_and(|t| t > limite)
        })
    };
    let mut mas_nuevo = |f: &Path| (por_fecha && a_fecha(f)) || (!por_fecha && cambio_fuera(f));
    let junto: Vec<PathBuf> = m["sistema"]["fuente"]["junto"].as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect();
    let resolver = |r: &str| resolver(m, &ruta, top.as_ref(), &junto, r);
    let mut lineas: HashMap<PathBuf, usize> = HashMap::new();
    let (mut total, mut rotas, mut fuera) = (0usize, Vec::new(), Vec::new());
    let mut por_fichero: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut piezas_tocadas: BTreeSet<String> = BTreeSet::new();
    let mut vistos: BTreeSet<(String, usize)> = BTreeSet::new();
    for (r, l, ps) in citas(m) {
        if !vistos.insert((r.clone(), l)) {
            continue;
        }
        total += 1;
        match resolver(&r) {
            None => {
                rotas.push(format!("{r}:{l}"));
                piezas_tocadas.extend(ps);
            }
            Some(f) if f.is_file() => {
                let n = *lineas.entry(f.clone()).or_insert_with(|| crate::leer_codigo(&f).map(|t| t.lines().count()).unwrap_or(0));
                if l > n.max(1) {
                    fuera.push(format!("{r}:{l} (tiene {n} líneas)"));
                    piezas_tocadas.extend(ps.iter().cloned());
                }
                if cambiados.contains(&f) || mas_nuevo(&f) {
                    por_fichero.entry(r.clone()).or_default().extend(ps.iter().cloned());
                    piezas_tocadas.extend(ps);
                }
            }
            Some(_) => {}
        }
    }
    let nombres: HashMap<&str, &str> = m["piezas"].as_array().into_iter().flatten()
        .filter_map(|p| Some((p["id"].as_str()?, p["nombre"].as_str().unwrap_or("")))).collect();
    let piezas: Vec<Value> = piezas_tocadas.iter().filter_map(|id| nombres.get(id.as_str()).map(|n| json!({"id": id, "nombre": n}))).collect();
    let revisar = crate::evidencias::revisar(m);
    Some(json!({
        "desde": desde, "ahora": ahora, "commits": commits, "citas": total,
        "rotas": rotas, "fuera": fuera,
        "cambiados": por_fichero.keys().collect::<Vec<_>>(),
        "piezas": piezas,
        "git": top.is_some(),
        "por_fecha": por_fecha && hecho.is_some(),
        // Lo que hay que volver a mirar porque su código cambió desde que se miró (`evidencias`): problemas abiertos (sus
        // frases), promesas (id o frase) y mediciones (`evidencias::clave_medicion`).
        "por_comprobar": revisar.hallazgos,
        "promesas_por_comprobar": revisar.promesas,
        "mediciones_por_comprobar": revisar.mediciones,
    }))
}

/// El fichero de una cita `ruta`, si existe: absoluta, junto a la carpeta del sistema o a la raíz de su repositorio,
/// con el prefijo del repositorio principal (`sistema.fuente.prefijo`) o en otro repositorio del sistema
/// (`sistema.fuente.junto`, la cita empieza por el nombre de su carpeta).
fn resolver(m: &Value, ruta: &Path, top: Option<&PathBuf>, junto: &[PathBuf], r: &str) -> Option<PathBuf> {
    let p = Path::new(r);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    if let Some(x) = [Some(ruta), top.map(PathBuf::as_path)].into_iter().flatten().map(|b| b.join(r)).find(|x| x.exists()) {
        return Some(x);
    }
    // Citas que llevan delante el nombre del repositorio principal, como las de un sistema hecho de varios
    // repositorios: "Visor3d-ciudad/src/proxy.js" con la copia en otra carpeta.
    if let Some(x) = m["sistema"]["fuente"]["prefijo"].as_str().and_then(|p| r.strip_prefix(p)?.strip_prefix('/')).map(|resto| ruta.join(resto)).filter(|x| x.exists()) {
        return Some(x);
    }
    junto.iter().find_map(|j| {
        let n = j.file_name()?.to_str()?;
        let resto = r.strip_prefix(n)?.strip_prefix('/')?;
        Some(j.join(resto)).filter(|x| x.exists())
    })
}

/// Las piezas que citan alguno de estos ficheros (rutas absolutas), con su id y su nombre: las que hay que repasar
/// después de traer commits que los cambiaron. Sigue las mismas citas que `frescura` (piezas, conexiones, datos,
/// promesas, hallazgos, recorridos…).
pub fn piezas_de(m: &Value, ficheros: &[PathBuf]) -> Vec<Value> {
    let Some(ruta) = m["sistema"]["fuente"]["ruta"].as_str().map(PathBuf::from) else { return Vec::new() };
    let top = git(&ruta, &["rev-parse", "--show-toplevel"]).map(PathBuf::from);
    let junto: Vec<PathBuf> = m["sistema"]["fuente"]["junto"].as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect();
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let buscados: BTreeSet<PathBuf> = ficheros.iter().map(|f| canon(f)).collect();
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for (r, _, ps) in citas(m) {
        if resolver(m, &ruta, top.as_ref(), &junto, &r).is_some_and(|f| buscados.contains(&canon(&f))) {
            ids.extend(ps);
        }
    }
    m["piezas"].as_array().into_iter().flatten()
        .filter(|p| p["id"].as_str().is_some_and(|id| ids.contains(id)))
        .map(|p| json!({"id": p["id"], "nombre": p["nombre"].as_str().unwrap_or(p["id"].as_str().unwrap_or(""))})).collect()
}

/// Una frase para la cabecera del mapa, o None si todo está al día (o no se puede saber).
pub fn aviso(f: &Value) -> Option<String> {
    let rotas = f["rotas"].as_array().map_or(0, Vec::len) + f["fuera"].as_array().map_or(0, Vec::len);
    let camb = f["cambiados"].as_array().map_or(0, Vec::len);
    if rotas == 0 && camb == 0 {
        return None;
    }
    let mut partes = Vec::new();
    if camb > 0 {
        if f["por_fecha"].as_bool() == Some(true) {
            partes.push(format!("{camb} de los ficheros que cita se han modificado después de guardarlo (por la fecha: no hay commit con que comparar)"));
        } else {
            let desde = f["desde"].as_str().unwrap_or("?");
            // Con 0 commits después, lo cambiado está aún sin commit: "(0 commits después)" parecía contradecir el aviso.
            let commits = match f["commits"].as_u64() {
                Some(0) => "; los cambios aún no tienen commit".to_string(),
                Some(1) => ", 1 commit después".to_string(),
                Some(n) => format!(", {n} commits después"),
                None => String::new(),
            };
            partes.push(format!("{camb} de los ficheros que cita han cambiado desde que se hizo (commit {desde}{commits})"));
        }
    }
    if rotas > 0 {
        partes.push(format!("{rotas} {} a ficheros o líneas que ya no existen", if rotas == 1 { "cita apunta" } else { "citas apuntan" }));
    }
    let ps: Vec<&str> = f["piezas"].as_array().into_iter().flatten().filter_map(|p| p["nombre"].as_str()).take(8).collect();
    let mas = f["piezas"].as_array().map_or(0, Vec::len).saturating_sub(ps.len());
    let afectadas = if ps.is_empty() { String::new() } else { format!(" Piezas afectadas: {}{}.", ps.join(", "), if mas > 0 { format!(" y {mas} más") } else { String::new() }) };
    Some(format!("Ojo, el mapa puede estar viejo: {}.{afectadas} Comprueba el código antes de fiarte de él.", partes.join("; ")))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn cita_rota_y_linea_fuera() {
        let d = std::env::temp_dir().join(format!("pc-fresca-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("src")).unwrap();
        fs::write(d.join("src/a.py"), "uno\ndos\ntres\n").unwrap();
        let m = json!({"sistema": {"fuente": {"ruta": d.to_string_lossy()}},
            "piezas": [
                {"id": "a", "nombre": "A", "codigo": [{"ruta": "src/a.py", "linea": 2}]},
                {"id": "b", "nombre": "B", "codigo": [{"ruta": "src/b.py", "linea": 1}]},
                {"id": "c", "nombre": "C", "codigo": [{"ruta": "src/a.py", "linea": 40}]}]});
        let f = frescura(&m, None).unwrap();
        assert_eq!(f["citas"], 3);
        assert_eq!(f["rotas"], json!(["src/b.py:1"]));
        assert_eq!(f["fuera"].as_array().unwrap().len(), 1);
        let a = aviso(&f).unwrap();
        assert!(a.contains("2 citas apuntan") && a.contains("B") && a.contains("C") && !a.contains("A,"), "{a}");
        // Sin git: un fichero citado más nuevo que el modelo cuenta como cambiado.
        let antes = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let f = frescura(&m, Some(antes)).unwrap();
        assert_eq!(f["cambiados"], json!(["src/a.py"]));
        assert!(aviso(&f).unwrap().contains("por la fecha"));
        // La cita de un paso de recorrido (un objeto, no una lista) también se revisa.
        let r = json!({"sistema": {"fuente": {"ruta": d.to_string_lossy()}}, "piezas": [{"id": "a", "nombre": "A"}],
            "recorridos": [{"id": "r", "pasos": [{"de": "a", "a": "a", "codigo": {"ruta": "src/nada.py", "linea": 9}}]}]});
        assert_eq!(frescura(&r, None).unwrap()["rotas"], json!(["src/nada.py:9"]));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn un_fichero_que_no_esta_en_utf8_tiene_sus_lineas() {
        let d = std::env::temp_dir().join(format!("pc-latin1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("a.c"), b"/* cami\xf3n */\nint a;\nint b;\n").unwrap();
        let m = json!({"sistema": {"fuente": {"ruta": d.to_string_lossy()}},
            "piezas": [{"id": "a", "nombre": "A", "codigo": [{"ruta": "a.c", "linea": 3}, {"ruta": "a.c", "linea": 4}]}]});
        assert_eq!(frescura(&m, None).unwrap()["fuera"], json!(["a.c:4 (tiene 3 líneas)"]));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn otro_repositorio_por_su_ultimo_commit() {
        let d = std::env::temp_dir().join(format!("pc-junto-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let g = |dir: &Path, args: &[&str]| {
            let ok = crate::orden("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
                .args(args).output().map(|o| o.status.success()).unwrap_or(false);
            assert!(ok, "git {args:?}");
        };
        let (back, front) = (d.join("back"), d.join("front"));
        for (r, f) in [(&back, "api.py"), (&front, "app.js")] {
            fs::create_dir_all(r).unwrap();
            fs::write(r.join(f), "uno\ndos\n").unwrap();
            g(r, &["init", "-q"]);
            g(r, &["add", "."]);
            g(r, &["commit", "-qm", "inicio"]);
        }
        let c = commit_actual(&back).unwrap();
        let m = json!({"sistema": {"fuente": {"ruta": back.to_string_lossy(), "commit": c, "junto": [front.to_string_lossy()]}},
            "piezas": [{"id": "api", "nombre": "API", "codigo": [{"ruta": "api.py", "linea": 1}]},
                       {"id": "web", "nombre": "Web", "codigo": [{"ruta": "front/app.js", "linea": 1}]}]});
        // El modelo se guardó después de los dos commits: nada ha cambiado.
        let luego = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        assert_eq!(frescura(&m, Some(luego)).unwrap()["cambiados"], json!([]));
        // Guardado una hora antes del último commit del frontend: su fichero cuenta como cambiado.
        let antes = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let f = frescura(&m, Some(antes)).unwrap();
        assert_eq!(f["cambiados"], json!(["front/app.js"]));
        assert_eq!(f["piezas"], json!([{"id": "web", "nombre": "Web"}]));
        let _ = fs::remove_dir_all(&d);
    }
}
