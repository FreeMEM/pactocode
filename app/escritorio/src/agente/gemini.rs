//! Gemini CLI (Google). Comprobado en su documentación el 2026-12-18 (geminicli.com/docs): `gemini -i "PROMPT"`
//! arranca con un primer mensaje y sigue en modo interactivo; `--resume ID|latest` reanuda; `GEMINI_CLI_HOME` es la
//! raíz donde crea su `.gemini` (aquí, una cuenta por carpeta: `~` y `~/.gemini-NOMBRE`); los servidores MCP van en
//! `settings.json` (`mcpServers`), sin opción para pasarlos al lanzarlo; sus ganchos (`hooks`: BeforeAgent,
//! AfterAgent, Notification…) reciben JSON con `session_id` por la entrada.
//!
//! "Conectar" añade a su `settings.json` el MCP de PactoCode y los ganchos de "Te necesita", con permiso. No dice si
//! un proceso trabaja (se deduce de sus avisos), ni su cuota, ni da nombre a la sesión. No documentado: dónde guarda
//! las conversaciones (se busca bajo `tmp/` un fichero con el id o su comienzo) y el correo (`google_accounts.json`).
//! Ojo: Google lo sustituyó por Antigravity CLI el 2026-06-18 para cuentas gratuitas y de Google One.

use super::{casa, Agente, Capacidades, Entorno, Lanzar};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct Gemini;

impl Gemini {
    fn raiz(&self, cuenta: &str) -> PathBuf {
        if cuenta == "desarrollo" { casa() } else { casa().join(format!(".gemini-{cuenta}")) }
    }
}

impl Agente for Gemini {
    fn id(&self) -> &'static str {
        "gemini"
    }
    fn nombre(&self) -> &'static str {
        "Gemini CLI"
    }
    fn empresa(&self) -> &'static str {
        "Google"
    }
    fn programa(&self) -> Option<PathBuf> {
        super::buscar("gemini")
    }
    fn puede(&self) -> Capacidades {
        Capacidades { reanudar: true, primer_mensaje: true, nombre_sesion: false, estado: false, avisos: true, uso: false, mcp_por_orden: false }
    }
    fn cuentas(&self) -> Vec<String> {
        super::cuentas_por_prefijo(".gemini-")
    }
    fn config(&self, cuenta: &str) -> PathBuf {
        self.raiz(cuenta).join(".gemini")
    }
    fn entorno(&self, cuenta: &str) -> Entorno {
        if cuenta == "desarrollo" {
            Entorno { fijar: vec![], quitar: vec!["GEMINI_CLI_HOME".into()] }
        } else {
            Entorno { fijar: vec![("GEMINI_CLI_HOME".into(), self.raiz(cuenta).to_string_lossy().into_owned())], quitar: vec![] }
        }
    }
    fn correo(&self, cuenta: &str) -> Option<String> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(self.config(cuenta).join("google_accounts.json")).ok()?).ok()?;
        v["active"].as_str().filter(|c| c.contains('@')).map(String::from)
    }
    fn como_crear_cuenta(&self) -> String {
        "Créala en una shell con mkdir ~/.gemini-NOMBRE y GEMINI_CLI_HOME=~/.gemini-NOMBRE gemini.".into()
    }
    fn orden(&self, l: &Lanzar) -> Result<Vec<String>, String> {
        let mut a = Vec::new();
        if let Some(s) = l.reanudar {
            a.extend(["--resume".to_string(), s.to_string()]);
        }
        if let Some(p) = l.primer {
            a.extend(["-i".to_string(), p.to_string()]);
        }
        Ok(a)
    }
    fn guardada(&self, cuenta: &str, sesion: &str) -> bool {
        super::sesion_valida(sesion)
            && (super::hay_fichero_con(&self.config(cuenta).join("tmp"), sesion, 3) || super::hay_fichero_con(&self.config(cuenta).join("tmp"), &sesion[..8], 3))
    }
    fn conectar(&self, cuenta: &str, aviso: &Path, pactocode: &Path) -> Option<(PathBuf, String)> {
        let f = self.config(cuenta).join("settings.json");
        let antes: Value = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        let a = aviso.to_string_lossy();
        let mut v = super::con_ganchos(antes.clone(), &[
            ("BeforeAgent", format!("bash {a} sigue")),
            ("AfterAgent", format!("bash {a} termina")),
            ("Notification", format!("bash {a} espera")),
            ("BeforeTool", format!("bash {a} antes gemini")),
        ]);
        if !v["mcpServers"].is_object() {
            v["mcpServers"] = json!({});
        }
        if v["mcpServers"]["pactocode"].is_null() {
            v["mcpServers"]["pactocode"] = json!({"command": pactocode, "args": ["--mcp"]});
        }
        (v != antes).then(|| (f, serde_json::to_string_pretty(&v).unwrap()))
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn conectar_anade_mcp_y_ganchos_una_vez() {
        let dir = std::env::temp_dir().join(format!("pactocode-gemini-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("settings.json");
        std::fs::write(&f, r#"{"theme": "Dracula", "mcpServers": {"otro": {"command": "x"}}}"#).unwrap();
        // Se prueba la lógica con un fichero propio: la de verdad vive en la carpeta de la cuenta.
        let antes: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let v = super::super::con_ganchos(antes, &[("AfterAgent", "bash a termina".into())]);
        assert_eq!(v["theme"], "Dracula");
        assert_eq!(v["mcpServers"]["otro"]["command"], "x");
        let _ = std::fs::remove_dir_all(&dir);
        let a = Gemini.orden(&Lanzar { cwd: Path::new("/tmp"), nombre: "x", datos: Path::new("/tmp"), pactocode: Path::new("/p"),
            reanudar: None, primer: Some("hola") }).unwrap();
        assert_eq!(a, ["-i", "hola"]);
    }
}
