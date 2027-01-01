//! PactoCode: ver un sistema de software sin leer su código.
//!
//!     pactocode              abre la ventana (y sirve la interfaz en http://127.0.0.1:8940/)
//!     pactocode --servidor   solo sirve la interfaz, sin ventana
//!     pactocode --mcp        servidor MCP por stdio para Claude (y sirve la interfaz si el puerto está libre)
//!
//! Variables: PACTOCODE_PUERTO (8940) y PACTOCODE_DIR (la carpeta con `modelos/` y `plantilla.html`).
//!
//! Corre de dos maneras: desde su código (la carpeta `pactocode/` del repositorio, la que encuentra al compilarse) o
//! instalado como paquete, con sus ficheros en `<prefijo>/share/pactocode` (`/usr/share/pactocode`; en la AppImage,
//! dentro de ella) y el binario de Pacto en `pacto/bin/pacto`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod mcp;
mod agentes;
mod agente;
mod github;
mod medir;
mod proyectos;
mod revision;
mod servidor;
mod vivo;
mod aparatos;
mod terminal;
mod tareas;
mod abierto;
mod correo;
mod editor;
mod elegir;
mod ya_hecho;

use std::path::PathBuf;

fn base() -> PathBuf {
    if let Ok(d) = std::env::var("PACTOCODE_DIR") {
        return PathBuf::from(d);
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    if dev.join("plantilla.html").is_file() {
        return dev.canonicalize().unwrap_or(dev);
    }
    instalado()
}

/// Instalado: `share/pactocode` junto al `bin/` del ejecutable (`/usr/bin` → `/usr/share`; en la AppImage, `$APPDIR/usr`).
fn instalado() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()).and_then(|e| Some(e.parent()?.parent()?.join("share/pactocode")))
        .filter(|d| d.is_dir()).unwrap_or_else(|| PathBuf::from("/usr/share/pactocode"))
}

/// Donde se guardan los proyectos abiertos: PACTOCODE_DATOS o ~/.local/share/pactocode.
fn datos() -> PathBuf {
    if let Ok(d) = std::env::var("PACTOCODE_DATOS") {
        return PathBuf::from(d);
    }
    let xdg = std::env::var("XDG_DATA_HOME").map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".local/share"));
    xdg.join("pactocode")
}

/// Qué hacer con un `window.open` de la página: la franja suelta y «Nueva ventana» (mismo origen) abren una ventana
/// nativa; un enlace a otro sitio va al navegador del sistema; lo demás (file:, javascript:, about:) se niega.
#[derive(Debug, PartialEq)]
enum Destino {
    Ventana,
    Navegador,
    Negar,
}

fn que_hacer_con(u: &tauri::Url, origen: &tauri::Url) -> Destino {
    match u.scheme() {
        "http" | "https" if u.origin() == origen.origin() => Destino::Ventana,
        "http" | "https" => Destino::Navegador,
        _ => Destino::Negar,
    }
}

/// Atiende un `window.open`: una ventana nativa más (en Linux, emparentada con la que la pide, con `window_features`)
/// que solo navega por el mismo origen y que a su vez puede abrir otras; o el navegador del sistema.
fn abrir_ventana(app: &tauri::AppHandle, origen: &tauri::Url, u: tauri::Url, f: tauri::webview::NewWindowFeatures)
    -> tauri::webview::NewWindowResponse<tauri::Wry> {
    use tauri::webview::NewWindowResponse;
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    match que_hacer_con(&u, origen) {
        Destino::Negar => NewWindowResponse::Deny,
        Destino::Navegador => {
            #[cfg(target_os = "macos")]
            let abrir = "open";
            #[cfg(not(target_os = "macos"))]
            let abrir = "xdg-open";
            let _ = std::process::Command::new(abrir).arg(u.as_str()).spawn();
            NewWindowResponse::Deny
        }
        Destino::Ventana => {
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let franja = u.query_pairs().any(|(k, v)| k == "vista" && v == "franja");
            let (o1, o2, h) = (origen.clone(), origen.clone(), app.clone());
            let r = tauri::WebviewWindowBuilder::new(app, format!("ventana-{n}"), tauri::WebviewUrl::External("about:blank".parse().expect("about:blank")))
                .window_features(f)
                .title(if franja { "PactoCode · Agente y consolas" } else { "PactoCode" })
                .min_inner_size(600.0, 300.0)
                .on_document_title_changed(|w, t| { let _ = w.set_title(&t); })
                .on_navigation(move |x| x.scheme() == "about" || que_hacer_con(x, &o1) == Destino::Ventana)
                .on_new_window(move |u, f| abrir_ventana(&h, &o2, u, f))
                .build();
            match r {
                Ok(window) => NewWindowResponse::Create { window },
                Err(e) => {
                    eprintln!("[pactocode] no pude abrir otra ventana: {e}");
                    NewWindowResponse::Deny
                }
            }
        }
    }
}

/// WebKitGTK niega de fábrica los `window.open` sin un clic, antes de que lleguen a `abrir_ventana`; y al arrancar la
/// página vuelve a sacar sola la franja que estaba en otra ventana. Qué se abre lo sigue decidiendo `que_hacer_con`.
fn dejar_abrir_sin_clic(ventana: &tauri::WebviewWindow) {
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{SettingsExt, WebViewExt};
        let r = ventana.with_webview(|w| {
            if let Some(s) = WebViewExt::settings(&w.inner()) {
                s.set_javascript_can_open_windows_automatically(true);
            }
        });
        if let Err(e) = r {
            eprintln!("[pactocode] las consolas sacadas no volverán solas a su ventana: {e}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = ventana;
}

fn main() {
    // En una AppImage, los modos sin ventana dejan el entorno como el de la persona (ver nucleo::orden); la ventana
    // necesita las librerías de dentro para WebKit.
    if std::env::args().skip(1).any(|a| a.starts_with("--")) {
        nucleo::limpiar_entorno();
    }
    // El binario pacto del compilador en Rust que trae el paquete, para abrir y ejecutar ficheros .pacto. Aquí, antes
    // de que haya hilos. (Uno heredado que ya no existe, como el de una AppImage cerrada, no vale.)
    let vale = std::env::var_os("PACTOCODE_PACTO").is_some_and(|p| std::path::Path::new(&p).is_file());
    if !vale {
        let b = base().join("pacto/bin/pacto");
        if b.is_file() {
            std::env::set_var("PACTOCODE_PACTO", b);
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let tiene = |f: &str| args.iter().any(|a| a == f);
    if tiene("--ayuda") || tiene("-h") || tiene("--help") {
        println!("pactocode [--servidor | --mcp | --detectar RUTA [--json] | --medir [RUTA]]\n\nSin opciones abre la ventana. --detectar enseña el esqueleto y los problemas de una carpeta (con --json, el modelo entero); --medir cronometra un PactoCode en marcha y guarda las cifras en su modelo. Variables: PACTOCODE_PUERTO, PACTOCODE_DIR, PACTOCODE_DATOS, PACTOCODE_RAIZ, PACTOCODE_PACTO.");
        return;
    }
    let puerto = std::env::var("PACTOCODE_PUERTO").ok().and_then(|p| p.parse().ok()).unwrap_or(8940);
    if let Some(i) = args.iter().position(|a| a == "--medir") {
        let por_defecto = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Projects/tachyon");
        let proyecto = args.get(i + 1).map(PathBuf::from).unwrap_or(por_defecto);
        if let Err(e) = medir::medir(&base(), puerto, &proyecto, 30) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--django") {
        let ruta = std::path::Path::new(args.get(i + 1).map(String::as_str).unwrap_or("."));
        println!("{}", serde_json::to_string_pretty(&nucleo::django::analizar(ruta)).unwrap_or_default());
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--rutas") {
        // Una o varias carpetas: `--rutas FRONTEND BACKEND` cruza dos repositorios.
        let mut rs: Vec<&std::path::Path> = args[i + 1..].iter().take_while(|a| !a.starts_with("--")).map(std::path::Path::new).collect();
        if rs.is_empty() {
            rs.push(std::path::Path::new("."));
        }
        print!("{}", nucleo::rutas::informe_varios(&rs));
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--trazas") {
        // `--trazas FICHERO [CARPETA]`: tiempos entre piezas desde trazas de OpenTelemetry o Jaeger.
        let Some(f) = args.get(i + 1) else { eprintln!("Uso: pactocode --trazas FICHERO [CARPETA]"); std::process::exit(2) };
        let ruta = args.get(i + 2).filter(|a| !a.starts_with("--")).map(String::as_str).unwrap_or(".");
        let (mut m, _) = nucleo::detectar::esqueleto(std::path::Path::new(ruta), "trazas");
        m["sistema"]["fuente"]["ruta"] = serde_json::json!(std::fs::canonicalize(ruta).map(|p| p.display().to_string()).unwrap_or(ruta.into()));
        let texto = match std::fs::read_to_string(f) { Ok(t) => t, Err(e) => { eprintln!("No puedo leer {f}: {e}"); std::process::exit(1) } };
        match nucleo::trazas::de_modelo(&m, &texto) {
            Ok(inf) => {
                let nombre = |id: &str| m["piezas"].as_array().and_then(|v| v.iter().find(|p| p["id"] == id)).and_then(|p| p["nombre"].as_str()).unwrap_or(id).to_string();
                print!("{}", nucleo::trazas::informe(&inf, &nombre));
            }
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--registro") {
        // `--registro FICHERO [CARPETA]`: tiempos y tráfico reales de un registro de acceso, por ruta y por pieza.
        let Some(f) = args.get(i + 1) else { eprintln!("Uso: pactocode --registro FICHERO [CARPETA]"); std::process::exit(2) };
        let ruta = args.get(i + 2).filter(|a| !a.starts_with("--")).map(String::as_str).unwrap_or(".");
        let (mut m, _) = nucleo::detectar::esqueleto(std::path::Path::new(ruta), "registro");
        m["sistema"]["fuente"]["ruta"] = serde_json::json!(std::fs::canonicalize(ruta).map(|p| p.display().to_string()).unwrap_or(ruta.into()));
        let texto = match std::fs::read_to_string(f) { Ok(t) => t, Err(e) => { eprintln!("No puedo leer {f}: {e}"); std::process::exit(1) } };
        match nucleo::registro::de_modelo(&m, &texto) {
            Ok((inf, malas)) => {
                let nombre = |id: &str| m["piezas"].as_array().and_then(|v| v.iter().find(|p| p["id"] == id)).and_then(|p| p["nombre"].as_str()).unwrap_or(id).to_string();
                print!("{}", nucleo::registro::informe(&inf, &nombre));
                if malas > 0 {
                    println!("({malas} líneas no se entendieron.)");
                }
            }
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--detectar") {
        let ruta = args.get(i + 1).map(String::as_str).unwrap_or(".");
        // El id, del nombre de la carpeta (como al abrir el proyecto): así la salida con --json se puede guardar tal cual.
        let base = std::path::Path::new(ruta).canonicalize().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())).unwrap_or_default();
        let id: String = base.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().trim_matches('-').to_string();
        let (m, _) = nucleo::detectar::esqueleto(std::path::Path::new(ruta), if id.is_empty() { "proyecto" } else { &id });
        if args.iter().any(|a| a == "--json") {
            println!("{}", serde_json::to_string_pretty(&m).unwrap_or_default());
            return;
        }
        let n = |k: &str| m[k].as_array().map_or(0, Vec::len);
        println!("{}: {} piezas, {} conexiones. {}", m["sistema"]["nombre"].as_str().unwrap_or(""), n("piezas"), n("conexiones"),
            m["sistema"]["que"].as_str().unwrap_or(""));
        let e = nucleo::validar(&m);
        if !e.is_empty() {
            println!("  problemas del modelo: {}", e.join("; "));
        }
        for h in nucleo::auditar::auditar(std::path::Path::new(ruta), &m) {
            println!("  [{} {}] {}", h["gravedad"].as_str().unwrap_or(""), h["tipo"].as_str().unwrap_or(""), h["frase"].as_str().unwrap_or(""));
        }
        return;
    }
    if tiene("--consolas-fuera") {
        terminal::lanzar_fuera();
        return;
    }
    if tiene("--consolas") {
        terminal::demonio(datos());
        return;
    }
    let e = servidor::Estado::nuevo(base(), datos(), puerto);
    e.recargar(false);
    for (f, es) in e.errores.lock().unwrap().iter() {
        eprintln!("[pactocode] {f} tiene errores: {}", es.join("; "));
    }
    let propio = servidor::arrancar(e.clone());
    e.remoto.store(!propio, std::sync::atomic::Ordering::Relaxed);
    let url = format!("http://127.0.0.1:{puerto}/");
    if propio {
        eprintln!("[pactocode] en {url} (modelos en {})", e.carpeta().display());
    }
    if tiene("--mcp") {
        if !propio {
            eprintln!("[pactocode] el puerto {puerto} está ocupado: uso el PactoCode que ya corre allí");
        }
        mcp::bucle(e);
        return;
    }
    if tiene("--servidor") {
        if !propio {
            eprintln!("[pactocode] el puerto {puerto} está ocupado. Cambia PACTOCODE_PUERTO.");
            std::process::exit(1);
        }
        loop {
            std::thread::park();
        }
    }
    if !propio {
        eprintln!("[pactocode] ya hay un PactoCode en {url}: abro una ventana sobre él");
    }
    tauri::Builder::default()
        .setup(move |app| {
            let destino = tauri::WebviewUrl::External(url.parse().expect("dirección"));
            // 1440×920, o lo que quepa en la pantalla (un portátil de 1366×768): si no, se saldría por los bordes. Se mira
            // antes de crearla, sin depender del gestor de ventanas; y si no cabe entera, además se pide maximizada.
            let (mut an, mut al, mut max) = (1440.0, 920.0, false);
            if let Ok(Some(m)) = app.primary_monitor() {
                let t = m.size().to_logical::<f64>(m.scale_factor());
                if t.width < an + 40.0 || t.height < al + 60.0 {
                    an = (t.width - 40.0).clamp(900.0, an);
                    al = (t.height - 60.0).clamp(600.0, al);
                    max = true;
                }
            }
            let origen: tauri::Url = url.parse().expect("dirección");
            let h = app.handle().clone();
            let principal = tauri::WebviewWindowBuilder::new(app, "principal", destino)
                .on_new_window(move |u, f| abrir_ventana(&h, &origen, u, f))
                .title("PactoCode")
                .inner_size(an, al)
                .min_inner_size(900.0, 600.0)
                .maximized(max)
                .build()?;
            dejar_abrir_sin_clic(&principal);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("no se pudo abrir la ventana");
}

#[cfg(test)]
mod pruebas_ventanas {
    use super::*;

    #[test]
    fn solo_el_mismo_origen_abre_ventana() {
        let o: tauri::Url = "http://127.0.0.1:8950/".parse().unwrap();
        let u = |s: &str| s.parse::<tauri::Url>().unwrap();
        assert_eq!(que_hacer_con(&u("http://127.0.0.1:8950/?vista=franja#inicio"), &o), Destino::Ventana);
        assert_eq!(que_hacer_con(&u("http://127.0.0.1:8950/#uno/recorridos/m"), &o), Destino::Ventana);
        assert_eq!(que_hacer_con(&u("http://127.0.0.1:8951/"), &o), Destino::Navegador, "otro puerto es otro origen");
        assert_eq!(que_hacer_con(&u("http://localhost:8950/"), &o), Destino::Navegador);
        assert_eq!(que_hacer_con(&u("https://github.com/FreeMEM/pactocode/pull/16"), &o), Destino::Navegador);
        assert_eq!(que_hacer_con(&u("file:///etc/passwd"), &o), Destino::Negar);
        assert_eq!(que_hacer_con(&u("javascript:alert(1)"), &o), Destino::Negar);
        assert_eq!(que_hacer_con(&u("about:blank"), &o), Destino::Negar);
    }
}
