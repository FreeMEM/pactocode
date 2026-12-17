//! Abrir proyectos: sacar su esqueleto, guardarlo y sugerir carpetas candidatas.

use crate::servidor::Estado;
use nucleo::detectar;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Saca el esqueleto de una carpeta y lo guarda. Si ya estaba abierta, devuelve su id sin tocar nada.
pub fn abrir(e: &Estado, ruta: &str) -> Result<String, String> {
    let ruta = PathBuf::from(shellexpand(ruta));
    let ruta = ruta.canonicalize().map_err(|_| format!("No existe la carpeta {}.", ruta.display()))?;
    if ruta.is_file() && ruta.extension().is_some_and(|x| x == "pacto") {
        return abrir_pacto(e, &ruta);
    }
    if !ruta.is_dir() {
        return Err(format!("{} no es una carpeta.", ruta.display()));
    }
    let texto = ruta.to_string_lossy().to_string();
    // Ya abierto: si sigue siendo un esqueleto (nadie lo ha completado), se vuelve a sacar; si no, se deja como está.
    let previo = e.modelos.lock().unwrap().iter().find(|(_, m)| m["sistema"]["fuente"]["ruta"] == texto.as_str())
        .map(|(i, m)| (i.clone(), m["sistema"]["esqueleto"] == true));
    let id = match previo {
        Some((id, false)) => return Ok(id),
        Some((id, true)) if e.carpeta().join(format!("{id}.json")).exists() => id,
        Some((id, true)) => return Ok(id),
        None => {
            let base = detectar::slug(&ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("proyecto".into()));
            let ocupado = |id: &str| e.modelos.lock().unwrap().contains_key(id) || e.carpeta().join(format!("{id}.json")).exists();
            let mut id = if base.is_empty() { "proyecto".to_string() } else { base };
            let mut n = 2;
            while ocupado(&id) {
                id = format!("{}-{n}", id.trim_end_matches(char::is_numeric).trim_end_matches('-'));
                n += 1;
            }
            id
        }
    };
    let (mut modelo, p) = detectar::esqueleto(&ruta, &id);
    if let Some((dir, pieza)) = p.django.first() {
        match analizar_django(e, dir) {
            Ok(mut an) => {
                let prefijo = dir.parent().and_then(|d| d.strip_prefix(&ruta).ok()).map(|d| d.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                let nombre = format!("{id}-analisis.json");
                detectar::con_django(&mut modelo, pieza, &prefijo, &mut an, &nombre);
                nucleo::escribir(&e.carpeta().join(&nombre), &an).map_err(|err| err.to_string())?;
            }
            Err(err) => eprintln!("[pactocode] no pude analizar Django en {}: {err}", dir.display()),
        }
    }
    // En qué commit se hizo: así se sabe luego qué ha cambiado desde entonces (nucleo::frescura).
    if let Some(c) = nucleo::frescura::commit_actual(&ruta) {
        modelo["sistema"]["fuente"]["commit"] = json!(c);
    }
    // Su frontend o su backend en un repositorio hermano (parques-frontend junto a parques-backend): se cruzan juntos.
    let hermanos = detectar::hermanos(&ruta);
    if !hermanos.is_empty() {
        let nombres: Vec<String> = hermanos.iter().filter_map(|h| h.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        modelo["sistema"]["fuente"]["junto"] = json!(hermanos.iter().map(|h| h.to_string_lossy()).collect::<Vec<_>>());
        let que = modelo["sistema"]["que"].as_str().unwrap_or("").to_string();
        modelo["sistema"]["que"] = json!(format!("{que} Su código sigue en {}: sus llamadas y sus rutas se cruzan juntas.", nombres.join(" y ")));
    }
    let fusionado = nucleo::fusionar(&modelo, &e.carpeta());
    let errores = nucleo::validar(&fusionado);
    if !errores.is_empty() {
        return Err(format!("El esqueleto salió con problemas:\n- {}", errores.join("\n- ")));
    }
    // Cada pantalla unida a la parte del servidor que llama, por las rutas.
    let por_rutas = nucleo::auditar::conexiones_por_rutas(&ruta, &fusionado);
    if !por_rutas.is_empty() {
        if let Some(cs) = modelo["conexiones"].as_array_mut() {
            cs.extend(por_rutas);
        }
    }
    let hallazgos = nucleo::auditar::auditar(&ruta, &fusionado);
    // Si se regenera, se parte de los problemas que ya tenía, para conservar lo que decidió la persona.
    if let Ok(viejo) = nucleo::leer(&e.carpeta().join(format!("{id}.json"))) {
        modelo["hallazgos"] = viejo["hallazgos"].clone();
    }
    nucleo::auditar::sustituir(&mut modelo, hallazgos);
    nucleo::operar::analizar(&ruta, &fusionado, &mut modelo);
    nucleo::escribir(&e.carpeta().join(format!("{id}.json")), &modelo).map_err(|err| err.to_string())?;
    if !e.remoto() {
        e.recargar(true);
    }
    Ok(id)
}

/// Un programa Pacto: su mapa exacto, desde las firmas y el comprobador. Si ya estaba abierto, se rehace (es barato
/// y siempre exacto), conservando lo que la persona decidió sobre sus problemas.
pub fn abrir_pacto(e: &Estado, fichero: &Path) -> Result<String, String> {
    let texto = fichero.to_string_lossy().to_string();
    let previo = e.modelos.lock().unwrap().iter().find(|(_, m)| m["sistema"]["fuente"]["ruta"] == texto.as_str()).map(|(i, _)| i.clone());
    let id = previo.unwrap_or_else(|| {
        let base = format!("pacto-{}", detectar::slug(&fichero.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        let mut id = base.clone();
        let mut n = 2;
        while e.modelos.lock().unwrap().contains_key(&id) || e.carpeta().join(format!("{id}.json")).exists() {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    });
    let mut modelo = nucleo::pacto::modelo(fichero, &id)?;
    let errores = nucleo::validar(&modelo);
    if !errores.is_empty() {
        return Err(format!("El modelo del programa salió con problemas:\n- {}", errores.join("\n- ")));
    }
    let nuevos = std::mem::take(modelo["hallazgos"].as_array_mut().unwrap());
    if let Ok(viejo) = nucleo::leer(&e.carpeta().join(format!("{id}.json"))) {
        modelo["hallazgos"] = viejo["hallazgos"].clone();
        // Lo que Claude o la persona añadieron a mano (recorridos, cambios, notas) se queda.
        for k in ["cambios", "mediciones", "pantallas"] {
            if viejo[k].as_array().is_some_and(|a| !a.is_empty()) {
                modelo[k] = viejo[k].clone();
            }
        }
    }
    nucleo::auditar::sustituir(&mut modelo, nuevos.into_iter().collect());
    let destino = e.carpeta().join(format!("{id}.json"));
    if nucleo::leer(&destino).ok().as_ref() != Some(&modelo) {
        nucleo::escribir(&destino, &modelo).map_err(|err| err.to_string())?;
        if !e.remoto() {
            e.recargar(true);
        }
    }
    Ok(id)
}

/// Ejecuta un programa Pacto abierto y guarda su ejecución real como el recorrido "traza". Devuelve lo que escribió.
pub fn ejecutar_pacto(e: &Estado, sis: &str, negadas: &[String], entrada: &str) -> Result<String, String> {
    let f = e.carpeta().join(format!("{sis}.json"));
    let mut m = nucleo::leer(&f).map_err(|_| format!("No hay un programa Pacto abierto con id '{sis}'."))?;
    if m["sistema"]["pacto"] != true {
        return Err(format!("'{sis}' no es un programa Pacto."));
    }
    let ruta = m["sistema"]["fuente"]["ruta"].as_str().unwrap_or("").to_string();
    let r = nucleo::pacto::ejecutar(Path::new(&ruta), negadas, entrada, &crate::servidor::hora())?;
    let resumen = format!("{} (código {}), {} pasos.\nSalida:\n{}", r["nombre"].as_str().unwrap_or(""), r["codigo_salida"],
        r["pasos"].as_array().map_or(0, Vec::len), r["salida"].as_str().unwrap_or(""));
    let recs = m["recorridos"].as_array_mut().ok_or("El modelo no tiene recorridos.")?;
    recs.retain(|x| x["id"] != "traza");
    recs.insert(0, r);
    nucleo::escribir(&f, &m).map_err(|err| err.to_string())?;
    if !e.remoto() {
        e.recargar(true);
    }
    Ok(resumen)
}

fn analizar_django(_e: &Estado, dir: &Path) -> Result<Value, String> {
    Ok(nucleo::django::analizar(dir))
}

fn shellexpand(r: &str) -> String {
    match (r.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(resto), Ok(home)) => format!("{home}/{resto}"),
        _ => r.trim().to_string(),
    }
}

/// Dónde buscar proyectos: PACTOCODE_RAIZ o ~/Projects.
pub fn raiz() -> PathBuf {
    std::env::var("PACTOCODE_RAIZ").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join("Projects")
    })
}

fn tecnologias(dir: &Path) -> Vec<&'static str> {
    let mut t = Vec::new();
    let mut mirar = vec![dir.to_path_buf()];
    if let Ok(it) = std::fs::read_dir(dir) {
        for d in it.filter_map(Result::ok).filter(|d| d.file_type().is_ok_and(|t| t.is_dir())) {
            let n = d.file_name().to_string_lossy().into_owned();
            if !n.starts_with('.') && !["node_modules", "target", "build", "dist", "venv", ".venv"].contains(&n.as_str()) {
                mirar.push(d.path());
            }
        }
    }
    let mut pon = |x| {
        if !t.contains(&x) {
            t.push(x)
        }
    };
    for d in mirar.iter().take(60) {
        let Ok(it) = std::fs::read_dir(d) else { continue };
        for f in it.filter_map(Result::ok) {
            let n = f.file_name().to_string_lossy().to_lowercase();
            match n.as_str() {
                "cargo.toml" => pon("Rust"),
                "package.json" => pon("JavaScript"),
                "manage.py" => pon("Django"),
                "pubspec.yaml" => pon("Flutter"),
                "pyproject.toml" | "requirements.txt" | "setup.py" => pon("Python"),
                "go.mod" => pon("Go"),
                "ansible" | "ansible.cfg" => pon("Ansible"),
                _ if n.starts_with("compose") || n.starts_with("docker-compose") => pon("contenedores"),
                _ if n.ends_with(".dash") => pon("Dash"),
                _ if n.ends_with(".tf") => pon("Terraform"),
                _ => {}
            }
        }
    }
    t
}

/// Carpetas de la raíz de proyectos que parecen proyectos, las más recientes primero.
/// Las carpetas de `dir` (por defecto, la de proyectos) para el cuadro "Abrir proyecto": todas, también los enlaces a
/// carpetas y las que no tienen ninguna tecnología reconocida (esas, al final), de la más reciente a la más antigua.
/// Solo dentro de la carpeta personal; `padre` deja subir sin salir de ella.
pub fn sugerencias(e: &Estado, dir: Option<&str>) -> Value {
    let casa = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()));
    let base = dir.filter(|d| !d.is_empty()).map(|d| PathBuf::from(d.replacen('~', &casa.to_string_lossy(), 1))).unwrap_or_else(raiz);
    let base = base.canonicalize().unwrap_or(base);
    if !base.starts_with(&casa) || !base.is_dir() {
        return json!({"error": "Solo se pueden mirar carpetas dentro de tu carpeta personal."});
    }
    let abiertas: Vec<String> = e.modelos.lock().unwrap().values().filter_map(|m| m["sistema"]["fuente"]["ruta"].as_str().map(String::from)).collect();
    let mut v: Vec<(bool, SystemTime, Value)> = std::fs::read_dir(&base)
        .map(|it| {
            it.filter_map(Result::ok)
                // `path().is_dir()` sigue los enlaces: un enlace a una carpeta también vale.
                .filter(|d| d.path().is_dir() && !d.file_name().to_string_lossy().starts_with('.'))
                .filter_map(|d| {
                    let t = tecnologias(&d.path());
                    let ruta = d.path().canonicalize().ok()?.to_string_lossy().into_owned();
                    let cuando = d.path().metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                    let enlace = d.file_type().is_ok_and(|f| f.is_symlink());
                    let git = d.path().join(".git").exists();
                    Some((t.is_empty(), cuando, json!({"nombre": d.file_name().to_string_lossy(), "ruta": ruta, "tecnologias": t, "git": git,
                        "enlace": enlace, "abierto": abiertas.contains(&ruta)})))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let padre = base.parent().filter(|p| p.starts_with(&casa)).map(|p| p.to_string_lossy().into_owned());
    json!({"raiz": base, "padre": padre, "proyectos": v.into_iter().take(500).map(|x| x.2).collect::<Vec<_>>()})
}

/// Vuelve a pasar los análisis automáticos sobre el código de un sistema y cambia sus hallazgos automáticos.
pub fn analizar(e: &Estado, sis: &str) -> Result<String, String> {
    let f = crate::mcp::fuente(e, sis)?;
    let mut m = nucleo::leer(&f).map_err(|err| err.to_string())?;
    let ruta = m["sistema"]["fuente"]["ruta"].as_str().map(PathBuf::from)
        .ok_or("Este sistema no dice en qué carpeta está su código (sistema.fuente.ruta).")?;
    if !ruta.is_dir() {
        return Err(format!("No encuentro la carpeta {}.", ruta.display()));
    }
    let fusionado = nucleo::fusionar(&m, f.parent().unwrap());
    let nuevos = nucleo::auditar::auditar(&ruta, &fusionado);
    let (antes, n) = nucleo::auditar::sustituir(&mut m, nuevos);
    let (nt, na) = nucleo::operar::analizar(&ruta, &fusionado, &mut m);
    crate::mcp::guardar(e, &f, &m)?;
    let mut t = format!("Análisis automático: {n} problemas (antes había {antes}). Los apuntados a mano no se han tocado.");
    if nt + na > 0 {
        t.push_str(&format!(" Para operar: {nt} tareas programadas y {na} alertas."));
    }
    Ok(t)
}

/// "Poner al día" desde la pantalla (cuando la copia local va por detrás de su rama remota): solo avanza la copia
/// (nucleo::aldia, sin mezclar ramas ni tocar cambios sin guardar), vuelve a pasar el análisis automático y apunta un
/// hallazgo con las piezas que citan ficheros cambiados por esos commits: su descripción es de antes y hay que
/// repasarla. Lo decide la persona con el botón; Claude no lo usa por su cuenta en repositorios ajenos.
pub fn poner_al_dia(e: &Estado, sis: &str) -> Result<Value, String> {
    let f = crate::mcp::fuente(e, sis)?;
    let m = nucleo::leer(&f).map_err(|err| err.to_string())?;
    let ruta = m["sistema"]["fuente"]["ruta"].as_str().map(PathBuf::from)
        .ok_or("Este sistema no dice en qué carpeta está su código (sistema.fuente.ruta).")?;
    let r = nucleo::aldia::poner_al_dia(&ruta, m["sistema"]["fuente"]["rama"].as_str())?;
    if r.commits == 0 {
        return Ok(json!({"commits": 0, "rama": r.rama, "texto": format!("La copia ya estaba al día con su rama remota ({}).", r.rama)}));
    }
    // El análisis automático sobre el código nuevo. Si falla, la copia ya avanzó: se dice, sin deshacer nada.
    let analisis = analizar(e, sis).unwrap_or_else(|err| format!("No pude volver a analizar: {err}"));
    let mut m = nucleo::leer(&f).map_err(|err| err.to_string())?;
    let piezas = nucleo::frescura::piezas_de(&m, &r.ficheros);
    let mut frase = None;
    if !piezas.is_empty() {
        let nombres: Vec<&str> = piezas.iter().filter_map(|p| p["nombre"].as_str()).collect();
        let t = format!("La descripción de {} es de antes de traer {} {} ({}..{}): {}. Hay que repasarla con el código nuevo.",
            if piezas.len() == 1 { "esta pieza".to_string() } else { format!("estas {} piezas", piezas.len()) },
            r.commits, if r.commits == 1 { "commit" } else { "commits" }, r.antes, r.despues, nombres.join(", "));
        let h = json!({"tipo": "documentacion", "gravedad": "baja", "frase": t,
            "piezas": piezas.iter().map(|p| p["id"].clone()).collect::<Vec<_>>(),
            "verificado": true, "estado": "abierto", "origen": "traza",
            "arreglo": "Pide a Claude que las repase: qué hacen, sus conexiones y sus fichero:línea. Cuando esté, márcalo como arreglado."});
        match m["hallazgos"].as_array_mut() {
            Some(v) => v.push(h),
            None => m["hallazgos"] = json!([h]),
        }
        crate::mcp::guardar(e, &f, &m)?;
        frase = Some(t);
    }
    let texto = format!("Traídos {} {} a la rama {} ({}..{}), {} {}. {analisis}", r.commits, if r.commits == 1 { "commit" } else { "commits" },
        r.rama, r.antes, r.despues, r.ficheros.len(), if r.ficheros.len() == 1 { "fichero cambiado" } else { "ficheros cambiados" });
    Ok(json!({"commits": r.commits, "rama": r.rama, "antes": r.antes, "despues": r.despues, "ficheros": r.ficheros.len(),
              "piezas": piezas, "hallazgo": frase, "texto": texto}))
}

/// La carpeta donde vive el modelo de un sistema (sus capturas van en "capturas" dentro de ella).
pub fn carpeta_de(e: &Estado, sis: &str) -> Option<PathBuf> {
    crate::mcp::fuente(e, sis).ok().and_then(|f| f.parent().map(Path::to_path_buf))
}

/// Copia una imagen a las capturas de un sistema y devuelve el nombre con que hay que citarla en una pantalla.
pub fn guardar_captura(e: &Estado, sis: &str, desde: &str, nombre: Option<&str>) -> Result<String, String> {
    let desde = PathBuf::from(shellexpand(desde));
    let ext = desde.extension().and_then(|x| x.to_str()).map(str::to_lowercase).unwrap_or_default();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return Err("La captura tiene que ser png, jpg o webp.".into());
    }
    let base = nombre.map(String::from).unwrap_or_else(|| desde.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or("captura".into()));
    let nombre = format!("{}.{ext}", detectar::slug(&format!("{sis}-{base}")));
    let dir = carpeta_de(e, sis).ok_or(format!("No hay ningún sistema '{sis}'."))?.join("capturas");
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    std::fs::copy(&desde, dir.join(&nombre)).map_err(|err| format!("No pude copiar {}: {err}", desde.display()))?;
    Ok(nombre)
}
