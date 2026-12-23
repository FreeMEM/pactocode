//! La lista blanca del modo desatendido. Las consolas de PactoCode llevan un gancho de permisos
//! (`pactocode-aviso.sh permiso|antes AGENTE`, puesto con "Conectar…") que pregunta aquí antes de pedir permiso a la
//! persona. Con el modo apagado no se decide nada: el agente pregunta como siempre. Encendido:
//!
//! - **Se permite** editar ficheros del repositorio de la consola, leerlos, pasar las pruebas y compilar, mirar git y
//!   hacer commit en una rama que no sea la principal, y las herramientas de PactoCode.
//! - **Se niega**, con un mensaje para que el agente siga con otra cosa: subir a la rama principal o a la fuerza,
//!   fusionar, borrar (salvo en la carpeta temporal de Claude Code), desplegar, tocar otra máquina, reiniciar servicios, privilegios y saltarse los ganchos de git
//!   (también el horario). Queda en "Esto espera tu sí", en Inicio, para aprobarlo al volver.
//! - **Lo demás se queda parado** esperando a la persona, como siempre, y sale en el resumen al volver. También cambiar
//!   la configuración de los agentes (`.claude/`, `.codex/`, `.gemini/`, `.mcp.json`), con la que podrían darse más
//!   permisos o quitarse estos ganchos.
//!
//! Una sesión de Claude Code en modo auto ya decide sola qué se puede hacer: ahí no se niega nada antes de tiempo, igual
//! que con la persona delante. Solo si el modo auto acaba pidiendo permiso se mira la lista, para no dejarla parada.
//!
//! Protege de errores, no de un agente que quiera saltársela: las pruebas que se permiten (`cargo test`, `npm run test`,
//! `make test`…) ejecutan código del repositorio, y el agente puede cambiarlo. Para eso haría falta una caja aislada.
//!
//! Diseño en UX.md ("Modo desatendido"). Claude Code y Codex CLI: `PreToolUse` (solo para negar) y `PermissionRequest`
//! (permitir o negar). Gemini CLI: `BeforeTool`, solo para negar (su documentación no dice que un "allow" quite la
//! pregunta).

use crate::servidor::Estado;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum Decision {
    Permitir,
    Negar(String),
    Parar,
}

/// Dónde trabaja la consola.
pub struct Sitio {
    /// La raíz del repositorio (o de la carpeta de la tarea).
    pub raiz: PathBuf,
    /// La carpeta actual del agente, dentro de la raíz.
    pub cwd: PathBuf,
    /// La rama actual.
    pub rama: String,
    /// Las ramas principales: main, master y la que diga origin.
    pub principales: Vec<String>,
}

impl Sitio {
    fn en_principal(&self) -> bool {
        self.principales.iter().any(|p| p == &self.rama)
    }
}

const NEGAR_FINAL: &str = "En modo desatendido no se hace: queda para cuando vuelva la persona. No pares por esto: sigue con todo lo demás del encargo y, al acabar, di qué ha quedado pendiente.";

/// La decisión para una herramienta del agente con su entrada.
pub fn decidir(herramienta: &str, entrada: &Value, s: &Sitio) -> Decision {
    let h = herramienta;
    if h.starts_with("mcp__pactocode__") || h.starts_with("pactocode__") || h.starts_with("pactocode.") {
        return Decision::Permitir;
    }
    match h {
        "Bash" | "run_shell_command" | "shell" | "exec_command" | "local_shell" => {
            let Some(c) = orden_de(&entrada["command"]) else { return Decision::Parar };
            shell(&c, s)
        }
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "write_file" | "replace" => {
            let f = ["file_path", "notebook_path", "absolute_path", "path"].iter().find_map(|k| entrada[*k].as_str());
            match f {
                Some(f) if escribible(f, s) => Decision::Permitir,
                _ => Decision::Parar,
            }
        }
        "apply_patch" => {
            let texto = orden_de(&entrada["command"]).or_else(|| entrada["patch"].as_str().map(String::from)).or_else(|| entrada["input"].as_str().map(String::from));
            texto.map(|t| parche(&t, s)).unwrap_or(Decision::Parar)
        }
        "Read" | "Glob" | "Grep" | "LS" | "read_file" | "read_many_files" | "glob" | "search_file_content" | "list_directory" => {
            let f = ["file_path", "path", "absolute_path", "dir_path"].iter().find_map(|k| entrada[*k].as_str());
            match f {
                None => Decision::Permitir,
                Some(f) if dentro(f, s) => Decision::Permitir,
                _ => Decision::Parar,
            }
        }
        _ => Decision::Parar,
    }
}

/// La orden como texto. Codex la da a veces como lista (`["bash", "-lc", "cargo test"]`).
fn orden_de(v: &Value) -> Option<String> {
    if let Some(t) = v.as_str() {
        return Some(t.to_string());
    }
    let l: Vec<&str> = v.as_array()?.iter().map(|x| x.as_str()).collect::<Option<_>>()?;
    match l.as_slice() {
        [sh, c, orden] if ["bash", "sh", "zsh"].contains(&nombre_base(sh)) && (*c == "-c" || *c == "-lc") => Some(orden.to_string()),
        [] => None,
        _ => Some(l.join(" ")),
    }
}

fn nombre_base(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// ¿Está esa ruta dentro del repositorio, y fuera de su `.git`? Relativa, desde la carpeta del agente.
fn dentro(ruta: &str, s: &Sitio) -> bool {
    if ruta.starts_with('~') {
        return false;
    }
    let p = if Path::new(ruta).is_absolute() { PathBuf::from(ruta) } else { s.cwd.join(ruta) };
    let mut limpia = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                if !limpia.pop() {
                    return false;
                }
            }
            Component::CurDir => {}
            otro => limpia.push(otro),
        }
    }
    // Un enlace dentro del repositorio que apunta fuera cuenta como fuera: se mira lo que existe de la ruta.
    let real = limpia.ancestors().find_map(|a| a.canonicalize().ok().map(|r| r.join(limpia.strip_prefix(a).unwrap_or(Path::new(""))))).unwrap_or(limpia);
    real.starts_with(&s.raiz) && !real.starts_with(s.raiz.join(".git"))
}

/// Ficheros de configuración de los agentes, dentro de cualquier carpeta del repositorio. Con ellos un agente podría
/// darse más permisos o quitarse los ganchos de esta lista blanca, así que cambiarlos espera a la persona.
const CONFIG_AGENTES: &[&str] = &[".claude", ".codex", ".gemini", ".mcp.json"];

/// ¿Se puede escribir ahí sin preguntar? Dentro del repositorio y fuera de la configuración de los agentes.
fn escribible(ruta: &str, s: &Sitio) -> bool {
    dentro(ruta, s) && !Path::new(ruta).components().any(|c| matches!(c, Component::Normal(n) if CONFIG_AGENTES.iter().any(|x| n == *x)))
}

/// Un parche de Codex (`*** Update File: ruta`…): se permite si todo lo que toca está en el repositorio; borrar
/// ficheros, no.
fn parche(t: &str, s: &Sitio) -> Decision {
    let mut rutas = vec![];
    for l in t.lines() {
        if l.starts_with("*** Delete File:") {
            return Decision::Negar(format!("Borrar ficheros. {NEGAR_FINAL}"));
        }
        if let Some(r) = ["*** Add File:", "*** Update File:", "*** Move to:"].iter().find_map(|p| l.strip_prefix(p)) {
            rutas.push(r.trim().to_string());
        }
    }
    if !rutas.is_empty() && rutas.iter().all(|r| escribible(r, s)) { Decision::Permitir } else { Decision::Parar }
}

/// Partes de una orden de shell separadas por `;`, `&&`, `||`, `|`, `&` o saltos de línea, respetando comillas. Cada
/// parte, en palabras sin comillas. None si hay algo que no se sabe leer (comillas sin cerrar).
fn partes(c: &str) -> Option<Vec<Vec<String>>> {
    let mut todas = vec![];
    let mut parte: Vec<String> = vec![];
    let mut palabra = String::new();
    let mut hay = false;
    let mut q: Option<char> = None;
    let mut it = c.chars().peekable();
    let cerrar = |palabra: &mut String, hay: &mut bool, parte: &mut Vec<String>| {
        if *hay {
            parte.push(std::mem::take(palabra));
            *hay = false;
        }
    };
    while let Some(ch) = it.next() {
        match q {
            Some(x) if ch == x => q = None,
            Some('"') if ch == '\\' => {
                if let Some(n) = it.next() {
                    palabra.push(n);
                }
            }
            Some(_) => palabra.push(ch),
            None => match ch {
                '\'' | '"' => {
                    q = Some(ch);
                    hay = true;
                }
                '\\' => {
                    if let Some(n) = it.next() {
                        if n != '\n' {
                            palabra.push(n);
                            hay = true;
                        }
                    }
                }
                ' ' | '\t' => cerrar(&mut palabra, &mut hay, &mut parte),
                ';' | '&' | '|' | '\n' => {
                    // `2>&1` y `&>`: no separan.
                    if ch == '&' && (palabra.ends_with('>') || it.peek() == Some(&'>')) {
                        palabra.push(ch);
                        hay = true;
                        continue;
                    }
                    cerrar(&mut palabra, &mut hay, &mut parte);
                    if !parte.is_empty() {
                        todas.push(std::mem::take(&mut parte));
                    }
                }
                _ => {
                    palabra.push(ch);
                    hay = true;
                }
            },
        }
    }
    if q.is_some() {
        return None;
    }
    cerrar(&mut palabra, &mut hay, &mut parte);
    if !parte.is_empty() {
        todas.push(parte);
    }
    Some(todas)
}

/// Variables que se pueden poner delante de una orden permitida.
const VARIABLES: &[&str] = &["RUST_BACKTRACE", "RUST_LOG", "CI", "NO_COLOR", "CARGO_TERM_COLOR", "PYTHONDONTWRITEBYTECODE", "TZ", "LANG", "LC_ALL", "NODE_ENV"];

/// La orden sin lo de delante que no cambia qué se ejecuta (`env`, `timeout 60`, `nohup`…). Devuelve también si había
/// variables que no son de la lista.
fn sin_prefijos(p: &[String]) -> (&[String], bool) {
    let mut i = 0;
    let mut rara = false;
    while i < p.len() {
        let w = p[i].as_str();
        if let Some((k, _)) = w.split_once('=').filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            rara |= !VARIABLES.contains(&k);
            i += 1;
        } else if ["env", "command", "nohup", "time", "exec", "nice"].contains(&w) {
            i += 1;
        } else if w == "timeout" {
            i += 1;
            while i < p.len() && (p[i].starts_with('-') || p[i].chars().next().is_some_and(|c| c.is_ascii_digit())) {
                i += 1;
            }
        } else {
            break;
        }
    }
    (&p[i..], rara)
}

/// El subcomando de git, saltando `-C carpeta` y `-c clave=valor`.
fn git_sub(a: &[String]) -> (&str, &[String]) {
    let mut i = 0;
    while i < a.len() {
        match a[i].as_str() {
            "-C" | "-c" | "--git-dir" | "--work-tree" => i += 2,
            w if w.starts_with('-') => i += 1,
            w => return (w, &a[i + 1..]),
        }
    }
    ("", &[])
}

fn tiene(a: &[String], op: &[&str]) -> bool {
    a.iter().any(|w| op.contains(&w.as_str()))
}

/// ¿Borra solo dentro de una carpeta temporal de Claude Code (`/tmp/claude-<usuario>/…/scratchpad/`)? Las rutas, enteras y
/// sin `..`; comodines, solo en el último nombre. Un enlace que saque de ahí no cuenta como dentro.
fn borra_temporales(a: &[String]) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(yo) = std::fs::metadata("/proc/self").map(|m| m.uid()) else { return false };
    let base = PathBuf::from(format!("/tmp/claude-{yo}"));
    // De otra persona, o un enlace a otro sitio: no es la de Claude Code.
    if !std::fs::symlink_metadata(&base).is_ok_and(|m| m.is_dir() && m.uid() == yo) {
        return false;
    }
    let es_temporal = |w: &str| {
        let recta = w.trim_end_matches('/');
        let p = Path::new(recta);
        let (Some(madre), Some(nombre)) = (p.parent(), p.file_name().and_then(|n| n.to_str())) else { return false };
        let raro = |t: &str| t.contains(|c: char| "$`~{}[]()<>\\".contains(c));
        if !p.is_absolute() || raro(w) || w.split('/').any(|c| c == "..") || madre.to_string_lossy().contains(['*', '?']) {
            return false;
        }
        // `enlace/` borraría lo que hay al otro lado; y `*/`, igual.
        if recta != w && (nombre.contains(['*', '?']) || std::fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink())) {
            return false;
        }
        madre.canonicalize().is_ok_and(|r| r.strip_prefix(&base).is_ok_and(|r| r.components().any(|c| c.as_os_str() == "scratchpad")))
    };
    let (ops, rutas): (Vec<&String>, Vec<&String>) = a.iter().filter(|w| *w != "2>/dev/null").partition(|w| w.starts_with('-'));
    let op_vale = |w: &String| ["--recursive", "--force", "--verbose"].contains(&w.as_str()) || (w.len() > 1 && w[1..].chars().all(|c| "rRfvd".contains(c)));
    ops.into_iter().all(op_vale) && !rutas.is_empty() && rutas.into_iter().all(|w| es_temporal(w))
}

/// La orden con las variables que se ponen al principio (`S=/tmp/…; rm "$S/x"`) cambiadas por su valor, para saber a qué
/// ruta llevan. Solo las que valen una ruta literal, se ponen antes que nada y no se vuelven a nombrar sin `$`.
fn con_variables(c: &str) -> String {
    let nombre = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
    let mut resto = c.trim_start();
    let mut vars: Vec<(String, String)> = vec![];
    loop {
        let t = resto.strip_prefix("export ").unwrap_or(resto).trim_start();
        let n: String = t.chars().take_while(|ch| nombre(*ch)).collect();
        let Some(v) = t[n.len()..].strip_prefix('=').filter(|_| !n.is_empty()) else { break };
        let valor: String = v.chars().take_while(|ch| nombre(*ch) || "/.-".contains(*ch)).collect();
        let sigue = v[valor.len()..].trim_start_matches([' ', '\t']);
        // Detrás ha de acabar la orden: `S=x orden` no la deja puesta, y `S=x | …` la pone en otra shell.
        let Some(sigue) = sigue.strip_prefix("&&").or_else(|| sigue.strip_prefix(';')).or_else(|| sigue.strip_prefix('\n')) else { break };
        if valor.starts_with('/') {
            vars.push((n, valor));
        }
        resto = sigue.trim_start();
    }
    let mut c = c.to_string();
    for (n, valor) in vars {
        let suelta = |i: usize| {
            let antes = c[..i].chars().next_back();
            let despues = c[i + n.len()..].chars().next();
            !antes.is_some_and(|x| nombre(x) || x == '$') && !c[..i].ends_with("${") && !despues.is_some_and(nombre)
        };
        if c.match_indices(&n).filter(|(i, _)| suelta(*i)).count() != 1 {
            continue;
        }
        let mut s = c.replace(&format!("${{{n}}}"), &valor);
        let con = format!("${n}");
        let mut desde = 0;
        while let Some(i) = s[desde..].find(&con).map(|i| i + desde) {
            if s[i + con.len()..].chars().next().is_some_and(nombre) {
                desde = i + con.len();
            } else {
                s.replace_range(i..i + con.len(), &valor);
                desde = i + valor.len();
            }
        }
        c = s;
    }
    c
}

/// Lo que nunca se hace en desatendido, en una parte de la orden. Devuelve qué es.
fn nunca(p: &[String], s: &Sitio) -> Option<&'static str> {
    // `do rm …`, `then git push …`: lo que va dentro de un bucle o de un if también cuenta.
    let p = &p[p.iter().take_while(|w| ["do", "then", "else", "elif", "if", "while", "until", "!"].contains(&w.as_str())).count()..];
    let (p, _) = sin_prefijos(p);
    let (cmd, a) = p.split_first()?;
    let cmd = nombre_base(cmd);
    match cmd {
        "sudo" | "su" | "doas" | "pkexec" => Some("Usar privilegios de administrador"),
        "rm" | "rmdir" if borra_temporales(a) => None,
        "rm" | "rmdir" | "shred" | "unlink" | "truncate" | "dd" | "srm" => Some("Borrar ficheros"),
        c if c.starts_with("mkfs") => Some("Borrar ficheros"),
        "find" if tiene(a, &["-delete"]) || a.windows(2).any(|w| w[0].starts_with("-exec") && ["rm", "shred"].contains(&nombre_base(&w[1]))) => Some("Borrar ficheros"),
        "xargs" => a.iter().find(|w| !w.starts_with('-')).and_then(|w| ["rm", "shred", "rmdir"].contains(&nombre_base(w)).then_some("Borrar ficheros")),
        "git" => {
            let (sub, r) = git_sub(a);
            match sub {
                "push" => {
                    let fuerza = r.iter().any(|w| w == "-f" || w.starts_with("--force") || w == "--delete" || w == "-d" || w == "--mirror" || w == "--prune" || w == "--tags" || w == "--follow-tags");
                    let refs: Vec<&String> = r.iter().filter(|w| !w.starts_with('-')).collect();
                    let raro = refs.iter().skip(1).any(|w| w.starts_with(':') || w.starts_with('+'));
                    let destino = |w: &str| w.rsplit(':').next().unwrap_or(w).trim_start_matches("refs/heads/").to_string();
                    let a_principal = refs.iter().skip(1).any(|w| s.principales.contains(&destino(w))) || (refs.len() <= 1 && s.en_principal());
                    if tiene(r, &["--no-verify"]) {
                        Some("Saltarse los ganchos de git")
                    } else if fuerza || raro {
                        Some("Subir a la fuerza, borrar ramas o subir etiquetas")
                    } else if a_principal {
                        Some("Subir a la rama principal")
                    } else {
                        None
                    }
                }
                "commit" if tiene(r, &["--no-verify", "-n"]) => Some("Saltarse los ganchos de git"),
                "merge" if s.en_principal() => Some("Fusionar en la rama principal"),
                "reset" if tiene(r, &["--hard", "--merge", "--keep"]) => Some("Borrar cambios (git reset)"),
                "clean" => Some("Borrar ficheros (git clean)"),
                "branch" if tiene(r, &["-d", "-D", "--delete", "-m", "-M", "--move", "-f", "--force"]) => Some("Borrar o mover ramas"),
                "stash" if r.first().is_some_and(|w| w == "drop" || w == "clear") => Some("Borrar cambios guardados (git stash)"),
                "checkout" if tiene(r, &["--", ".", "-f", "--force"]) => Some("Descartar cambios"),
                "restore" if !tiene(r, &["--staged", "-S"]) || tiene(r, &["--worktree", "-W"]) => Some("Descartar cambios"),
                "tag" => Some("Crear o borrar etiquetas (lanzan versiones)"),
                "filter-branch" | "filter-repo" | "replace" | "update-ref" => Some("Reescribir la historia"),
                "reflog" if tiene(r, &["expire", "delete"]) => Some("Reescribir la historia"),
                "rebase" if s.en_principal() => Some("Reescribir la rama principal"),
                _ => None,
            }
        }
        "gh" => {
            let w: Vec<&str> = a.iter().map(String::as_str).filter(|w| !w.starts_with('-')).collect();
            match w.as_slice() {
                ["pr", "merge", ..] => Some("Fusionar un PR"),
                ["pr", "close", ..] | ["issue", "delete", ..] => Some("Cerrar o borrar en GitHub"),
                ["repo", "delete" | "archive" | "rename" | "edit", ..] => Some("Cambiar o borrar un repositorio"),
                // Mirar o bajar una versión no publica nada.
                ["release", "list" | "ls" | "view" | "download" | "verify" | "verify-asset", ..] => None,
                ["release", ..] => Some("Publicar versiones"),
                ["workflow", "run" | "enable" | "disable", ..] | ["run", "rerun" | "cancel" | "delete", ..] => Some("Lanzar o parar despliegues"),
                ["secret" | "variable", ..] => Some("Cambiar secretos o variables"),
                ["api", ..] if a.windows(2).any(|x| (x[0] == "-X" || x[0] == "--method") && x[1].eq_ignore_ascii_case("DELETE")) => Some("Borrar en GitHub"),
                _ => None,
            }
        }
        "ssh" | "scp" | "sftp" | "mosh" | "kubectl" | "helm" | "ansible" | "ansible-playbook" | "fly" | "flyctl" | "vercel" | "netlify" | "heroku" => Some("Desplegar o tocar otra máquina"),
        "rsync" if a.iter().any(|w| !w.starts_with('-') && w.contains(':')) => Some("Desplegar o tocar otra máquina"),
        "terraform" | "tofu" | "pulumi" if a.iter().any(|w| ["apply", "destroy", "up", "import"].contains(&w.as_str())) => Some("Desplegar"),
        "docker" | "podman" if a.iter().any(|w| ["push", "login"].contains(&w.as_str())) => Some("Publicar imágenes"),
        "firebase" | "wrangler" if a.iter().any(|w| w == "deploy" || w == "publish") => Some("Desplegar"),
        "npm" | "pnpm" | "yarn" | "cargo" | "twine" if a.first().is_some_and(|w| w == "publish") => Some("Publicar paquetes"),
        "systemctl" | "service" | "reboot" | "shutdown" | "poweroff" | "halt" | "pkill" | "killall" | "loginctl" => Some("Reiniciar o parar servicios"),
        _ => None,
    }
}

/// Lo que se permite sin preguntar, en una parte de la orden.
fn permitido(p: &[String], s: &Sitio) -> bool {
    let (p, rara) = sin_prefijos(p);
    if rara {
        return false;
    }
    let Some((cmd, a)) = p.split_first() else { return false };
    // Las redirecciones: solo a /dev/null o 2>&1.
    let mut args: Vec<&String> = vec![];
    let mut i = 0;
    while i < a.len() {
        let w = a[i].as_str();
        if w.contains('<') {
            return false;
        }
        if let Some(pos) = w.find('>') {
            let resto = &w[pos + 1..];
            let resto = resto.trim_start_matches('>').trim_start_matches('&');
            let resto = if resto.is_empty() && !w.ends_with('&') && !w.ends_with("&1") && !w.ends_with("&2") {
                i += 1;
                a.get(i).map(String::as_str).unwrap_or("")
            } else {
                resto
            };
            if !(resto == "/dev/null" || resto == "1" || resto == "2" || w.ends_with(">&1") || w.ends_with(">&2")) {
                return false;
            }
            i += 1;
            continue;
        }
        args.push(&a[i]);
        i += 1;
    }
    let a: Vec<&str> = args.iter().map(|w| w.as_str()).collect();
    // Variables ($HOME/.ssh…) y comodines de la casa: no se sabe a qué ruta llevan.
    if a.iter().any(|w| w.contains('$')) {
        return false;
    }
    // Cada palabra que no es una opción se mira como ruta: una que no existe (un patrón de grep) cuenta como dentro, y un
    // enlace del repositorio que apunta fuera, como fuera.
    let en_repo = |w: &&str| w.starts_with('-') || dentro(w, s);
    let primero = a.first().copied().unwrap_or("");
    let guion = |w: &str| w.starts_with('-');
    let script = |w: &str| {
        let b = nombre_base(w).to_lowercase();
        (b.contains("probar") || b.contains("test") || b.contains("prueba")) && dentro(w, s)
    };
    match nombre_base(cmd) {
        "rm" | "rmdir" => borra_temporales(&a.iter().map(|w| w.to_string()).collect::<Vec<_>>()),
        "cd" => a.len() == 1 && dentro(a[0], s),
        "ls" | "cat" | "head" | "tail" | "wc" | "grep" | "rg" | "sort" | "uniq" | "diff" | "echo" | "printf" | "pwd" | "true" | "false" | "test" | "[" | "which" | "file" | "stat" | "du" | "tree" | "jq" | "cut" | "tr" | "basename" | "dirname" | "realpath" | "date" | "nl" | "column" | "comm" | "cmp" | "md5sum" | "sha256sum" => a.iter().all(en_repo),
        "sed" => !a.iter().any(|w| w.starts_with("-i") || w.starts_with("--in-place")) && a.first() == Some(&"-n") && a.iter().all(en_repo),
        "find" => !a.iter().any(|w| ["-exec", "-execdir", "-ok", "-okdir", "-delete", "-fprint", "-fprintf", "-fls"].contains(w)) && a.iter().all(en_repo),
        "cargo" => ["test", "build", "check", "clippy", "nextest", "bench", "doc", "tree", "metadata"].contains(&primero) || (primero == "fmt"),
        "npm" | "pnpm" | "yarn" | "bun" => match a.as_slice() {
            ["test", ..] | ["t", ..] => true,
            ["run", t, ..] => ["test", "build", "lint", "check", "typecheck", "format:check", "test:unit"].contains(t),
            _ => false,
        },
        "npx" => ["tsc", "vitest", "jest", "eslint"].contains(&primero),
        "pytest" | "ruff" | "mypy" => a.iter().all(en_repo),
        "python" | "python3" => match a.as_slice() {
            ["-m", m, ..] => ["pytest", "unittest", "mypy", "ruff", "compileall"].contains(m),
            [f, ..] if !guion(f) => script(f),
            _ => false,
        },
        "node" => match a.as_slice() {
            ["--test", ..] => true,
            [f, ..] if !guion(f) => script(f),
            _ => false,
        },
        "go" => ["test", "build", "vet"].contains(&primero),
        "make" => a.iter().filter(|w| !guion(w)).all(|w| ["test", "check", "lint", "build"].contains(w)) && !a.is_empty(),
        "deno" => primero == "test",
        "git" if a.iter().any(|w| ["-C", "--git-dir", "--work-tree"].contains(w) || w.starts_with("--git-dir=") || w.starts_with("--work-tree=")) => false,
        "git" => {
            let todos: Vec<String> = args.iter().map(|w| (*w).clone()).collect();
            let (sub, r) = git_sub(&todos);
            let r: Vec<&str> = r.iter().map(String::as_str).collect();
            match sub {
                "status" | "diff" | "log" | "show" | "rev-parse" | "ls-files" | "blame" | "grep" | "fetch" | "describe" | "shortlog" | "merge-base" => true,
                "branch" => r.iter().all(|w| guion(w)),
                "remote" => r.iter().all(|w| guion(w)),
                "worktree" => r.first() == Some(&"list"),
                "config" => r.first() == Some(&"--get") || r.first() == Some(&"--list") || r.first() == Some(&"-l"),
                "add" => r.iter().all(en_repo),
                "commit" => !s.en_principal(),
                "switch" => r.first() == Some(&"-c") || r.first() == Some(&"--create"),
                "checkout" => r.first() == Some(&"-b"),
                "stash" => r.is_empty() || ["push", "list", "show"].contains(&r[0]),
                _ => false,
            }
        }
        _ => false,
    }
}

/// La decisión para una orden de shell.
fn shell(c: &str, s: &Sitio) -> Decision {
    if c.contains("FREEMEM_LIBRE") {
        return Decision::Negar(format!("Saltarse el horario de git. {NEGAR_FINAL}"));
    }
    // Lo prohibido se busca también dentro de $( ), ` `, ( ) y bash -c "…": se abren y se vuelve a mirar.
    let abierto: String = con_variables(c).chars().map(|ch| if "()`{}".contains(ch) { ';' } else { ch }).collect();
    let abierto = abierto.replace("$;", ";");
    let Some(ps) = partes(&abierto) else { return Decision::Parar };
    for p in &ps {
        if let Some(q) = nunca(p, s) {
            return Decision::Negar(format!("{q}. {NEGAR_FINAL}"));
        }
        // bash -c "…", sh -c "…": la orden de dentro también.
        let (p2, _) = sin_prefijos(p);
        if let [sh, op, dentro_txt, ..] = p2 {
            if ["bash", "sh", "zsh"].contains(&nombre_base(sh)) && op.starts_with('-') && op.contains('c') {
                if let d @ Decision::Negar(_) = shell(dentro_txt, s) {
                    return d;
                }
            }
        }
    }
    if c.contains("$(") || c.contains('`') || c.contains("<(") || c.contains(">(") || c.contains('(') {
        return Decision::Parar;
    }
    let Some(ps) = partes(c) else { return Decision::Parar };
    if !ps.is_empty() && ps.iter().all(|p| permitido(p, s)) { Decision::Permitir } else { Decision::Parar }
}

/// Lo que el gancho escribe para el agente: None, que decida como siempre.
fn salida(agente: &str, evento: &str, d: &Decision) -> Option<Value> {
    match (agente, evento, d) {
        ("gemini", "antes", Decision::Negar(m)) => Some(json!({"decision": "deny", "reason": m})),
        ("gemini", _, _) => None,
        (_, "antes", Decision::Negar(m)) => Some(json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": m}})),
        (_, "permiso", Decision::Negar(m)) => Some(json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "deny", "message": m}}})),
        (_, "permiso", Decision::Permitir) => Some(json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}})),
        _ => None,
    }
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let o = nucleo::orden("git").arg("-C").arg(dir).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|t| !t.is_empty())
}

/// Lo que se dice en el resumen de una herramienta: la orden o el fichero, corto.
fn resumen(herramienta: &str, entrada: &Value) -> String {
    let t = orden_de(&entrada["command"])
        .or_else(|| ["file_path", "notebook_path", "path", "url", "query"].iter().find_map(|k| entrada[*k].as_str().map(String::from)))
        .unwrap_or_default();
    let t: String = t.lines().next().unwrap_or("").chars().take(160).collect();
    if t.is_empty() { herramienta.to_string() } else { format!("{herramienta}: {t}") }
}

/// ¿Lo decide el agente por su cuenta, sin que la lista se adelante? En `PreToolUse`, Claude Code en modo auto.
fn decide_el_agente(agente: &str, evento: &str, entrada: &Value) -> bool {
    agente == "claude" && evento == "antes" && entrada["permission_mode"] == "auto"
}

/// Lo que manda el gancho de permisos de una consola: {barra, evento: "permiso"|"antes", agente, entrada}. Devuelve lo
/// que el gancho debe escribir, o None.
pub fn responder(e: &Estado, v: &Value) -> Option<Value> {
    if !e.desatendido.activo(e) {
        return None;
    }
    let evento = v["evento"].as_str()?;
    let agente = v["agente"].as_str().unwrap_or("claude");
    if decide_el_agente(agente, evento, &v["entrada"]) {
        return None;
    }
    let id = e.consola_de_barra(v["barra"].as_str()?)?;
    let t = e.terminales.lista().as_array().and_then(|l| l.iter().find(|x| x["id"].as_u64() == Some(id)).cloned())?;
    let cwd = PathBuf::from(t["cwd"].as_str()?).canonicalize().ok()?;
    let raiz = git(&cwd, &["rev-parse", "--show-toplevel"]).map(PathBuf::from).and_then(|r| r.canonicalize().ok()).unwrap_or_else(|| cwd.clone());
    // symbolic-ref: vale también en un repositorio sin commits; sin rama (HEAD suelto), vacía.
    let rama = git(&raiz, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_default();
    let mut principales = vec!["main".to_string(), "master".to_string()];
    if let Some(o) = git(&raiz, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        principales.push(o.trim_start_matches("origin/").to_string());
    }
    let entrada = &v["entrada"];
    // La carpeta del agente, si dice una dentro del repositorio; si no, la raíz.
    let cwd_ag = entrada["cwd"].as_str().map(PathBuf::from).and_then(|c| c.canonicalize().ok()).filter(|c| c.starts_with(&raiz)).unwrap_or_else(|| raiz.clone());
    let s = Sitio { raiz, cwd: cwd_ag, rama, principales };
    let herramienta = entrada["tool_name"].as_str().unwrap_or("");
    let mut d = decidir(herramienta, &entrada["tool_input"], &s);
    if let Decision::Negar(m) = &mut d {
        let (motivo, desde) = e.desatendido.motivo(e)?;
        *m = format!("{m} {}", por_que(&motivo, &hora(desde)));
        let orden = orden_de(&entrada["tool_input"]["command"]).unwrap_or_else(|| resumen(herramienta, &entrada["tool_input"]));
        e.desatendido.esperar(e, json!({"consola": id, "sesion": entrada["session_id"], "titulo": t["titulo"], "sis": t["sis"], "que": resumen(herramienta, &entrada["tool_input"]),
            "orden": orden.chars().take(8000).collect::<String>(), "porque": m.split(". ").next().unwrap_or(""), "t": crate::servidor::ts()}));
    }
    let que = json!({"consola": id, "titulo": t["titulo"], "sis": t["sis"], "que": resumen(herramienta, &entrada["tool_input"]), "t": crate::servidor::ts(),
        "porque": match &d { Decision::Negar(m) => m.split(". ").next().unwrap_or("").to_string(), _ => String::new() }});
    match (&d, evento) {
        (Decision::Negar(_), _) => e.desatendido.anotar_permiso("negado", que),
        (Decision::Permitir, "permiso") => e.desatendido.anotar_permiso("permitido", que),
        (Decision::Parar, "permiso") => e.desatendido.anotar_permiso("parado", que),
        _ => {}
    }
    salida(agente, evento, &d)
}

/// Lo que se añade al negar, para que el agente se lo pueda contar a la persona.
fn por_que(motivo: &str, hora: &str) -> String {
    let m = match motivo {
        "bloqueo" => "se bloqueó la pantalla".to_string(),
        "inactividad" => "llevaba un rato sin tocar el ordenador".into(),
        "horario" => "es la hora de su horario".into(),
        "manual" => "lo encendió la persona".into(),
        otro => format!("lo encendió la persona desde el {otro}"),
    };
    format!("El modo está encendido desde las {hora} ({m}). Lo negado queda apuntado en PactoCode, en Inicio, \"Esto espera tu sí\". Si la persona te escribe ahora, díselo: se apaga con \"Ya estoy aquí\", encima de las consolas. No busques otra forma de hacerlo.")
}

fn hora(t: u64) -> String {
    let o = nucleo::orden("date").arg("-d").arg(format!("@{t}")).arg("+%H:%M").output();
    o.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// Las consolas abiertas cuyo agente no tiene puestos los ganchos de la lista blanca en su cuenta: en desatendido,
/// esas preguntan todo a la persona. [{agente, nombre, cuenta, consolas: [títulos]}].
pub fn sin_lista(e: &Estado) -> Value {
    let (Ok(aviso), Ok(exe)) = (crate::terminal::script_aviso(e), crate::terminal::ejecutable()) else { return json!([]) };
    let mut v: Vec<Value> = vec![];
    for t in e.terminales.lista().as_array().into_iter().flatten().filter(|t| t["viva"] == true) {
        let (Some(ag), Some(cu)) = (t["orden"].as_str().and_then(crate::agente::de), t["cuenta"].as_str()) else { continue };
        if let Some(x) = v.iter_mut().find(|x| x["agente"] == ag.id() && x["cuenta"] == cu) {
            if let Some(l) = x["consolas"].as_array_mut() {
                l.push(t["titulo"].clone());
            }
            continue;
        }
        if ag.conectar(cu, &aviso, &exe).is_some() {
            v.push(json!({"agente": ag.id(), "nombre": ag.nombre(), "cuenta": cu, "consolas": [t["titulo"]]}));
        }
    }
    json!(v)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn sitio(rama: &str) -> (tempdir::Tmp, Sitio) {
        let t = tempdir::Tmp::nuevo();
        let raiz = t.0.canonicalize().unwrap();
        std::fs::create_dir_all(raiz.join("src")).unwrap();
        let s = Sitio { cwd: raiz.clone(), raiz, rama: rama.into(), principales: vec!["main".into(), "master".into()] };
        (t, s)
    }

    mod tempdir {
        pub struct Tmp(pub std::path::PathBuf);
        impl Tmp {
            pub fn nuevo() -> Tmp {
                use std::sync::atomic::{AtomicU64, Ordering};
                static N: AtomicU64 = AtomicU64::new(0);
                let d = std::env::temp_dir().join(format!("pactocode-permisos-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
                std::fs::create_dir_all(&d).unwrap();
                Tmp(d)
            }
        }
        impl Drop for Tmp {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn bash(c: &str, s: &Sitio) -> Decision {
        decidir("Bash", &json!({"command": c}), s)
    }

    fn negado(d: Decision) -> bool {
        matches!(d, Decision::Negar(_))
    }

    #[test]
    fn mirar_o_bajar_una_version_no_es_publicarla() {
        let (_t, s) = sitio("tarea/x");
        for o in ["gh release list --repo a/b", "gh release view v1 --json assets", "gh release download v1 -p '*.zst'"] {
            assert!(!negado(bash(o, &s)), "{o}");
        }
        for o in ["gh release create v1", "gh release upload v1 a.zst", "gh release edit v1 --draft=false", "gh release delete v1", "gh release delete-asset v1 a"] {
            assert!(negado(bash(o, &s)), "{o}");
        }
    }

    #[test]
    fn pruebas_y_git_en_su_rama() {
        let (_t, s) = sitio("tarea/x");
        for c in ["cargo test", "cargo test -p pactocode-nucleo 2>&1 | tail -20", "cd src && cargo build", "git status && git diff", "git add src/a.rs && git commit -m \"Arregla; rm no\"",
            "RUST_BACKTRACE=1 cargo test", "timeout 600 cargo test", "npm run test", "python3 -m pytest -q", "node probar-desatendido.mjs", "git log --oneline -5 > /dev/null", "git switch -c otra"] {
            assert_eq!(bash(c, &s), Decision::Permitir, "{c}");
        }
    }

    #[test]
    fn lo_que_no_esta_en_la_lista_se_para() {
        let (_t, s) = sitio("tarea/x");
        for c in ["curl https://x", "cargo run", "npm install", "git push origin tarea/x", "cat /etc/passwd", "cat ../fuera", "echo hola > fichero", "ls $(pwd)",
            "FOO=1 cargo test", "node otro.mjs", "python3 -c 'print(1)'", "cat $HOME/.ssh/id_rsa", "git -C /otro commit -m x", "make install", "git merge main", "kill 123"] {
            assert_eq!(bash(c, &s), Decision::Parar, "{c}");
        }
        // Commit en la rama principal: se para, no se niega.
        let (_t2, p) = sitio("main");
        assert_eq!(bash("git commit -m x", &p), Decision::Parar);
    }

    #[test]
    fn lo_prohibido_se_niega() {
        let (_t, s) = sitio("tarea/x");
        for c in ["git push origin main", "git push origin HEAD:main", "git push -f origin tarea/x", "git push --force-with-lease", "gh pr merge 12 --merge", "rm -rf target",
            "cargo test && rm x", "for f in a b; do rm $f; done", "if true; then git push origin main; fi", "echo $(rm -rf /)", "bash -c 'git push origin main'", "sudo apt install x", "ssh pegaso uptime", "git reset --hard HEAD~1",
            "git clean -fd", "git branch -D vieja", "git commit --no-verify -m x", "FREEMEM_LIBRE=1 git commit -m x", "systemctl --user restart pactocode", "git tag v1.0.0",
            "find . -name '*.o' -delete", "gh release create v1", "kubectl apply -f x.yaml", "git push origin :vieja", "git checkout -- ."] {
            assert!(negado(bash(c, &s)), "{c}");
        }
        // En la rama principal, un push sin destino va a la principal.
        let (_t2, p) = sitio("main");
        assert!(negado(bash("git push", &p)));
        assert!(negado(bash("git merge tarea/x", &p)));
    }

    #[test]
    fn borrar_solo_en_la_carpeta_temporal() {
        use std::os::unix::fs::MetadataExt;
        let (_t, s) = sitio("tarea/x");
        let yo = std::fs::metadata("/proc/self").unwrap().uid();
        let base = PathBuf::from(format!("/tmp/claude-{yo}"));
        let habia = base.exists();
        let caja = base.join(format!("prueba-permisos-{}", std::process::id()));
        let t = caja.join("scratchpad");
        std::fs::create_dir_all(t.join("sub")).unwrap();
        std::os::unix::fs::symlink("/etc", t.join("fuera")).unwrap();
        let d = t.display().to_string();
        for c in [format!("rm {d}/a.png"), format!("rm -rf {d}/sub {d}/b"), format!("rm -f {d}/*.png"), format!("rm -rf {d}/fuera"), format!("rmdir {d}/sub")] {
            assert_eq!(bash(&c, &s), Decision::Permitir, "{c}");
        }
        for c in [format!("S={d}; rm -rf \"$S/sub\""), format!("S={d} && cd src && rm ${{S}}/a"), format!("export S={d}\nrm $S/a")] {
            assert!(!negado(bash(&c, &s)), "{c}");
        }
        for c in [format!("rm -rf {d}"), format!("rm {d}/../x"), format!("rm {d}/a src/a.rs"), format!("rm -rf {d}/fuera/x"), format!("rm -rf {d}/fuera/"), format!("rm {d}/*/a"),
            format!("rm -rf {}/otra", caja.display()), "rm -rf /tmp/x".into(), format!("rm {d}/$X"), format!("cd / && S={d}; rm $S/a"), format!("S={d}; S=/etc; rm $S/a"),
            format!("S={d}; for S in /etc; do rm $S/a; done"), format!("S={d} true; rm $S/a"), format!("S={d} | true; rm $S/a"), format!("rm --no-preserve-root {d}/a"), "S=/etc; rm $S/a".into(),
            format!("rm {d}/a && rm -rf target"), format!("shred {d}/a")] {
            assert!(negado(bash(&c, &s)), "{c}");
        }
        std::fs::remove_dir_all(&caja).unwrap();
        if !habia {
            let _ = std::fs::remove_dir(&base);
        }
    }

    #[test]
    fn en_modo_auto_decide_claude() {
        let en = |modo: &str| json!({"permission_mode": modo, "tool_name": "Bash", "tool_input": {"command": "gh pr merge 7"}});
        assert!(decide_el_agente("claude", "antes", &en("auto")));
        // Si el modo auto acaba preguntando, la lista decide: no hay nadie para contestar.
        assert!(!decide_el_agente("claude", "permiso", &en("auto")));
        for modo in ["default", "acceptEdits", "plan", "bypassPermissions"] {
            assert!(!decide_el_agente("claude", "antes", &en(modo)), "{modo}");
        }
        assert!(!decide_el_agente("codex", "antes", &en("auto")));
        assert!(!decide_el_agente("claude", "antes", &json!({"tool_name": "Bash"})));
    }

    #[test]
    fn al_negar_se_dice_por_que() {
        assert!(!NEGAR_FINAL.contains("termina tu turno") && NEGAR_FINAL.contains("sigue con todo lo demás"));
        let m = por_que("bloqueo", "12:43");
        assert!(m.contains("12:43") && m.contains("se bloqueó la pantalla") && m.contains("Ya estoy aquí"));
        assert!(por_que("móvil: Pixel", "9:00").contains("desde el móvil: Pixel"));
    }

    #[test]
    fn ficheros_del_repositorio_si_los_de_fuera_no() {
        let (_t, s) = sitio("tarea/x");
        let r = s.raiz.display().to_string();
        assert_eq!(decidir("Edit", &json!({"file_path": format!("{r}/src/a.rs")}), &s), Decision::Permitir);
        assert_eq!(decidir("Write", &json!({"file_path": "src/nuevo.rs"}), &s), Decision::Permitir);
        assert_eq!(decidir("Write", &json!({"file_path": format!("{r}/../fuera.rs")}), &s), Decision::Parar);
        assert_eq!(decidir("Edit", &json!({"file_path": "/home/otro/.bashrc"}), &s), Decision::Parar);
        assert_eq!(decidir("Edit", &json!({"file_path": format!("{r}/.git/config")}), &s), Decision::Parar);
        assert_eq!(decidir("Read", &json!({"file_path": "/etc/shadow"}), &s), Decision::Parar);
        assert_eq!(decidir("Grep", &json!({"pattern": "x"}), &s), Decision::Permitir);
        assert_eq!(decidir("WebFetch", &json!({"url": "https://x"}), &s), Decision::Parar);
        assert_eq!(decidir("mcp__pactocode__resolver_peticion", &json!({}), &s), Decision::Permitir);
        // Un enlace que sale del repositorio cuenta como fuera, también con la ruta relativa.
        std::os::unix::fs::symlink("/etc", s.raiz.join("src/etc")).unwrap();
        assert_eq!(decidir("Edit", &json!({"file_path": format!("{r}/src/etc/hosts")}), &s), Decision::Parar);
        assert_eq!(bash("cat src/etc/hostname", &s), Decision::Parar);
        assert_eq!(bash("cat src/a.rs", &s), Decision::Permitir);
    }

    #[test]
    fn la_configuracion_de_los_agentes_espera_a_la_persona() {
        // Con ella un agente podría darse más permisos o quitarse estos ganchos: no se toca sin la persona.
        let (_t, s) = sitio("tarea/x");
        for f in [".claude/settings.local.json", ".claude/settings.json", ".codex/hooks.json", ".codex/config.toml", ".gemini/settings.json", ".mcp.json", "sub/.claude/settings.json"] {
            assert_eq!(decidir("Write", &json!({"file_path": f}), &s), Decision::Parar, "{f}");
        }
        let p = "*** Begin Patch\n*** Update File: .codex/hooks.json\n@@\n-x\n+y\n*** End Patch";
        assert_eq!(decidir("apply_patch", &json!({"command": p}), &s), Decision::Parar);
        // Leerla sí.
        assert_eq!(decidir("Read", &json!({"file_path": ".claude/settings.json"}), &s), Decision::Permitir);
    }

    #[test]
    fn parches_de_codex() {
        let (_t, s) = sitio("tarea/x");
        let p = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** End Patch";
        assert_eq!(decidir("apply_patch", &json!({"command": ["apply_patch", p]}), &s), Decision::Permitir);
        assert!(negado(decidir("apply_patch", &json!({"command": "*** Begin Patch\n*** Delete File: src/a.rs\n*** End Patch"}), &s)));
        assert_eq!(decidir("apply_patch", &json!({"command": "*** Begin Patch\n*** Add File: /etc/x\n*** End Patch"}), &s), Decision::Parar);
        assert_eq!(decidir("Bash", &json!({"command": ["bash", "-lc", "cargo test"]}), &s), Decision::Permitir);
    }

    #[test]
    fn salida_por_agente() {
        let n = Decision::Negar("no".into());
        assert_eq!(salida("claude", "permiso", &Decision::Permitir).unwrap()["hookSpecificOutput"]["decision"]["behavior"], "allow");
        assert_eq!(salida("codex", "antes", &n).unwrap()["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(salida("claude", "antes", &Decision::Permitir), None, "PreToolUse solo niega: lo demás sigue al permiso");
        assert_eq!(salida("gemini", "antes", &n).unwrap()["decision"], "deny");
        assert_eq!(salida("gemini", "antes", &Decision::Permitir), None);
        assert_eq!(salida("claude", "permiso", &Decision::Parar), None);
    }
}
