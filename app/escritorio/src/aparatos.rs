//! El móvil y otros aparatos: una segunda puerta del servidor (PACTOCODE_REMOTO, 127.0.0.1:8941 por defecto) que
//! solo deja pasar a aparatos vinculados.
//!
//! - La puerta de siempre (127.0.0.1:8940) es la del ordenador: no cambia nada.
//! - Por la segunda puerta, cada petición trae la llave del aparato en una cookie (HttpOnly, SameSite=Strict). Sin
//!   llave solo se sirven la página vacía, su icono y la vinculación; ni modelos, ni estado, ni nada que cambie.
//! - Vincular: el ordenador pide un código de un solo uso (10 minutos) y lo enseña como QR; el móvil lo abre y recibe
//!   su llave. Se guarda solo la huella (SHA-256) de cada llave, en `aparatos.json` (permisos 600).
//! - Gestionar aparatos (código nuevo, lista, quitar) solo desde la puerta del ordenador.
//! - Lo que manda un aparato (peticiones, decisiones) queda marcado con su nombre.
//!
//! La red (Tailscale, WireGuard…) la pone la persona: esta puerta escucha donde se le diga y nunca se abre sola a
//! internet. Con `tailscale serve` basta dejarla en 127.0.0.1:8941.
use crate::servidor::{ts, Estado};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const COOKIE: &str = "pactocode_llave";
const VIDA_CODIGO: u64 = 600;

#[derive(Default)]
pub struct Aparatos {
    /// Códigos de vinculación sin usar: código → caduca (segundos).
    codigos: Mutex<HashMap<String, u64>>,
}

fn aleatorio(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).expect("sin números aleatorios del sistema");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn huella(llave: &str) -> String {
    Sha256::digest(llave.as_bytes()).iter().map(|x| format!("{x:02x}")).collect()
}

fn fichero(e: &Estado) -> std::path::PathBuf {
    e.datos.join("aparatos.json")
}

pub fn lista(e: &Estado) -> Vec<Value> {
    std::fs::read_to_string(fichero(e)).ok().and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok()).unwrap_or_default()
}

fn guardar(e: &Estado, v: &[Value]) {
    let f = fichero(e);
    let _ = std::fs::write(&f, serde_json::to_string_pretty(v).unwrap_or_default());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600));
    }
}

/// El nombre de un aparato por su id (la cabecera lleva el id: un nombre con tildes no cabe en una cabecera).
pub fn nombre(e: &Estado, id: &str) -> Option<String> {
    lista(e).into_iter().find(|a| a["id"].as_str() == Some(id)).and_then(|a| a["nombre"].as_str().map(String::from))
}

/// Lo que se enseña de un aparato: sin su huella.
pub fn publica(v: &[Value]) -> Value {
    json!(v.iter().map(|a| json!({"id": a["id"], "nombre": a["nombre"], "creado": a["creado"], "usado": a["usado"]})).collect::<Vec<_>>())
}

/// Un código de un solo uso para vincular un aparato.
pub fn codigo_nuevo(e: &Estado) -> (String, u64) {
    let c = aleatorio(16);
    let caduca = ts() + VIDA_CODIGO;
    let mut m = e.aparatos.codigos.lock().unwrap();
    m.retain(|_, t| *t > ts());
    m.insert(c.clone(), caduca);
    (c, caduca)
}

/// Canjea un código por una llave nueva. Devuelve la llave (solo esta vez: luego solo queda su huella).
pub fn vincular(e: &Estado, codigo: &str, nombre: &str) -> Result<String, String> {
    let valido = {
        let mut m = e.aparatos.codigos.lock().unwrap();
        m.retain(|_, t| *t > ts());
        m.remove(codigo).is_some()
    };
    if !valido {
        return Err("El código no vale: ya se usó o pasaron sus 10 minutos. Pide otro en PactoCode, en tu ordenador.".into());
    }
    let llave = aleatorio(32);
    let nombre: String = nombre.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    let mut v = lista(e);
    v.push(json!({"id": aleatorio(6), "nombre": if nombre.is_empty() { "Aparato".to_string() } else { nombre }, "huella": huella(&llave), "creado": ts(), "usado": ts()}));
    guardar(e, &v);
    e.emitir("aparatos", &publica(&v));
    Ok(llave)
}

pub fn quitar(e: &Estado, id: &str) -> bool {
    let mut v = lista(e);
    let antes = v.len();
    v.retain(|a| a["id"].as_str() != Some(id));
    let quitado = v.len() < antes;
    if quitado {
        guardar(e, &v);
        e.emitir("aparatos", &publica(&v));
    }
    quitado
}

fn llave_de(req: &Request) -> Option<String> {
    req.headers().get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';')).map(str::trim)
        .find_map(|c| c.strip_prefix(&format!("{COOKIE}=")).map(String::from))
}

/// Quién es, por su llave; de paso apunta cuándo se usó (como mucho una vez por minuto, para no escribir a cada paso).
fn aparato(e: &Estado, llave: &str) -> Option<Value> {
    let h = huella(llave);
    let mut v = lista(e);
    let i = v.iter().position(|a| a["huella"].as_str() == Some(h.as_str()))?;
    if v[i]["usado"].as_u64().unwrap_or(0) + 60 < ts() {
        v[i]["usado"] = json!(ts());
        guardar(e, &v);
    }
    Some(v[i].clone())
}

/// Rutas que se sirven sin llave en la segunda puerta: la página (vacía de datos), su icono y la vinculación.
fn libre(ruta: &str) -> bool {
    matches!(ruta, "/" | "/index.html" | "/manifest.webmanifest" | "/icono-192.png" | "/icono-512.png" | "/api/vincular")
}

/// Solo desde el ordenador, nunca por la segunda puerta.
fn solo_ordenador(ruta: &str) -> bool {
    // Fusionar un PR, solo desde el ordenador (por ahora): desde el móvil no se ofrece.
    ruta == "/api/fusionar" || ruta.starts_with("/api/aparatos") || ruta.starts_with("/api/terminal") || ruta.starts_with("/api/cuenta")
        || ruta.starts_with("/api/ficheros") || ruta.starts_with("/api/editor")
}

/// El filtro de la segunda puerta. Si la llave vale, la petición sigue como si viniera del ordenador (los manejadores
/// comprueban el Host y el Origin de la puerta de siempre) y lleva el nombre del aparato en `x-pactocode-aparato`.
pub async fn filtro(State(e): State<Arc<Estado>>, mut req: Request, next: Next) -> Response {
    let ruta = req.uri().path().to_string();
    if solo_ordenador(&ruta) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Si trae Origin, ha de ser la propia puerta: otra web no puede usar la llave del aparato.
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    if let Some(o) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if o.split("://").nth(1) != Some(host.as_str()) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let quien = llave_de(&req).and_then(|l| aparato(&e, &l));
    if quien.is_none() && !libre(&ruta) {
        return (StatusCode::UNAUTHORIZED, axum::Json(json!({"error": "Este aparato no está vinculado.", "vincular": true}))).into_response();
    }
    let local = format!("127.0.0.1:{}", e.puerto);
    let hs = req.headers_mut();
    hs.insert(header::HOST, HeaderValue::from_str(&local).unwrap());
    if hs.contains_key(header::ORIGIN) {
        hs.insert(header::ORIGIN, HeaderValue::from_str(&format!("http://{local}")).unwrap());
    }
    hs.remove("x-pactocode-aparato");
    if let Some(a) = &quien {
        if let Ok(v) = HeaderValue::from_str(a["id"].as_str().unwrap_or("")) {
            hs.insert("x-pactocode-aparato", v);
        }
    }
    let https = hs.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
    hs.remove("x-pactocode-https");
    if https {
        hs.insert("x-pactocode-https", HeaderValue::from_static("1"));
    }
    hs.insert("x-pactocode-puerta", HeaderValue::from_static("aparato"));
    next.run(req).await
}

/// POST /api/vincular {codigo, nombre}, por la segunda puerta: deja la llave en una cookie.
pub fn respuesta_vincular(e: &Estado, v: &Value, https: bool) -> Response {
    match vincular(e, v["codigo"].as_str().unwrap_or(""), v["nombre"].as_str().unwrap_or("")) {
        Ok(llave) => {
            let cookie = format!("{COOKIE}={llave}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000{}", if https { "; Secure" } else { "" });
            Response::builder().status(StatusCode::OK)
                .header(header::SET_COOKIE, cookie).header(header::CONTENT_TYPE, "application/json").header(header::CACHE_CONTROL, "no-store")
                .body(Body::from(json!({"ok": true}).to_string())).unwrap()
        }
        Err(err) => (StatusCode::BAD_REQUEST, axum::Json(json!({"error": err}))).into_response(),
    }
}

/// El QR de un texto, como SVG (cuadrados negros sobre blanco, con margen).
pub fn qr_svg(texto: &str) -> Result<String, String> {
    let c = qrcode::QrCode::new(texto.as_bytes()).map_err(|e| e.to_string())?;
    let n = c.width();
    let m = 4;
    let mut d = String::new();
    for (i, col) in c.to_colors().iter().enumerate() {
        if *col == qrcode::Color::Dark {
            d += &format!("M{} {}h1v1h-1z", i % n + m, i / n + m);
        }
    }
    let t = n + 2 * m;
    Ok(format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {t} {t}" shape-rendering="crispEdges"><rect width="{t}" height="{t}" fill="#fff"/><path d="{d}" fill="#000"/></svg>"##))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn qr_y_huella() {
        let s = qr_svg("http://127.0.0.1:8941/#vincular=abc").unwrap();
        assert!(s.starts_with("<svg") && s.contains("<path"));
        assert_eq!(huella("x").len(), 64);
        assert_ne!(aleatorio(16), aleatorio(16));
        assert!(libre("/") && !libre("/api/modelos") && solo_ordenador("/api/aparatos/quitar"));
    }

    #[test]
    fn ficheros_y_editor_solo_desde_el_ordenador() {
        for r in ["/api/ficheros", "/api/ficheros/leer", "/api/ficheros/crudo", "/api/editor", "/api/editor/abrir"] {
            assert!(solo_ordenador(r), "{r}");
        }
        assert!(!solo_ordenador("/api/fragmento"));
    }
}
