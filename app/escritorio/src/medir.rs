//! Mide PactoCode mientras funciona y guarda las mediciones en su propio modelo (modelos/pactocode.json).
//!
//! Hace falta otro PactoCode sirviendo en el puerto. Mide la página y la API, abrir un proyecto, el detector con el
//! auditor, y el recorrido entero "Claude cambia el modelo": desde la orden MCP hasta que el aviso llega a la página.

use crate::mcp::http;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn resumen(mut ms: Vec<f64>) -> Value {
    ms.sort_by(|a, b| a.total_cmp(b));
    let p = |q: f64| ms[((q * (ms.len() - 1) as f64).round() as usize).min(ms.len() - 1)];
    let r = |x: f64| (x * 10.0).round() / 10.0;
    json!({"p50_ms": r(p(0.5)), "p95_ms": r(p(0.95)), "max_ms": r(*ms.last().unwrap()), "muestras": ms.len()})
}

fn cronometrar(veces: usize, mut f: impl FnMut() -> Result<(), String>) -> Result<Vec<f64>, String> {
    (0..veces).map(|_| { let t = Instant::now(); f()?; Ok(t.elapsed().as_secs_f64() * 1000.0) }).collect()
}

/// Escucha el canal en vivo y apunta cuándo llega cada modelo nuevo de PactoCode.
fn escuchar(puerto: u16) -> Result<Arc<Mutex<Vec<Instant>>>, String> {
    let mut s = TcpStream::connect(("127.0.0.1", puerto)).map_err(|e| e.to_string())?;
    write!(s, "GET /api/eventos HTTP/1.1\r\nHost: 127.0.0.1:{puerto}\r\nAccept: text/event-stream\r\n\r\n").map_err(|e| e.to_string())?;
    let llegadas = Arc::new(Mutex::new(Vec::new()));
    let l2 = llegadas.clone();
    std::thread::spawn(move || {
        let mut evento = String::new();
        for linea in BufReader::new(s).lines().map_while(Result::ok) {
            if let Some(e) = linea.strip_prefix("event:") {
                evento = e.trim().to_string();
            } else if linea.starts_with("data:") && evento == "modelo" && linea.contains("\"pactocode\"") {
                l2.lock().unwrap().push(Instant::now());
            }
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    Ok(llegadas)
}

fn cambio_por_mcp(puerto: u16, veces: usize) -> Result<(Vec<f64>, Vec<f64>), String> {
    let llegadas = escuchar(puerto)?;
    let mut p = nucleo::orden(crate::terminal::ejecutable().map_err(|e| e.to_string())?).arg("--mcp")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    let mut entrada = p.stdin.take().unwrap();
    let mut salida = BufReader::new(p.stdout.take().unwrap());
    let mut llamar = |id: usize, metodo: &str, params: Value| -> Result<(), String> {
        writeln!(entrada, "{}", json!({"jsonrpc": "2.0", "id": id, "method": metodo, "params": params})).map_err(|e| e.to_string())?;
        let mut l = String::new();
        salida.read_line(&mut l).map_err(|e| e.to_string())?;
        Ok(())
    };
    llamar(0, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "medir", "version": "1"}}))?;
    let (mut orden, mut total) = (Vec::new(), Vec::new());
    for i in 0..veces {
        let n = llegadas.lock().unwrap().len();
        let texto = format!("Mide qué tarda en llegar a la pantalla un cambio hecho por Claude.{}", if i % 2 == 1 { " " } else { "" });
        let t = Instant::now();
        llamar(i + 1, "tools/call", json!({"name": "cambiar_modelo", "arguments": {"sistema": "pactocode", "operaciones": [
            {"tipo": "recorrido", "op": "ajustar", "valor": {"id": "cambio-claude", "que": texto}}]}}))?;
        orden.push(t.elapsed().as_secs_f64() * 1000.0);
        let limite = Instant::now() + Duration::from_secs(5);
        while llegadas.lock().unwrap().len() == n && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(2));
        }
        if let Some(l) = llegadas.lock().unwrap().get(n) {
            total.push(l.duration_since(t).as_secs_f64() * 1000.0);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    drop(p.kill());
    Ok((orden, total))
}

/// Cuántas peticiones por segundo aguanta una ruta: 8 clientes a la vez, sin pausa, durante `segundos`.
fn capacidad(puerto: u16, ruta: &'static str, segundos: f64) -> f64 {
    let fin = Instant::now() + Duration::from_secs_f64(segundos);
    let hilos: Vec<_> = (0..8).map(|_| std::thread::spawn(move || {
        let mut n = 0u64;
        while Instant::now() < fin {
            if http(puerto, "GET", ruta, None).is_ok() { n += 1; }
        }
        n
    })).collect();
    let total: u64 = hilos.into_iter().map(|h| h.join().unwrap_or(0)).sum();
    (total as f64 / segundos).round()
}

pub fn medir(base: &Path, puerto: u16, proyecto: &Path, veces: usize) -> Result<(), String> {
    let cuando = crate::servidor::hora();
    let base_m = json!({"fuente": "prueba", "cuando": cuando, "origen": "traza"});
    let mut med: Vec<Value> = Vec::new();
    let mut poner = |mut v: Value, extra: Value| {
        for (k, x) in extra.as_object().unwrap().iter().chain(base_m.as_object().unwrap()) {
            v[k] = x.clone();
        }
        med.push(v);
    };
    http(puerto, "GET", "/api/estado", None).map_err(|e| format!("Arranca antes PactoCode (pactocode --servidor): {e}"))?;
    poner(resumen(cronometrar(veces, || http(puerto, "GET", "/", None).map(|_| ()))?),
        json!({"de": "ventana", "a": "servidor", "como": format!("GET / {veces} veces")}));
    poner(resumen(cronometrar(veces, || http(puerto, "GET", "/api/modelos", None).map(|_| ()))?),
        json!({"de": "pagina", "a": "servidor", "como": format!("GET /api/modelos {veces} veces")}));
    let ruta = proyecto.to_string_lossy().to_string();
    let nombre = proyecto.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    poner(resumen(cronometrar(5, || http(puerto, "POST", "/api/abrir", Some(&json!({"ruta": ruta}))).map(|_| ()))?),
        json!({"de": "servidor", "a": "proyectos", "como": format!("POST /api/abrir de {nombre}, 5 veces (regenera el esqueleto)")}));
    poner(resumen(cronometrar(5, || { let (m, _) = nucleo::detectar::esqueleto(proyecto, "x"); nucleo::auditar::auditar(proyecto, &m); Ok(()) })?),
        json!({"de": "proyectos", "a": "detector", "como": format!("Detector y auditor sobre {nombre}, 5 veces, en el mismo proceso")}));
    let (orden, total) = cambio_por_mcp(puerto, 10)?;
    poner(resumen(orden), json!({"de": "claude", "a": "mcp", "como": "cambiar_modelo por MCP, 10 veces: validar y guardar"}));
    if !total.is_empty() {
        poner(resumen(total), json!({"recorrido": "cambio-claude", "como": "Desde la orden MCP hasta que llega el modelo nuevo por el canal en vivo, 10 veces"}));
    }
    let f = base.join("modelos/pactocode.json");
    let mut m = nucleo::leer(&f)?;
    for x in &med {
        let quien = x["recorrido"].as_str().map(String::from).unwrap_or(format!("{} -> {}", x["de"].as_str().unwrap_or(""), x["a"].as_str().unwrap_or("")));
        println!("{quien}: p50 {} ms, p95 {} ms ({})", x["p50_ms"], x["p95_ms"], x["muestras"]);
    }
    m["mediciones"] = Value::Array(med);
    // Bajo carga: lo que aguanta el servidor, medido; y lo que recibe, sacado del código. Cada sesión de Claude con el
    // MCP en modo remoto pregunta por las peticiones cada 0,8 s (mcp.rs, avisar); la página no sondea: usa el canal.
    let cap = capacidad(puerto, "/api/pendientes", 2.0);
    println!("servidor: aguanta {cap} peticiones/s en GET /api/pendientes (8 clientes, 2 s)");
    if let Some(p) = m["piezas"].as_array_mut().and_then(|l| l.iter_mut().find(|p| p["id"] == "servidor")) {
        p["carga"] = json!({"capacidad": cap, "trafico": 1.25, "unidad": "peticiones/s", "origen": "traza", "cuando": cuando,
            "como": format!("Capacidad medida: GET /api/pendientes con 8 clientes a la vez durante 2 s. Tráfico: una sesión de Claude con el MCP pregunta cada 0,8 s (mcp.rs, avisar)."),
            "codigo": [{"fichero": "app/escritorio/src/mcp.rs", "linea": 392}]});
    }
    let errores = nucleo::validar(&nucleo::fusionar(&m, f.parent().unwrap()));
    if !errores.is_empty() {
        return Err(format!("No se guarda: {}", errores.join("; ")));
    }
    nucleo::escribir(&f, &m).map_err(|e| e.to_string())
}
