//! Codex CLI (OpenAI). Comprobado en su documentación el 2026-12-18 (learn.chatgpt.com/codex): `codex [PROMPT]`
//! arranca con un primer mensaje; `codex resume ID` reanuda; `CODEX_HOME` mueve configuración, credenciales y
//! sesiones (aquí, una cuenta por carpeta: `~/.codex` y `~/.codex-NOMBRE`); `-c clave=valor` (TOML) añade el MCP de
//! PactoCode sin tocar su configuración; sus ganchos (`$CODEX_HOME/hooks.json`: UserPromptSubmit, Stop,
//! PermissionRequest…) reciben JSON con `session_id` por la entrada, como los de Claude Code.
//!
//! No documentado, y por eso con cuidado: dónde guarda cada conversación (se busca un fichero con su id bajo
//! `sessions/`; si no aparece, la consola se reabre sin reanudar), el correo de la cuenta (`auth.json`, `id_token`) y
//! si un proceso trabaja o espera (se deduce de sus avisos). No da porcentajes de cuota: "sin datos".

use super::{casa, Agente, Capacidades, Entorno, Lanzar};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct Codex;

impl Agente for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    fn nombre(&self) -> &'static str {
        "Codex CLI"
    }
    fn empresa(&self) -> &'static str {
        "OpenAI"
    }
    fn programa(&self) -> Option<PathBuf> {
        super::buscar("codex")
    }
    fn puede(&self) -> Capacidades {
        Capacidades { reanudar: true, primer_mensaje: true, nombre_sesion: false, estado: false, avisos: true, uso: false, mcp_por_orden: true }
    }
    fn cuentas(&self) -> Vec<String> {
        super::cuentas_por_prefijo(".codex-")
    }
    fn config(&self, cuenta: &str) -> PathBuf {
        if cuenta == "desarrollo" { casa().join(".codex") } else { casa().join(format!(".codex-{cuenta}")) }
    }
    fn entorno(&self, cuenta: &str) -> Entorno {
        if cuenta == "desarrollo" {
            Entorno { fijar: vec![], quitar: vec!["CODEX_HOME".into()] }
        } else {
            Entorno { fijar: vec![("CODEX_HOME".into(), self.config(cuenta).to_string_lossy().into_owned())], quitar: vec![] }
        }
    }
    fn correo(&self, cuenta: &str) -> Option<String> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(self.config(cuenta).join("auth.json")).ok()?).ok()?;
        super::jwt(v["tokens"]["id_token"].as_str()?)?["email"].as_str().map(String::from)
    }
    fn como_crear_cuenta(&self) -> String {
        "Créala en una shell con mkdir ~/.codex-NOMBRE y CODEX_HOME=~/.codex-NOMBRE codex login.".into()
    }
    fn orden(&self, l: &Lanzar) -> Result<Vec<String>, String> {
        let mut a = vec![
            "-c".to_string(), format!("mcp_servers.pactocode.command={}", super::toml_cadena(&l.pactocode.to_string_lossy())),
            "-c".to_string(), "mcp_servers.pactocode.args=[\"--mcp\"]".to_string(),
        ];
        if let Some(s) = l.reanudar {
            a.extend(["resume".to_string(), s.to_string()]);
        }
        if let Some(p) = l.primer {
            a.push(p.to_string());
        }
        Ok(a)
    }
    fn guardada(&self, cuenta: &str, sesion: &str) -> bool {
        super::sesion_valida(sesion) && super::hay_fichero_con(&self.config(cuenta).join("sessions"), sesion, 4)
    }
    fn conectar(&self, cuenta: &str, aviso: &Path, _pactocode: &Path) -> Option<(PathBuf, String)> {
        let f = self.config(cuenta).join("hooks.json");
        let antes: Value = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        let a = aviso.to_string_lossy();
        let v = super::con_ganchos(antes.clone(), &[
            ("UserPromptSubmit", format!("bash {a} sigue")),
            ("Stop", format!("bash {a} termina")),
            ("PermissionRequest", format!("bash {a} espera")),
            ("PermissionRequest", format!("bash {a} permiso codex")),
            ("PreToolUse", format!("bash {a} antes codex")),
        ]);
        (v != antes).then(|| (f, serde_json::to_string_pretty(&v).unwrap()))
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn orden_con_mcp_reanudar_y_primer_mensaje() {
        let l = Lanzar { cwd: Path::new("/tmp"), nombre: "x", datos: Path::new("/tmp"), pactocode: Path::new("/opt/pacto code/pactocode"),
            reanudar: Some("1c8b06de-2097-4c66-b3d8-af9334826731"), primer: Some("hola") };
        let a = Codex.orden(&l).unwrap();
        assert_eq!(a[1], "mcp_servers.pactocode.command=\"/opt/pacto code/pactocode\"");
        assert_eq!(&a[4..], ["resume", "1c8b06de-2097-4c66-b3d8-af9334826731", "hola"]);
    }
}
