//! Unas líneas de código alrededor de una cita fichero:línea, para "llegar al código" desde el mapa sin que sea lo
//! principal. Solo lee, y solo lo que el propio modelo cita: una ruta que no aparece en el modelo no se sirve, y la
//! que aparece tiene que quedar dentro de las carpetas del sistema (su fuente, la raíz de su repositorio o
//! `sistema.fuente.junto`). Los valores que parecen secretos se tapan antes de salir.

use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ALREDEDOR: usize = 6;
pub(crate) const MAX_BYTES: u64 = 2_000_000;
const MAX_ANCHO: usize = 240;

/// ¿Cita el modelo esta ruta en algún sitio (`{"ruta": ...}`)?
fn citada(v: &Value, ruta: &str) -> bool {
    match v {
        Value::Object(o) => o.get("ruta").and_then(Value::as_str) == Some(ruta) || o.values().any(|x| citada(x, ruta)),
        Value::Array(a) => a.iter().any(|x| citada(x, ruta)),
        _ => false,
    }
}

fn raices(m: &Value) -> Vec<PathBuf> {
    let f = &m["sistema"]["fuente"];
    let mut r: Vec<PathBuf> = f["ruta"].as_str().map(PathBuf::from).into_iter().collect();
    if let Some(base) = r.first().cloned() {
        if let Some(top) = crate::orden("git").arg("-C").arg(&base).args(["rev-parse", "--show-toplevel"]).output().ok()
            .filter(|o| o.status.success()).and_then(|o| String::from_utf8(o.stdout).ok()).map(|s| PathBuf::from(s.trim()))
        {
            r.push(top);
        }
    }
    r.extend(f["junto"].as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from));
    r.into_iter().filter_map(|p| p.canonicalize().ok()).collect()
}

pub(crate) fn resolver(m: &Value, r: &str) -> Option<PathBuf> {
    let raices = raices(m);
    let p = Path::new(r);
    let mut candidatos: Vec<PathBuf> = if p.is_absolute() { vec![p.to_path_buf()] } else { raices.iter().map(|b| b.join(r)).collect() };
    // Con el nombre del repositorio principal delante (`sistema.fuente.prefijo`).
    if let (Some(p), Some(base)) = (m["sistema"]["fuente"]["prefijo"].as_str(), m["sistema"]["fuente"]["ruta"].as_str()) {
        if let Some(resto) = r.strip_prefix(p).and_then(|x| x.strip_prefix('/')) {
            candidatos.push(Path::new(base).join(resto));
        }
    }
    // Código en otro repositorio del sistema: la cita empieza por el nombre de su carpeta.
    for j in m["sistema"]["fuente"]["junto"].as_array().into_iter().flatten().filter_map(Value::as_str).map(Path::new) {
        if let Some(resto) = j.file_name().and_then(|n| n.to_str()).and_then(|n| r.strip_prefix(n)).and_then(|x| x.strip_prefix('/')) {
            candidatos.push(j.join(resto));
        }
    }
    candidatos.into_iter().filter_map(|c| c.canonicalize().ok()).find(|c| c.is_file() && raices.iter().any(|b| c.starts_with(b)))
}

/// Tapa lo que parece un secreto: el valor tras `CLAVE=`/`clave:` cuando el nombre suena a contraseña, token o clave;
/// los bloques PEM; y las cadenas largas de aspecto aleatorio.
pub fn tapar(l: &str) -> (String, bool) {
    // Primero lo que tiene forma conocida (tokens de servicios, direcciones con clave, tarjetas, IBAN, DNI…).
    let (l, conocidos) = crate::secretos::tapar(l, true);
    let (s, otros) = tapar_por_nombre(&l);
    (s, otros || !conocidos.is_empty())
}

/// Lo que parece secreto por su nombre o su aspecto, aunque no tenga forma conocida.
fn tapar_por_nombre(l: &str) -> (String, bool) {
    static NOMBRE: OnceLock<Regex> = OnceLock::new();
    static LARGA: OnceLock<Regex> = OnceLock::new();
    let nombre = NOMBRE.get_or_init(|| Regex::new(r#"(?i)((?:pass(?:word|wd)?|secret|token|api_?key|access_?key|private_?key|client_secret|credential|auth)[\w"'\]]*\s*[:=]\s*)(.+)"#).unwrap());
    let larga = LARGA.get_or_init(|| Regex::new(r"[A-Za-z0-9+/_\-]{32,}={0,2}").unwrap());
    if l.contains("-----BEGIN") && l.contains("PRIVATE KEY") {
        return ("••• (clave privada oculta)".into(), true);
    }
    let mut tapado = false;
    let mut s = nombre.replace(l, |c: &regex::Captures| {
        let v = c[2].trim();
        // `os.environ["TOKEN"]`, `settings.SECRET`, `None`, `""`: no son valores; se dejan.
        if v.len() < 6 || v.starts_with("os.") || v.starts_with("env") || v.starts_with("settings.") || v.starts_with("process.env") || v == "None" || v == "null" {
            return c[0].to_string();
        }
        tapado = true;
        format!("{}•••", &c[1])
    }).into_owned();
    if larga.is_match(&s) {
        // Rutas e identificadores largos con letras y cifras mezcladas parecen claves; los nombres_largos_con_guiones no.
        s = larga.replace_all(&s, |c: &regex::Captures| {
            let t = &c[0];
            let mezcla = t.chars().any(|x| x.is_ascii_digit()) && t.chars().any(|x| x.is_ascii_uppercase()) && t.chars().any(|x| x.is_ascii_lowercase());
            if mezcla { tapado = true; "•••".to_string() } else { t.to_string() }
        }).into_owned();
    }
    (s, tapado)
}

/// Líneas de este fichero que un problema del modelo señala como secreto ("Hay un secreto escrito…", "clave privada"):
/// esas y las dos siguientes se tapan enteras, aunque el nombre no suene a contraseña o el valor siga en otra línea.
pub(crate) fn lineas_secretas(m: &Value, ruta: &str) -> Vec<usize> {
    m["hallazgos"].as_array().into_iter().flatten()
        .filter(|h| h["tipo"] == "secreto" || h["frase"].as_str().is_some_and(|f| { let f = f.to_lowercase(); f.contains("secreto") || f.contains("clave privada") }))
        .flat_map(|h| h["codigo"].as_array().into_iter().flatten())
        .filter(|c| c["ruta"].as_str() == Some(ruta))
        .filter_map(|c| c["linea"].as_u64().map(|l| l as usize))
        .flat_map(|l| l..=l + 2).collect()
}

/// Deja el nombre (hasta el primer `:` o `=`) y tapa el resto de la línea.
pub(crate) fn tapar_entera(l: &str) -> String {
    match l.find([':', '=']) {
        Some(i) => format!("{}•••", &l[..=i]),
        None => format!("{}•••", &l[..l.len() - l.trim_start().len()]),
    }
}

pub fn fragmento(m: &Value, ruta: &str, linea: usize) -> Result<Value, String> {
    if ruta.is_empty() || !citada(m, ruta) {
        return Err("Esa ruta no la cita el modelo.".into());
    }
    let f = resolver(m, ruta).ok_or("No encuentro ese fichero en tu copia local: puede que el mapa sea de otra rama o que tu copia vaya por detrás.")?;
    if std::fs::metadata(&f).map(|x| x.len()).unwrap_or(u64::MAX) > MAX_BYTES {
        return Err("El fichero es demasiado grande para enseñarlo aquí.".into());
    }
    let b = std::fs::read(&f).map_err(|e| e.to_string())?;
    if b.iter().take(8000).any(|&c| c == 0) {
        return Err("No es un fichero de texto.".into());
    }
    let texto = String::from_utf8_lossy(&b);
    let todas: Vec<&str> = texto.lines().collect();
    let l = linea.max(1);
    if l > todas.len() {
        return Err(format!("El fichero tiene {} líneas: la {l} ya no existe (el mapa puede estar viejo).", todas.len()));
    }
    let (desde, hasta) = (l.saturating_sub(ALREDEDOR).max(1), (l + ALREDEDOR).min(todas.len()));
    let mut ocultos = 0;
    let mut en_pem = false;
    let secretas = lineas_secretas(m, ruta);
    let lineas: Vec<Value> = (desde..=hasta).map(|n| {
        let raw = todas[n - 1];
        let (mut t, tap) = if en_pem { ("•••".to_string(), true) }
            else if secretas.contains(&n) && !raw.trim().is_empty() { (tapar_entera(raw), true) }
            else { tapar(raw) };
        if raw.contains("-----BEGIN") { en_pem = true; }
        if raw.contains("-----END") { en_pem = false; }
        if tap { ocultos += 1; }
        if t.chars().count() > MAX_ANCHO { t = t.chars().take(MAX_ANCHO).collect::<String>() + "…"; }
        json!({"n": n, "t": t})
    }).collect();
    Ok(json!({"ruta": ruta, "linea": l, "total": todas.len(), "lineas": lineas, "ocultos": ocultos}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tapa_secretos_y_deja_lo_demas() {
        assert_eq!(tapar("API_KEY = 'aB3dE5fG7hJ9kL1mN'").0, "API_KEY = •••");
        assert!(tapar("password: hunter2hunter2").1);
        assert!(!tapar("token = os.environ['TOKEN']").1);
        assert!(!tapar("def guardar_ubicacion(request):").1);
        assert!(tapar("x = 'Zk9QmA2bX7yR4tLp8sWn3vHc6dFj1gKe'").1);
        assert!(!tapar("from apps.punches.serializers_delegated_location import X").1);
        // Con forma conocida aunque el nombre no suene a secreto (lista de `secretos`).
        let (t, si) = tapar(&format!("HOOK = \"{}T0000AAAA/B0000BBBB/{}\"", ["https://hooks.", "slack.com/services/"].concat(), "x1Y2".repeat(6)));
        assert!(si && t == "HOOK = \"•••\"", "{t}");
        assert_eq!(tapar("cuenta: ES91 2100 0418 4502 0005 1332").0, "cuenta: •••");
    }

    #[test]
    fn solo_lo_citado_y_dentro_del_sistema() {
        let d = std::env::temp_dir().join(format!("pc-frag-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/a.py"), (1..=30).map(|i| format!("linea {i}\n")).collect::<String>()).unwrap();
        std::fs::write(d.join("src/b.py"), "otra\n").unwrap();
        let m = json!({"sistema": {"fuente": {"ruta": d.to_string_lossy()}}, "hallazgos": [{"codigo": [{"ruta": "src/a.py", "linea": 20}]}]});
        let f = fragmento(&m, "src/a.py", 20).unwrap();
        assert_eq!(f["lineas"].as_array().unwrap().len(), 13);
        assert_eq!(f["lineas"][6]["t"], "linea 20");
        assert!(fragmento(&m, "src/b.py", 1).is_err(), "no citado");
        let m2 = json!({"sistema": {"fuente": {"ruta": d.join("src").to_string_lossy()}}, "x": [{"ruta": "../../../etc/passwd"}]});
        assert!(fragmento(&m2, "../../../etc/passwd", 1).is_err(), "fuera del sistema");
        assert!(fragmento(&m, "src/a.py", 99).unwrap_err().contains("30 líneas"));
        // Lo que un problema señala como secreto se tapa entero, con la línea siguiente (valor partido).
        let m3 = json!({"sistema": {"fuente": {"ruta": d.to_string_lossy()}}, "hallazgos": [{"frase": "Hay un secreto escrito en el código", "codigo": [{"ruta": "src/a.py", "linea": 20}]}]});
        let f3 = fragmento(&m3, "src/a.py", 20).unwrap();
        assert_eq!(f3["lineas"][6]["t"], "•••");
        assert_eq!(f3["lineas"][7]["t"], "•••");
        assert_eq!(f3["lineas"][9]["t"], "linea 23");
        assert_eq!(tapar_entera("    \"oauth_token\": \"abc\""), "    \"oauth_token\":•••");
        std::fs::remove_dir_all(&d).ok();
    }
}
