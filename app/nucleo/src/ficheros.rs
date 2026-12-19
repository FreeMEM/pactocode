//! Ficheros: el árbol de un proyecto y cada fichero entero, de solo lectura, para el modo «Ficheros» de PactoCode.
//! Solo dentro de las carpetas del sistema (las mismas que `fragmento`: su fuente, la raíz de su repositorio y
//! `sistema.fuente.junto`), sin seguir enlaces que salgan, y con los secretos tapados con las reglas de `fragmento`.

use crate::fragmento::{lineas_secretas, resolver, tapar, tapar_entera, MAX_BYTES};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Como mucho tantos ficheros por carpeta: un proyecto sin `.gitignore` con `node_modules` dentro no cuelga la página.
pub const MAX_FICHEROS: usize = 20_000;
/// Sin git, carpetas que no se recorren.
const SALTAR: [&str; 5] = [".git", "node_modules", "target", "__pycache__", ".venv"];
/// Más largas se cortan: un fichero minificado no rompe el visor.
const MAX_ANCHO: usize = 2_000;
const IMAGENES: [(&str, &str); 7] = [("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"),
    ("svg", "image/svg+xml"), ("webp", "image/webp"), ("ico", "image/x-icon")];

fn mime(p: &Path) -> Option<&'static str> {
    let e = p.extension()?.to_str()?.to_lowercase();
    IMAGENES.iter().find(|(x, _)| *x == e).map(|(_, m)| *m)
}

/// Las carpetas del sistema que se enseñan, con el prefijo que llevan sus rutas: la fuente sin prefijo y cada `junto`
/// con el nombre de su carpeta delante (como las citas del modelo).
fn carpetas(m: &Value) -> Vec<(PathBuf, String)> {
    let f = &m["sistema"]["fuente"];
    let mut v: Vec<(PathBuf, String)> = Vec::new();
    let Some(base) = f["ruta"].as_str().and_then(|r| Path::new(r).canonicalize().ok()) else { return v };
    v.push((base, String::new()));
    for j in f["junto"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if let (Ok(c), Some(n)) = (Path::new(j).canonicalize(), Path::new(j).file_name().and_then(|n| n.to_str())) {
            v.push((c, format!("{n}/")));
        }
    }
    v
}

/// Lo que sigue git y después lo nuevo sin ignorar, sin `SALTAR` (en un repositorio sin .gitignore, node_modules se
/// comería el límite y dejaría fuera el código propio); sin git, un recorrido que salta `SALTAR` y no entra en enlaces.
fn candidatos(raiz: &Path) -> Vec<String> {
    let git = |args: &[&str]| crate::orden("git").arg("-C").arg(raiz).args(args).output().ok().filter(|o| o.status.success()).map(|o| {
        let mut v: Vec<String> = o.stdout.split(|&b| b == 0).filter(|x| !x.is_empty()).map(|x| String::from_utf8_lossy(x).into_owned()).collect();
        v.sort();
        v.dedup();
        v
    });
    if let Some(mut v) = git(&["ls-files", "-c", "-z"]) {
        let nuevos = git(&["ls-files", "-o", "--exclude-standard", "-z"]).unwrap_or_default();
        v.extend(nuevos.into_iter().filter(|r| !r.split('/').any(|c| SALTAR.contains(&c))));
        return v;
    }
    let mut v = Vec::new();
    let mut pila = vec![PathBuf::new()];
    while let Some(rel) = pila.pop() {
        let Ok(rd) = std::fs::read_dir(raiz.join(&rel)) else { continue };
        let mut hijos: Vec<_> = rd.flatten().collect();
        hijos.sort_by_key(|d| d.file_name());
        for d in hijos {
            let nombre = d.file_name().to_string_lossy().into_owned();
            let Ok(t) = d.file_type() else { continue };
            let r = rel.join(&nombre);
            if t.is_dir() {
                if !SALTAR.contains(&nombre.as_str()) { pila.push(r); }
            } else if t.is_file() || t.is_symlink() {
                v.push(r.to_string_lossy().into_owned());
            }
            if v.len() > MAX_FICHEROS * 2 { return v; }
        }
    }
    v
}

/// El árbol del proyecto: por cada carpeta del sistema, sus ficheros con la ruta relativa (con `/`).
pub fn arbol(m: &Value) -> Value {
    let raices: Vec<Value> = carpetas(m).into_iter().map(|(raiz, prefijo)| {
        let mut fs = Vec::new();
        let mut truncado = false;
        for r in candidatos(&raiz) {
            // Solo ficheros que de verdad quedan dentro: ni enlaces que salen ni lo borrado que git aún sigue.
            let dentro = raiz.join(&r).canonicalize().ok().is_some_and(|c| c.starts_with(&raiz) && c.is_file());
            if !dentro { continue; }
            if fs.len() == MAX_FICHEROS { truncado = true; break; }
            fs.push(json!(r));
        }
        let nombre = raiz.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        json!({"nombre": nombre, "prefijo": prefijo, "ficheros": fs, "truncado": truncado})
    }).collect();
    json!({"raices": raices})
}

/// Las líneas con los secretos tapados (las reglas de `fragmento`), y cuántas se taparon. Un `.env*` se tapa entero
/// salvo los nombres de las variables y los comentarios.
fn tapar_lineas(m: &Value, ruta: &str, texto: &str, env: bool) -> (Vec<String>, usize) {
    let secretas = lineas_secretas(m, ruta);
    let (mut ocultos, mut en_pem) = (0, false);
    let lineas = texto.lines().enumerate().map(|(i, raw)| {
        let n = i + 1;
        let vacia = raw.trim().is_empty();
        let (mut t, tap) = if en_pem || raw.contains("-----BEGIN") { ("•••".to_string(), true) }
            else if env && !vacia && !raw.trim_start().starts_with('#') { (tapar_entera(raw), true) }
            else if secretas.contains(&n) && !vacia { (tapar_entera(raw), true) }
            else { tapar(raw) };
        if raw.contains("-----BEGIN") { en_pem = true; }
        if raw.contains("-----END") { en_pem = false; }
        if tap { ocultos += 1; }
        if t.chars().count() > MAX_ANCHO { t = t.chars().take(MAX_ANCHO).collect::<String>() + "…"; }
        t
    }).collect();
    (lineas, ocultos)
}

/// Ficheros que son credenciales enteros (`.env*`, `*.env`, `.netrc`, `.pgpass`, `.git-credentials`, `.npmrc`,
/// `.pypirc`, `credentials` de AWS…): se tapan todas sus líneas salvo comentarios y vacías.
fn de_credenciales(f: &Path) -> bool {
    let nombre = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    nombre.starts_with(".env") || nombre.ends_with(".env")
        || [".netrc", "_netrc", ".pgpass", ".git-credentials", ".npmrc", ".pypirc", ".dockercfg", "credentials"].contains(&nombre.as_str())
}

/// Un fichero del proyecto entero: texto o markdown con sus líneas tapadas; de una imagen, un binario o uno de más de
/// 2 MB, solo qué es y cuánto ocupa.
pub fn leer(m: &Value, ruta: &str) -> Result<Value, String> {
    let f = resolver(m, ruta).ok_or("Ese fichero no está en las carpetas del proyecto (o no está en esta máquina).")?;
    let tamano = std::fs::metadata(&f).map(|x| x.len()).map_err(|e| e.to_string())?;
    let solo = |tipo: &str| json!({"ruta": ruta, "tipo": tipo, "tamano": tamano, "total": 0, "lineas": [], "ocultos": 0});
    if tamano > MAX_BYTES { return Ok(solo("grande")); }
    if mime(&f).is_some() { return Ok(solo("imagen")); }
    let b = std::fs::read(&f).map_err(|e| e.to_string())?;
    if b.iter().take(8000).any(|&c| c == 0) { return Ok(solo("binario")); }
    let md = f.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
    let (lineas, ocultos) = tapar_lineas(m, ruta, &String::from_utf8_lossy(&b), de_credenciales(&f));
    Ok(json!({"ruta": ruta, "tipo": if md { "markdown" } else { "texto" }, "tamano": tamano, "total": lineas.len(), "lineas": lineas, "ocultos": ocultos}))
}

/// La ruta absoluta de un fichero del proyecto, solo si queda dentro de sus carpetas (para abrirlo en el editor).
pub fn absoluta(m: &Value, ruta: &str) -> Result<PathBuf, String> {
    resolver(m, ruta).ok_or_else(|| "Ese fichero no está en las carpetas del proyecto.".to_string())
}

/// Los bytes de una imagen del proyecto, con su tipo MIME. Nada que no sea imagen.
pub fn crudo(m: &Value, ruta: &str) -> Result<(Vec<u8>, &'static str), String> {
    let f = resolver(m, ruta).ok_or("Ese fichero no está en las carpetas del proyecto.")?;
    let tipo = mime(&f).ok_or("Solo se sirven imágenes.")?;
    if std::fs::metadata(&f).map(|x| x.len()).unwrap_or(u64::MAX) > MAX_BYTES { return Err("La imagen es demasiado grande.".into()); }
    Ok((std::fs::read(&f).map_err(|e| e.to_string())?, tipo))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn carpeta(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc-fich-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn escribir(d: &std::path::Path, r: &str, t: &str) {
        let f = d.join(r);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }
    fn modelo(d: &std::path::Path) -> serde_json::Value {
        json!({"sistema": {"fuente": {"ruta": d.to_string_lossy()}}})
    }
    fn lista(v: &serde_json::Value) -> Vec<String> {
        let mut l: Vec<String> = v["raices"][0]["ficheros"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
        l.sort();
        l
    }

    #[test]
    fn arbol_con_git_respeta_gitignore() {
        let d = carpeta("git");
        crate::orden("git").arg("-C").arg(&d).args(["init", "-q"]).status().unwrap();
        escribir(&d, ".gitignore", "secreto/\n");
        escribir(&d, "a.md", "# A\n");
        escribir(&d, "src/b.rs", "fn main() {}\n");
        escribir(&d, "secreto/c.txt", "x\n");
        let a = arbol(&modelo(&d));
        assert_eq!(lista(&a), vec![".gitignore", "a.md", "src/b.rs"]);
        assert_eq!(a["raices"][0]["prefijo"], "");
        assert_eq!(a["raices"][0]["truncado"], false);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn arbol_con_git_sin_gitignore_salta_node_modules() {
        // Sin .gitignore, lo no seguido de node_modules no debe comerse el límite ni salir en el árbol.
        let d = carpeta("git-sin-ignore");
        crate::orden("git").arg("-C").arg(&d).args(["init", "-q"]).status().unwrap();
        escribir(&d, "node_modules/x.js", "x\n");
        escribir(&d, "target/y", "y\n");
        escribir(&d, "src/a.js", "a\n");
        assert_eq!(lista(&arbol(&modelo(&d))), vec!["src/a.js"]);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn arbol_sin_git_salta_carpetas() {
        let d = carpeta("sin-git");
        for r in ["node_modules/x.js", "target/y", ".venv/z", "__pycache__/w.pyc", ".git/HEAD", "src/a.py"] {
            escribir(&d, r, "x\n");
        }
        assert_eq!(lista(&arbol(&modelo(&d))), vec!["src/a.py"]);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn arbol_corta_en_max() {
        let d = carpeta("max");
        for i in 0..MAX_FICHEROS + 5 {
            std::fs::write(d.join(format!("f{i}")), "").unwrap();
        }
        let a = arbol(&modelo(&d));
        assert_eq!(a["raices"][0]["ficheros"].as_array().unwrap().len(), MAX_FICHEROS);
        assert_eq!(a["raices"][0]["truncado"], true);
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn arbol_vacio_si_la_carpeta_no_esta() {
        let m = json!({"sistema": {"fuente": {"ruta": "/no/existe/pc-fich"}}});
        assert_eq!(arbol(&m), json!({"raices": []}));
    }

    #[test]
    fn no_sigue_enlaces_que_salen() {
        let d = carpeta("enlace");
        let fuera = carpeta("enlace-fuera");
        escribir(&fuera, "secreto.txt", "nada\n");
        escribir(&d, "dentro.txt", "hola\n");
        std::os::unix::fs::symlink(&fuera, d.join("fuera")).unwrap();
        std::os::unix::fs::symlink(fuera.join("secreto.txt"), d.join("suelto.txt")).unwrap();
        let m = modelo(&d);
        assert_eq!(lista(&arbol(&m)), vec!["dentro.txt"]);
        assert!(leer(&m, "fuera/secreto.txt").is_err());
        assert!(leer(&m, "suelto.txt").is_err());
        std::fs::remove_dir_all(&d).ok();
        std::fs::remove_dir_all(&fuera).ok();
    }

    #[test]
    fn leer_tapa_secretos_y_env() {
        let d = carpeta("secretos");
        escribir(&d, "config.py", "API_KEY = 'aB3dE5fG7hJ9kL1mN'\nnombre = 'pepe'\n");
        escribir(&d, "sub/.env.local", "DB_PASS=x\n# nota\n\n");
        escribir(&d, "clave.pem", "antes\n-----BEGIN PRIVATE KEY-----\nMIIabc\n-----END PRIVATE KEY-----\ndespues\n");
        let m = modelo(&d);
        let c = leer(&m, "config.py").unwrap();
        assert_eq!(c["tipo"], "texto");
        assert_eq!(c["lineas"], json!(["API_KEY = •••", "nombre = 'pepe'"]));
        assert_eq!(c["ocultos"], 1);
        assert_eq!(c["total"], 2);
        let e = leer(&m, "sub/.env.local").unwrap();
        assert_eq!(e["lineas"], json!(["DB_PASS=•••", "# nota", ""]));
        let p = leer(&m, "clave.pem").unwrap();
        assert_eq!(p["lineas"], json!(["antes", "•••", "•••", "•••", "despues"]));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn leer_tapa_enteros_los_ficheros_de_credenciales() {
        let d = carpeta("credenciales");
        let casos = [(".netrc", "machine gh.com login yo password s3cretoLargo99\n"),
            ("_netrc", "machine gh.com login yo password s3cretoLargo99\n"),
            (".pgpass", "db:5432:*:yo:s3cretoLargo99\n"),
            (".git-credentials", "https://yo:s3cretoLargo99@github.com\n"),
            (".npmrc", "//registry.npmjs.org/:_authToken=s3cretoLargo99\n"),
            (".pypirc", "[pypi]\npassword = s3cretoLargo99\n"),
            ("aws/credentials", "[default]\naws_secret_access_key = s3cretoLargo99\n"),
            ("prod.env", "DB_PASS=s3cretoLargo99\n"),
            ("conf/app.ENV", "DB_PASS=s3cretoLargo99\n")];
        for (r, t) in casos { escribir(&d, r, t); }
        let m = modelo(&d);
        for (r, _) in casos {
            let v = leer(&m, r).unwrap();
            let todo = v["lineas"].to_string();
            assert!(!todo.contains("s3creto"), "{r} deja ver el secreto: {todo}");
            assert!(v["ocultos"].as_u64().unwrap() >= 1, "{r}");
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn leer_rechaza_fuera_y_dice_tipos() {
        let d = carpeta("tipos");
        escribir(&d, "README.md", "# Hola\n");
        std::fs::write(d.join("datos.bin"), [1u8, 0, 2, 3]).unwrap();
        std::fs::write(d.join("logo.png"), [0x89u8, b'P', b'N', b'G', 0]).unwrap();
        let g = std::fs::File::create(d.join("grande.txt")).unwrap();
        g.set_len(2_000_001).unwrap();
        let m = modelo(&d);
        assert!(leer(&m, "../../etc/passwd").is_err());
        assert!(leer(&m, "/etc/passwd").is_err());
        assert_eq!(leer(&m, "README.md").unwrap()["tipo"], "markdown");
        let b = leer(&m, "datos.bin").unwrap();
        assert_eq!((b["tipo"].as_str(), b["tamano"].as_u64()), (Some("binario"), Some(4)));
        assert_eq!(leer(&m, "logo.png").unwrap()["tipo"], "imagen");
        let gr = leer(&m, "grande.txt").unwrap();
        assert_eq!((gr["tipo"].as_str(), gr["tamano"].as_u64()), (Some("grande"), Some(2_000_001)));
        assert!(gr["lineas"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn absoluta_solo_dentro() {
        let d = carpeta("absoluta");
        escribir(&d, "src/a.py", "x\n");
        let m = modelo(&d);
        assert_eq!(absoluta(&m, "src/a.py").unwrap(), d.canonicalize().unwrap().join("src/a.py"));
        assert!(absoluta(&m, "../../etc/passwd").is_err());
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn crudo_solo_imagenes() {
        let d = carpeta("crudo");
        std::fs::write(d.join("logo.png"), [0x89u8, b'P', b'N', b'G']).unwrap();
        escribir(&d, "a.md", "# A\n");
        let m = modelo(&d);
        assert_eq!(crudo(&m, "logo.png").unwrap(), (vec![0x89u8, b'P', b'N', b'G'], "image/png"));
        assert!(crudo(&m, "a.md").is_err());
        std::fs::remove_dir_all(&d).ok();
    }
}
