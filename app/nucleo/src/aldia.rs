//! Poner al día la copia local de un sistema cuando va por detrás de su rama remota: `git fetch` y luego solo avanzar
//! (`git merge --ff-only`), nunca mezclar. No toca nada, y dice por qué, si hay cambios sin guardar, si la rama local
//! tiene commits propios, si no sigue ninguna rama remota o si no es la rama que sigue el sistema. Devuelve qué
//! ficheros trajeron los commits nuevos, para marcar las piezas que los citan.

use std::path::{Path, PathBuf};

/// Lo que trajo la puesta al día.
#[derive(Debug)]
pub struct AlDia {
    pub rama: String,
    pub antes: String,
    pub despues: String,
    pub commits: u64,
    /// Rutas absolutas de los ficheros que cambiaron entre `antes` y `despues`.
    pub ficheros: Vec<PathBuf>,
}

/// git sin preguntar nunca por la terminal (no hay nadie para contestar): si pide contraseña, falla.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = crate::orden("git").arg("-C").arg(dir).args(args)
        .env("GIT_TERMINAL_PROMPT", "0").env("GIT_ASKPASS", "").env("SSH_ASKPASS", "")
        .stdin(std::process::Stdio::null())
        .output().map_err(|e| format!("No pude ejecutar git: {e}"))?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// La rama que sigue el sistema: la que dice el modelo (`sistema.fuente.rama`) o, si no dice nada, la principal de
/// origin (`origin/HEAD`). `None` si no se sabe.
fn rama_esperada(dir: &Path, del_modelo: Option<&str>) -> Option<String> {
    if let Some(r) = del_modelo.filter(|r| !r.is_empty()) {
        return Some(r.to_string());
    }
    git(dir, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).ok()
        .and_then(|r| r.strip_prefix("origin/").map(String::from))
}

/// Pone al día la copia de `dir`. `rama`: la que sigue el sistema, si el modelo la dice.
pub fn poner_al_dia(dir: &Path, rama: Option<&str>) -> Result<AlDia, String> {
    let top = git(dir, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
        .map_err(|_| format!("{} no es un repositorio de git.", dir.display()))?;
    let actual = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).map_err(|e| format!("No sé en qué rama está la copia: {e}"))?;
    if actual == "HEAD" {
        return Err("La copia no está en ninguna rama (HEAD suelto): no la toco. Vuelve a una rama a mano.".into());
    }
    let arriba = git(dir, &["rev-parse", "--abbrev-ref", "@{upstream}"])
        .map_err(|_| format!("La rama {actual} no sigue ninguna rama remota (quizá ya se fusionó y se borró): no sé de dónde traer. No la toco."))?;
    if let Some(r) = rama_esperada(dir, rama).filter(|r| *r != actual) {
        return Err(format!("La copia está en la rama {actual}, y el sistema sigue {r}: no la toco. Cambia de rama a mano (git switch {r}) si es lo que quieres."));
    }
    let sucios = git(dir, &["status", "--porcelain", "--untracked-files=no"])?;
    if !sucios.is_empty() {
        let n = sucios.lines().count();
        return Err(format!("Hay {n} {} con cambios sin guardar en la copia: no la toco. Guárdalos (commit o stash) o descártalos antes.",
            if n == 1 { "fichero" } else { "ficheros" }));
    }
    git(dir, &["fetch", "--quiet"]).map_err(|e| format!("No pude traer de la rama remota ({arriba}): {e}"))?;
    let antes = git(dir, &["rev-parse", "--short", "HEAD"])?;
    let propios: u64 = git(dir, &["rev-list", "--count", "@{upstream}..HEAD"])?.parse().unwrap_or(0);
    if propios > 0 {
        return Err(format!("La rama {actual} tiene {propios} {} que no {} en {arriba}: ponerla al día sería mezclar ramas. No la toco.",
            if propios == 1 { "commit propio" } else { "commits propios" }, if propios == 1 { "está" } else { "están" }));
    }
    let commits: u64 = git(dir, &["rev-list", "--count", "HEAD..@{upstream}"])?.parse().unwrap_or(0);
    if commits == 0 {
        return Ok(AlDia { rama: actual, despues: antes.clone(), antes, commits: 0, ficheros: Vec::new() });
    }
    git(dir, &["merge", "--ff-only", "--quiet", "@{upstream}"]).map_err(|e| format!("No pude avanzar la copia: {e}"))?;
    let despues = git(dir, &["rev-parse", "--short", "HEAD"])?;
    let ficheros = git(dir, &["diff", "--name-only", &antes, &despues])?.lines().filter(|l| !l.is_empty()).map(|l| top.join(l)).collect();
    Ok(AlDia { rama: actual, antes, despues, commits, ficheros })
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::fs;

    fn g(dir: &Path, args: &[&str]) {
        let o = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    /// Un remoto desnudo, una copia que va por detrás (con origin/HEAD apuntando a main) y otra para empujar commits.
    fn montar(nombre: &str) -> (PathBuf, PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("pc-aldia-{nombre}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let (remoto, copia, otra) = (d.join("remoto.git"), d.join("copia"), d.join("otra"));
        g(&d, &["init", "-q", "--bare", "-b", "main", remoto.to_str().unwrap()]);
        g(&d, &["clone", "-q", remoto.to_str().unwrap(), otra.to_str().unwrap()]);
        for c in [&otra] {
            g(c, &["config", "user.email", "prueba@example.org"]);
            g(c, &["config", "user.name", "Prueba"]);
            g(c, &["switch", "-q", "-c", "main"]);
        }
        fs::create_dir_all(otra.join("src")).unwrap();
        fs::write(otra.join("src/turnos.py"), "uno\n").unwrap();
        fs::write(otra.join("README"), "hola\n").unwrap();
        g(&otra, &["add", "."]);
        g(&otra, &["commit", "-q", "-m", "primero"]);
        g(&otra, &["push", "-q", "-u", "origin", "main"]);
        g(&d, &["clone", "-q", remoto.to_str().unwrap(), copia.to_str().unwrap()]);
        g(&copia, &["config", "user.email", "prueba@example.org"]);
        g(&copia, &["config", "user.name", "Prueba"]);
        // Dos commits más en el remoto, que la copia aún no tiene (como los del PR #77 de OpenTimeTrack).
        fs::write(otra.join("src/turnos.py"), "uno\ndos\n").unwrap();
        g(&otra, &["commit", "-q", "-am", "segundo"]);
        fs::write(otra.join("src/nuevo.py"), "x\n").unwrap();
        g(&otra, &["add", "."]);
        g(&otra, &["commit", "-q", "-m", "tercero"]);
        g(&otra, &["push", "-q"]);
        (d, copia, otra)
    }

    #[test]
    fn avanza_y_dice_que_ficheros_trajo() {
        let (d, copia, _) = montar("bien");
        let r = poner_al_dia(&copia, None).unwrap();
        assert_eq!(r.commits, 2);
        assert_eq!(r.rama, "main");
        assert_ne!(r.antes, r.despues);
        let mut f: Vec<String> = r.ficheros.iter().map(|p| p.strip_prefix(fs::canonicalize(&copia).unwrap()).unwrap_or(p).to_string_lossy().into_owned()).collect();
        f.sort();
        assert_eq!(f, ["src/nuevo.py", "src/turnos.py"]);
        assert_eq!(fs::read_to_string(copia.join("src/turnos.py")).unwrap(), "uno\ndos\n");
        // Las piezas que citan lo que cambió son las que hay que repasar; la que cita otra cosa, no.
        let m = serde_json::json!({"sistema": {"fuente": {"ruta": copia.to_string_lossy()}},
            "piezas": [{"id": "turnos", "nombre": "Turnos", "codigo": [{"ruta": "src/turnos.py", "linea": 1}]},
                       {"id": "leeme", "nombre": "Léeme", "codigo": [{"ruta": "README", "linea": 1}]}]});
        let ps = crate::frescura::piezas_de(&m, &r.ficheros);
        assert_eq!(ps, [serde_json::json!({"id": "turnos", "nombre": "Turnos"})]);
        // Otra vez: ya está al día, no trae nada.
        assert_eq!(poner_al_dia(&copia, None).unwrap().commits, 0);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn no_toca_con_cambios_sin_guardar() {
        let (d, copia, _) = montar("sucia");
        fs::write(copia.join("README"), "cambiado a mano\n").unwrap();
        let e = poner_al_dia(&copia, None).unwrap_err();
        assert!(e.contains("sin guardar"), "{e}");
        assert_eq!(fs::read_to_string(copia.join("README")).unwrap(), "cambiado a mano\n");
        assert_eq!(fs::read_to_string(copia.join("src/turnos.py")).unwrap(), "uno\n");
        // Un fichero nuevo sin añadir a git no estorba.
        fs::write(copia.join("README"), "hola\n").unwrap();
        fs::write(copia.join("apuntes.txt"), "mío\n").unwrap();
        assert_eq!(poner_al_dia(&copia, None).unwrap().commits, 2);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn no_mezcla_si_hay_commits_propios() {
        let (d, copia, _) = montar("propios");
        fs::write(copia.join("README"), "local\n").unwrap();
        g(&copia, &["commit", "-q", "-am", "mío"]);
        let e = poner_al_dia(&copia, None).unwrap_err();
        assert!(e.contains("commit propio") && e.contains("mezclar"), "{e}");
        assert_eq!(fs::read_to_string(copia.join("src/turnos.py")).unwrap(), "uno\n");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn no_toca_otra_rama() {
        let (d, copia, _) = montar("rama");
        g(&copia, &["switch", "-q", "-c", "prueba", "--track", "origin/main"]);
        let e = poner_al_dia(&copia, None).unwrap_err();
        assert!(e.contains("rama prueba") && e.contains("sigue main"), "{e}");
        // Si el modelo dice que el sistema sigue esa rama, sí.
        assert_eq!(poner_al_dia(&copia, Some("prueba")).unwrap().commits, 2);
        // Sin rama remota, no sabe de dónde traer.
        g(&copia, &["switch", "-q", "-c", "suelta"]);
        let e = poner_al_dia(&copia, Some("suelta")).unwrap_err();
        assert!(e.contains("no sigue ninguna rama remota"), "{e}");
        let _ = fs::remove_dir_all(d);
    }
}
