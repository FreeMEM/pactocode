//! Claude Code (Anthropic). Cuentas: `~/.claude` ("desarrollo") y `~/.claude-NOMBRE` con `CLAUDE_CONFIG_DIR`. Cada
//! proceso deja `sessions/<pid>.json` en la carpeta de su cuenta (sesión, nombre y si trabaja o espera); sus
//! conversaciones, en `projects/*/<sesión>.jsonl`. Los avisos, de sus ganchos (`pactocode-aviso.sh`); el uso, de su
//! barra de estado (`agentes::uso_cuentas`).

use super::{casa, Agente, Capacidades, Entorno, Lanzar, SesionViva};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct Claude;

impl Agente for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn nombre(&self) -> &'static str {
        "Claude Code"
    }
    fn empresa(&self) -> &'static str {
        "Anthropic"
    }
    fn programa(&self) -> Option<PathBuf> {
        super::buscar("claude")
    }
    fn puede(&self) -> Capacidades {
        Capacidades { reanudar: true, primer_mensaje: true, nombre_sesion: true, estado: true, avisos: true, uso: true, mcp_por_orden: true }
    }
    fn cuentas(&self) -> Vec<String> {
        super::cuentas_por_prefijo(".claude-")
    }
    fn config(&self, cuenta: &str) -> PathBuf {
        if cuenta == "desarrollo" { casa().join(".claude") } else { casa().join(format!(".claude-{cuenta}")) }
    }
    fn entorno(&self, cuenta: &str) -> Entorno {
        if cuenta == "desarrollo" {
            Entorno { fijar: vec![], quitar: vec!["CLAUDE_CONFIG_DIR".into()] }
        } else {
            Entorno { fijar: vec![("CLAUDE_CONFIG_DIR".into(), self.config(cuenta).to_string_lossy().into_owned())], quitar: vec![] }
        }
    }
    fn correo(&self, cuenta: &str) -> Option<String> {
        crate::agentes::correo_de(cuenta)
    }
    fn como_crear_cuenta(&self) -> String {
        "Créala en una shell con CLAUDE_CONFIG_DIR=~/.claude-NOMBRE claude y /login.".into()
    }
    fn orden(&self, l: &Lanzar) -> Result<Vec<String>, String> {
        let mut a = vec!["-n".to_string(), l.nombre.to_string()];
        // Conectada a PactoCode. En la carpeta de Pacto ya lo está por su .mcp.json; fuera, con un fichero aparte.
        if !std::fs::read_to_string(l.cwd.join(".mcp.json")).unwrap_or_default().contains("pactocode") {
            let f = l.datos.join("mcp-pactocode.json");
            let conf = json!({"mcpServers": {"pactocode": {"command": l.pactocode, "args": ["--mcp"]}}});
            std::fs::write(&f, serde_json::to_vec_pretty(&conf).unwrap()).map_err(|x| x.to_string())?;
            a.extend(["--mcp-config".into(), f.to_string_lossy().into_owned()]);
        }
        a.extend(l.opciones.iter().cloned());
        if let Some(s) = l.reanudar {
            a.extend(["--resume".to_string(), s.to_string()]);
        }
        // El primer mensaje va al final, como argumento: Claude Code arranca con él ya escrito y enviado. Detrás de
        // `--`, porque --mcp-config admite varios ficheros y se lo tragaría como uno más.
        if let Some(p) = l.primer {
            a.extend(["--".to_string(), p.to_string()]);
        }
        Ok(a)
    }
    fn opciones(&self, args: &[String]) -> Vec<String> {
        let mut v = Vec::new();
        let mut i = args.iter().take_while(|a| *a != "--").peekable();
        while let Some(a) = i.next() {
            match a.as_str() {
                "--dangerously-skip-permissions" | "--allow-dangerously-skip-permissions" => v.push(a.clone()),
                "--permission-mode" | "--model" | "--effort" => {
                    if let Some(x) = i.next_if(|x| !x.starts_with('-')) {
                        v.extend([a.clone(), x.clone()]);
                    }
                }
                _ if ["--permission-mode=", "--model=", "--effort="].iter().any(|p| a.starts_with(p)) => v.push(a.clone()),
                _ => {}
            }
        }
        v
    }
    fn sesion(&self, pid: u32, cuenta: &str) -> Option<SesionViva> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(self.config(cuenta).join(format!("sessions/{pid}.json"))).ok()?).ok()?;
        let estado = match v["status"].as_str().unwrap_or("") { "busy" => "trabajando", "idle" => "esperando", "shell" => "en la terminal", e => e };
        Some(SesionViva { id: v["sessionId"].as_str().unwrap_or("").into(), estado: estado.into(), nombre: v["name"].as_str().unwrap_or("").into() })
    }
    fn conectar(&self, cuenta: &str, aviso: &Path, _pactocode: &Path) -> Option<(PathBuf, String)> {
        let f = self.config(cuenta).join("settings.json");
        let antes: Value = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        let a = aviso.to_string_lossy();
        let v = super::con_ganchos(antes.clone(), &[
            ("Notification", format!("bash {a} espera")),
            ("Stop", format!("bash {a} termina")),
            ("UserPromptSubmit", format!("bash {a} sigue")),
        ]);
        (v != antes).then(|| (f, serde_json::to_string_pretty(&v).unwrap()))
    }
    fn guardada(&self, cuenta: &str, sesion: &str) -> bool {
        // projects/<carpeta>/<sesión>.jsonl: una sesión sin mensajes no deja fichero.
        super::sesion_valida(sesion)
            && std::fs::read_dir(self.config(cuenta).join("projects")).into_iter().flatten().flatten().any(|d| d.path().join(format!("{sesion}.jsonl")).is_file())
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn repite_permisos_y_modelo_y_nada_mas() {
        let o = |s: &str| Claude.opciones(&s.split(' ').map(String::from).collect::<Vec<_>>()).join(" ");
        assert_eq!(o("claude --model opus --dangerously-skip-permissions -n jefe-dash /jefe dash"), "--model opus --dangerously-skip-permissions");
        assert_eq!(o("claude --permission-mode=plan --resume 1c8b06de-2097-4c66-b3d8-af9334826731 --mcp-config x.json"), "--permission-mode=plan");
        // Detrás de `--` va el primer mensaje, diga lo que diga; y una opción sin su valor no se repite.
        assert_eq!(o("claude -n x -- --dangerously-skip-permissions"), "");
        assert_eq!(o("claude --model --dangerously-skip-permissions"), "--dangerously-skip-permissions");
    }
}
