//! Los agentes de programación que PactoCode abre en sus consolas: Claude Code, Codex CLI, Gemini CLI… Cada uno es
//! un adaptador del trait `Agente`; el resto de PactoCode (consolas, "Te necesita", tareas, reabrir tras un apagón,
//! reparto de peticiones, cuentas por proyecto) habla solo con el trait. Diseño en UX.md, "Agentes intercambiables".
//!
//! Lo que un agente no sabe hacer lo dice `puede()`, y la pantalla no lo promete: sin `uso`, "sin datos"; sin
//! `estado`, se deduce de sus avisos (los ganchos que llaman a `/api/aviso`).

mod claude;
mod codex;
mod gemini;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub use claude::Claude;

/// Qué sabe hacer un agente.
#[derive(Clone, Copy, Default)]
pub struct Capacidades {
    /// Reanudar una conversación guardada al reabrir su consola.
    pub reanudar: bool,
    /// Arrancar con un primer mensaje ya enviado (tareas, Ciérralo).
    pub primer_mensaje: bool,
    /// Dar nombre a la sesión al lanzarla.
    pub nombre_sesion: bool,
    /// Decir por sí mismo si trabaja o espera (sin depender de sus avisos).
    pub estado: bool,
    /// Ganchos que avisan a "Te necesita" (espera, termina, sigue).
    pub avisos: bool,
    /// Uso y cuota de la cuenta.
    pub uso: bool,
    /// El MCP de PactoCode se le pasa al lanzarlo; si no, hay que añadirlo a su configuración ("Conectar").
    pub mcp_por_orden: bool,
}

/// Lo necesario para lanzar un agente en una consola.
pub struct Lanzar<'a> {
    /// Carpeta donde trabaja (ya comprobada).
    pub cwd: &'a Path,
    /// Nombre de la sesión, para los que lo admiten.
    pub nombre: &'a str,
    /// Carpeta de datos de PactoCode, por si el agente necesita un fichero propio (configuración MCP).
    pub datos: &'a Path,
    /// El ejecutable de PactoCode, para conectarle su MCP (`pactocode --mcp`).
    pub pactocode: &'a Path,
    /// Conversación que reanudar (ya comprobada con `guardada`).
    pub reanudar: Option<&'a str>,
    /// Opciones con que ya corría la sesión que se trae o se reabre (`Agente::opciones`).
    pub opciones: &'a [String],
    /// Primer mensaje.
    pub primer: Option<&'a str>,
}

/// Variables de entorno de una cuenta: las que se fijan y las que se quitan.
#[derive(Default)]
pub struct Entorno {
    pub fijar: Vec<(String, String)>,
    pub quitar: Vec<String>,
}

/// Una sesión viva de un agente, según el propio agente.
pub struct SesionViva {
    pub id: String,
    /// "trabajando", "esperando" u otro texto suyo.
    pub estado: String,
    pub nombre: String,
}

pub trait Agente: Send + Sync {
    /// Se guarda en cada consola (`orden`) y en `consolas.json`: "claude", "codex", "gemini".
    fn id(&self) -> &'static str;
    /// Para la pantalla: "Claude Code", "Codex CLI"…
    fn nombre(&self) -> &'static str;
    /// Quién lo hace, para el texto de las cuentas ("Anthropic", "OpenAI", "Google").
    fn empresa(&self) -> &'static str;
    /// Su ejecutable, si está en esta máquina.
    fn programa(&self) -> Option<PathBuf>;
    fn puede(&self) -> Capacidades;
    /// Las cuentas de esta máquina, "desarrollo" (la de la carpeta por defecto) primero.
    fn cuentas(&self) -> Vec<String>;
    /// Su carpeta de configuración para una cuenta.
    fn config(&self, cuenta: &str) -> PathBuf;
    fn entorno(&self, cuenta: &str) -> Entorno;
    /// El correo con que está iniciada la cuenta, si se puede leer de su configuración.
    fn correo(&self, cuenta: &str) -> Option<String>;
    /// Cómo se crea una cuenta nueva, para el aviso de la regla de GitHub sin cuenta.
    fn como_crear_cuenta(&self) -> String;
    /// Los argumentos para lanzarlo.
    fn orden(&self, l: &Lanzar) -> Result<Vec<String>, String>;
    /// Lo que el agente dice de la sesión de ese proceso, si lo dice.
    fn sesion(&self, _pid: u32, _cuenta: &str) -> Option<SesionViva> {
        None
    }
    /// De los argumentos de un proceso suyo, los que hay que repetir para que siga igual (permisos, modelo).
    fn opciones(&self, _args: &[String]) -> Vec<String> {
        vec![]
    }
    /// ¿Guardó el agente esa conversación, de modo que se pueda reanudar?
    fn guardada(&self, cuenta: &str, sesion: &str) -> bool;
    /// Qué hay que añadir a su configuración para avisar a "Te necesita" y usar el MCP de PactoCode: (fichero,
    /// contenido nuevo entero). None si no hace falta nada o no se sabe hacer.
    fn conectar(&self, _cuenta: &str, _aviso: &Path, _pactocode: &Path) -> Option<(PathBuf, String)> {
        None
    }
}

static CLAUDE: Claude = Claude;
static CODEX: codex::Codex = codex::Codex;
static GEMINI: gemini::Gemini = gemini::Gemini;

/// Todos los agentes que PactoCode sabe abrir, Claude Code primero.
pub fn todos() -> [&'static dyn Agente; 3] {
    [&CLAUDE, &CODEX, &GEMINI]
}

/// El agente de ese id; None para "shell" y desconocidos.
pub fn de(id: &str) -> Option<&'static dyn Agente> {
    todos().into_iter().find(|a| a.id() == id)
}

/// Lo que la pantalla necesita saber de cada agente.
pub fn lista() -> Value {
    json!(todos().iter().map(|a| {
        let p = a.puede();
        json!({"id": a.id(), "nombre": a.nombre(), "empresa": a.empresa(), "instalado": a.programa().is_some(),
            "puede": {"reanudar": p.reanudar, "primer_mensaje": p.primer_mensaje, "nombre_sesion": p.nombre_sesion, "estado": p.estado,
                "avisos": p.avisos, "uso": p.uso, "mcp_por_orden": p.mcp_por_orden}})
    }).collect::<Vec<_>>())
}

pub(crate) fn casa() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// Dónde está un programa. Un servicio de systemd no lleva el PATH de la persona: se busca en el PATH y en los sitios
/// donde lo dejan sus instaladores (el suyo, npm, nvm, bun).
pub(crate) fn buscar(nombre: &str) -> Option<PathBuf> {
    let mut sitios: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let c = casa();
    sitios.extend([c.join(".local/bin"), c.join(".claude/local"), c.join(".npm-global/bin"), c.join(".bun/bin"), c.join(".cargo/bin"), PathBuf::from("/usr/local/bin")]);
    let mut nvm: Vec<PathBuf> = std::fs::read_dir(c.join(".nvm/versions/node")).into_iter().flatten().flatten().map(|d| d.path().join("bin")).collect();
    nvm.sort();
    sitios.extend(nvm.into_iter().rev());
    sitios.into_iter().map(|d| d.join(nombre)).find(|f| f.is_file())
}

/// Las cuentas con la convención "carpeta por defecto + `~/PREFIJO-NOMBRE`": "desarrollo" y una por cada carpeta.
pub(crate) fn cuentas_por_prefijo(prefijo: &str) -> Vec<String> {
    let mut v = vec!["desarrollo".to_string()];
    if let Ok(rd) = std::fs::read_dir(casa()) {
        let mut otras: Vec<String> = rd.flatten().filter(|d| d.path().is_dir())
            .filter_map(|d| d.file_name().to_str()?.strip_prefix(prefijo).filter(|n| !n.is_empty()).map(String::from)).collect();
        otras.sort();
        v.extend(otras);
    }
    v
}

/// Un id de sesión: un UUID. Va de argumento al agente y en el nombre de un fichero.
pub fn sesion_valida(s: &str) -> bool {
    s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// ¿Hay bajo `dir` (hasta `hondo` niveles) un fichero cuyo nombre contiene `sesion`?
pub(crate) fn hay_fichero_con(dir: &Path, sesion: &str, hondo: usize) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    for d in rd.flatten() {
        let p = d.path();
        if p.is_dir() {
            if hondo > 0 && hay_fichero_con(&p, sesion, hondo - 1) {
                return true;
            }
        } else if d.file_name().to_string_lossy().contains(sesion) {
            return true;
        }
    }
    false
}

/// La parte central de un JWT (base64url), como JSON: el correo de las cuentas de OpenAI va en su `id_token`.
pub(crate) fn jwt(token: &str) -> Option<Value> {
    let parte = token.split('.').nth(1)?;
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::new();
    for c in parte.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => break,
            _ => return None,
        } as u32;
        bits = (bits << 6) | v;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    serde_json::from_slice(&out).ok()
}

/// Un texto como cadena de TOML entre comillas (para `codex -c clave=valor`).
pub(crate) fn toml_cadena(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Añade a un JSON de configuración con ganchos al estilo de Claude Code / Gemini CLI (`hooks.EVENTO = [{matcher?,
/// hooks: [{type, command}]}]`) los de PactoCode, sin tocar los que ya hubiera ni repetir los nuestros (tampoco uno
/// que llame a otra copia de `pactocode-aviso.sh` con lo mismo, como la de `~/.claude`).
pub(crate) fn con_ganchos(mut v: Value, ganchos: &[(&str, String)]) -> Value {
    if !v.is_object() {
        v = json!({});
    }
    if !v["hooks"].is_object() {
        v["hooks"] = json!({});
    }
    let mut falta = false;
    for (evento, orden) in ganchos {
        if !v["hooks"][*evento].is_array() {
            v["hooks"][*evento] = json!([]);
        }
        let cola = orden.split_once("pactocode-aviso.sh").map(|(_, c)| c.to_string());
        let mismo = |c: &str| c == orden || cola.as_deref().is_some_and(|k| c.split_once("pactocode-aviso.sh").is_some_and(|(_, x)| x == k));
        let ya = v["hooks"][*evento].as_array().unwrap().iter()
            .any(|g| g["hooks"].as_array().is_some_and(|h| h.iter().any(|x| x["command"].as_str().is_some_and(mismo))));
        if !ya {
            v["hooks"][*evento].as_array_mut().unwrap().push(json!({"hooks": [{"type": "command", "command": orden}]}));
            falta = true;
        }
    }
    // Los que ponía el modo desatendido, que ya no existe, no hacen nada: se quitan cuando toca escribir el fichero, pero
    // por ellos solos no se pide volver a conectar.
    if falta { sin_ganchos_viejos(v) } else { v }
}

/// Quita los ganchos de permisos de PactoCode que ya no se usan: "antes AGENTE", y "permiso" en Claude Code.
fn sin_ganchos_viejos(mut v: Value) -> Value {
    let viejo = |c: &str| c.split_once("pactocode-aviso.sh").is_some_and(|(_, x)| x.starts_with(" antes ") || x == " permiso claude");
    let Some(h) = v["hooks"].as_object_mut() else { return v };
    for grupos in h.values_mut().filter_map(|g| g.as_array_mut()) {
        grupos.retain_mut(|g| {
            let Some(l) = g["hooks"].as_array_mut() else { return true };
            let n = l.len();
            l.retain(|x| !x["command"].as_str().is_some_and(viejo));
            l.len() == n || !l.is_empty()
        });
    }
    h.retain(|_, g| g.as_array().is_none_or(|l| !l.is_empty()));
    v
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn sesion_valida_solo_uuid() {
        assert!(sesion_valida("1c8b06de-2097-4c66-b3d8-af9334826731"));
        for s in ["", "../../etc/passwd", "1c8b06de-2097-4c66-b3d8-af933482673z", "--resume", "1c8b06de 2097-4c66-b3d8-af9334826731"] {
            assert!(!sesion_valida(s), "{s}");
        }
    }

    #[test]
    fn lee_el_correo_de_un_jwt() {
        // {"email":"ana@ejemplo.org"} en base64url, sin relleno.
        let t = "x.eyJlbWFpbCI6ImFuYUBlamVtcGxvLm9yZyJ9.firma";
        assert_eq!(jwt(t).unwrap()["email"], "ana@ejemplo.org");
        assert!(jwt("sin-puntos").is_none());
    }

    #[test]
    fn toml_escapa() {
        assert_eq!(toml_cadena(r#"/a "b"\c"#), r#""/a \"b\"\\c""#);
    }

    #[test]
    fn ganchos_sin_repetir_ni_pisar() {
        let v = json!({"model": "x", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "otro"}]}]}});
        let g = [("Stop", "aviso termina".to_string()), ("Notification", "aviso espera".to_string())];
        let v = con_ganchos(v, &g);
        let v = con_ganchos(v, &g);
        assert_eq!(v["model"], "x");
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2, "el suyo y el nuestro, una vez");
        assert_eq!(v["hooks"]["Notification"].as_array().unwrap().len(), 1);
        // Otra copia del gancho con el mismo evento cuenta como puesta.
        let v = json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "bash /home/x/.claude/pactocode-aviso.sh termina"}]}]}});
        let v = con_ganchos(v, &[("Stop", "bash /datos/pactocode-aviso.sh termina".to_string()), ("Notification", "bash /datos/pactocode-aviso.sh espera".to_string())]);
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(v["hooks"]["Notification"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn los_ganchos_del_modo_desatendido_se_quitan_al_conectar() {
        let g = |c: &str| json!({"hooks": [{"type": "command", "command": c}]});
        let viejos = json!({"hooks": {"Stop": [g("bash /d/pactocode-aviso.sh termina")],
            "PermissionRequest": [g("bash /d/pactocode-aviso.sh permiso claude")],
            "PreToolUse": [g("bash /d/pactocode-aviso.sh antes claude"), g("el suyo")]}});
        let termina = ("Stop", "bash /d/pactocode-aviso.sh termina".to_string());
        // Con lo que hace falta ya puesto, el fichero no se toca: sigue saliendo conectado.
        assert_eq!(con_ganchos(viejos.clone(), &[termina.clone()]), viejos);
        // Cuando hay algo que añadir, se van; lo de la persona se queda.
        let v = con_ganchos(viejos, &[termina, ("Notification", "bash /d/pactocode-aviso.sh espera".to_string())]);
        assert!(v["hooks"]["PermissionRequest"].is_null());
        assert_eq!(v["hooks"]["PreToolUse"], json!([g("el suyo")]));
    }

    #[test]
    fn todos_tienen_id_distinto_y_shell_no_es_agente() {
        let ids: Vec<&str> = todos().iter().map(|a| a.id()).collect();
        assert_eq!(ids, ["claude", "codex", "gemini"]);
        assert!(de("shell").is_none());
    }
}
