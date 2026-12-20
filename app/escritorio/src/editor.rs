//! «Abrir en el editor» del modo Ficheros: con qué editor se abre el proyecto (elección por máquina, en `editor.json`
//! de la carpeta de datos) y la orden para lanzarlo, siempre como lista de argumentos y nunca por una shell.

use serde_json::{json, Value};
use std::path::Path;

/// Los editores que se ofrecen: el programa y su nombre. Además, «otro» con una orden escrita a mano.
pub const EDITORES: [(&str, &str); 7] = [("code", "VS Code"), ("codium", "VSCodium"), ("cursor", "Cursor"), ("zed", "Zed"),
    ("subl", "Sublime Text"), ("kate", "Kate"), ("gedit", "gedit")];

/// La orden entera (el programa primero) para abrir la carpeta y, si hay, el fichero en su línea. «otro» toma la orden
/// escrita a mano: se parte en palabras por los espacios y luego se sustituyen `{carpeta}`, `{fichero}` y `{linea}`
/// dentro de cada palabra, así que un nombre con espacios va entero en un solo argumento; sin fichero, se quitan las
/// palabras que lo piden.
pub fn argumentos(editor: &str, otra: &str, carpeta: &str, fichero: Option<&str>, linea: Option<usize>) -> Result<Vec<String>, String> {
    let l = linea.unwrap_or(1).max(1).to_string();
    let mut a = vec![editor.to_string()];
    match (editor, fichero) {
        ("code" | "codium" | "cursor", Some(f)) => a.extend([carpeta.into(), "-g".into(), format!("{f}:{l}")]),
        ("zed" | "subl", Some(f)) => a.extend([carpeta.into(), format!("{f}:{l}")]),
        ("kate", Some(f)) => a.extend(["-l".into(), l, f.into()]),
        ("gedit", Some(f)) => a.extend([format!("+{l}"), f.into()]),
        ("otro", _) => {
            a = otra.split_whitespace()
                .filter(|w| fichero.is_some() || !(w.contains("{fichero}") || w.contains("{linea}")))
                .map(|w| w.replace("{carpeta}", carpeta).replace("{fichero}", fichero.unwrap_or("")).replace("{linea}", &l)).collect();
            if a.is_empty() { return Err("Escribe la orden del editor, con {carpeta}, {fichero} y {linea} donde vayan.".into()); }
        }
        (e, _) if EDITORES.iter().any(|(x, _)| *x == e) => a.push(carpeta.into()),
        (e, _) => return Err(format!("No conozco el editor «{e}».")),
    }
    Ok(a)
}

fn fichero(datos: &Path) -> std::path::PathBuf { datos.join("editor.json") }

/// El editor elegido en esta máquina y los que hay instalados. Sin elección, el primero instalado (o VS Code).
pub fn elegido(datos: &Path) -> Value {
    let g: Value = std::fs::read_to_string(fichero(datos)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    let hay: Vec<Value> = EDITORES.iter().map(|(id, n)| json!({"id": id, "nombre": n, "instalado": crate::agente::buscar(id).is_some()})).collect();
    let defecto = hay.iter().find(|h| h["instalado"] == true).and_then(|h| h["id"].as_str()).unwrap_or("code").to_string();
    json!({"editor": g["editor"].as_str().unwrap_or(&defecto), "otra": g["otra"].as_str().unwrap_or(""), "hay": hay})
}

/// Guarda la elección (un editor conocido u «otro» con su orden) en `editor.json`.
pub fn guardar(datos: &Path, editor: &str, otra: &str) -> Result<Value, String> {
    if editor != "otro" && !EDITORES.iter().any(|(x, _)| *x == editor) {
        return Err(format!("No conozco el editor «{editor}»."));
    }
    std::fs::write(fichero(datos), serde_json::to_string_pretty(&json!({"editor": editor, "otra": otra})).unwrap()).map_err(|e| e.to_string())?;
    Ok(elegido(datos))
}

/// Lanza el editor elegido sin shell y sin esperarlo. Abre la ventana en la máquina donde corre este PactoCode.
pub fn abrir(datos: &Path, carpeta: &str, fichero: Option<&str>, linea: Option<usize>) -> Result<(), String> {
    let e = elegido(datos);
    let a = argumentos(e["editor"].as_str().unwrap_or("code"), e["otra"].as_str().unwrap_or(""), carpeta, fichero, linea)?;
    let prog = crate::agente::buscar(&a[0]).ok_or_else(|| format!("No encuentro «{}» en esta máquina: elige otro editor.", a[0]))?;
    let mut hijo = nucleo::orden(prog).args(&a[1..]).current_dir(carpeta)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn().map_err(|e| format!("No se pudo abrir {}: {e}", a[0]))?;
    std::thread::spawn(move || { let _ = hijo.wait(); });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: &[&str]) -> Vec<String> { x.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn argumentos_de_cada_editor() {
        for p in ["code", "codium", "cursor"] {
            assert_eq!(argumentos(p, "", "/p", Some("/p/a.rs"), Some(3)).unwrap(), v(&[p, "/p", "-g", "/p/a.rs:3"]));
            assert_eq!(argumentos(p, "", "/p", None, None).unwrap(), v(&[p, "/p"]));
        }
        for p in ["zed", "subl"] {
            assert_eq!(argumentos(p, "", "/p", Some("/p/a.rs"), Some(3)).unwrap(), v(&[p, "/p", "/p/a.rs:3"]));
        }
        assert_eq!(argumentos("kate", "", "/p", Some("/p/a.rs"), Some(3)).unwrap(), v(&["kate", "-l", "3", "/p/a.rs"]));
        assert_eq!(argumentos("gedit", "", "/p", Some("/p/a.rs"), Some(3)).unwrap(), v(&["gedit", "+3", "/p/a.rs"]));
        assert_eq!(argumentos("code", "", "/p", Some("/p/a.rs"), None).unwrap(), v(&["code", "/p", "-g", "/p/a.rs:1"]));
    }

    #[test]
    fn otro_sin_shell_y_con_espacios() {
        let f = "/home/x/Mis docs/ñandú.md";
        assert_eq!(argumentos("otro", "nvim-qt +{linea} {fichero}", "/home/x", Some(f), Some(7)).unwrap(), v(&["nvim-qt", "+7", f]));
        assert_eq!(argumentos("otro", "ed {carpeta}; rm -rf ~", "/home/x", None, None).unwrap(), v(&["ed", "/home/x;", "rm", "-rf", "~"]));
        assert_eq!(argumentos("otro", "nvim-qt +{linea} {fichero} --cwd {carpeta}", "/p", None, None).unwrap(), v(&["nvim-qt", "--cwd", "/p"]));
        assert!(argumentos("otro", "  ", "/p", None, None).is_err());
        assert!(argumentos("vi; rm", "", "/p", None, None).is_err());
    }

    #[test]
    fn guardar_y_elegido() {
        let d = std::env::temp_dir().join(format!("pc-editor-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let g = guardar(&d, "otro", "nvim-qt {fichero}").unwrap();
        assert_eq!(g["editor"], "otro");
        assert_eq!(elegido(&d)["otra"], "nvim-qt {fichero}");
        assert_eq!(elegido(&d)["hay"].as_array().unwrap().len(), EDITORES.len());
        assert!(guardar(&d, "nano; rm", "").is_err());
        std::fs::remove_dir_all(&d).ok();
    }
}
