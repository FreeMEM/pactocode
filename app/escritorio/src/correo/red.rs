//! La conexión con un servidor de correo: TCP, TLS con los certificados del sistema y lectura por líneas.
//!
//! Siempre cifrada: TLS directo (993, 995, 465) o STARTTLS (143, 110, 587), y si el servidor no acepta STARTTLS la
//! conexión se corta; nunca se sigue en claro. Un certificado que no vale es un error, sin "aceptar igualmente".

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Lo más largo que se acepta en una línea o un literal: un correo enorme no debe llenar la memoria.
const MAX_LINEA: usize = 1 << 20;
pub const MAX_LITERAL: usize = 40 << 20;

pub trait Flujo: Read + Write + Send {}
impl<T: Read + Write + Send> Flujo for T {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seguridad {
    Tls,
    StartTls,
}

impl Seguridad {
    pub fn de(s: &str) -> Result<Self, String> {
        match s {
            "tls" => Ok(Self::Tls),
            "starttls" => Ok(Self::StartTls),
            _ => Err(format!("Seguridad '{s}' no admitida: solo tls o starttls (nunca sin cifrar).")),
        }
    }
}

fn config() -> Result<Arc<rustls::ClientConfig>, String> {
    static C: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    C.get_or_init(|| {
        let mut raices = rustls::RootCertStore::empty();
        let certs = rustls_native_certs::load_native_certs();
        for c in certs.certs {
            let _ = raices.add(c);
        }
        if raices.is_empty() {
            return Err("No encuentro los certificados raíz del sistema (paquete ca-certificates).".into());
        }
        // ring y no aws-lc-rs, para no necesitar cmake ni nasm al compilar los paquetes. ring no trae intercambio de
        // claves poscuántico; los servidores de correo aún no lo usan.
        #[allow(deprecated)]
        let c = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(raices)
            .with_no_client_auth();
        Ok(Arc::new(c))
    })
    .clone()
}

pub fn tcp(servidor: &str, puerto: u16) -> Result<TcpStream, String> {
    let dirs: Vec<_> = (servidor, puerto).to_socket_addrs().map_err(|e| format!("No encuentro {servidor}: {e}"))?.collect();
    let mut ultimo = format!("No encuentro {servidor}.");
    for d in dirs {
        match TcpStream::connect_timeout(&d, Duration::from_secs(15)) {
            Ok(s) => {
                s.set_read_timeout(Some(Duration::from_secs(60))).ok();
                s.set_write_timeout(Some(Duration::from_secs(60))).ok();
                return Ok(s);
            }
            Err(e) => ultimo = format!("No puedo conectar con {servidor}:{puerto}: {e}"),
        }
    }
    Err(ultimo)
}

pub fn tls(s: TcpStream, servidor: &str) -> Result<Box<dyn Flujo>, String> {
    let nombre = rustls::pki_types::ServerName::try_from(servidor.to_string()).map_err(|_| format!("Nombre de servidor no válido: {servidor}"))?;
    let c = rustls::ClientConnection::new(config()?, nombre).map_err(|e| e.to_string())?;
    let mut f = rustls::StreamOwned::new(c, s);
    // El saludo TLS ahora, para que un certificado malo dé su error aquí y no en la primera lectura.
    while f.conn.is_handshaking() {
        f.conn.complete_io(&mut f.sock).map_err(|e| format!("TLS con {servidor}: {e}"))?;
    }
    Ok(Box::new(f))
}

/// Una conexión ya cifrada, que se lee por líneas.
pub struct Con {
    r: BufReader<Box<dyn Flujo>>,
}

impl Con {
    pub fn new(f: Box<dyn Flujo>) -> Self {
        Con { r: BufReader::new(f) }
    }

    /// Una línea, con su fin (\r\n) quitado.
    pub fn linea(&mut self) -> Result<Vec<u8>, String> {
        let mut v = Vec::new();
        let n = (&mut self.r).take(MAX_LINEA as u64).read_until(b'\n', &mut v).map_err(|e| format!("Leyendo del servidor: {e}"))?;
        if n == 0 {
            return Err("El servidor ha cerrado la conexión.".into());
        }
        if !v.ends_with(b"\n") {
            return Err("El servidor ha mandado una línea demasiado larga.".into());
        }
        while v.last().is_some_and(|c| *c == b'\n' || *c == b'\r') {
            v.pop();
        }
        Ok(v)
    }

    pub fn exacto(&mut self, n: usize) -> Result<Vec<u8>, String> {
        if n > MAX_LITERAL {
            return Err("El servidor quiere mandar un trozo demasiado grande.".into());
        }
        let mut v = vec![0; n];
        self.r.read_exact(&mut v).map_err(|e| format!("Leyendo del servidor: {e}"))?;
        Ok(v)
    }

    pub fn enviar(&mut self, b: &[u8]) -> Result<(), String> {
        let f = self.r.get_mut();
        f.write_all(b).and_then(|_| f.flush()).map_err(|e| format!("Escribiendo al servidor: {e}"))
    }
}

/// STARTTLS: unas líneas en claro (saludo y la orden que pide cifrar) y después TLS sobre el mismo TCP.
/// `ida` es la orden y `bien` dice si la respuesta la acepta. Lo que el servidor diga antes de cifrar no se cree luego.
pub fn starttls(s: TcpStream, servidor: &str, saludo_ok: fn(&[u8]) -> bool, ida: &[u8], bien: fn(&[u8]) -> bool) -> Result<Box<dyn Flujo>, String> {
    let mut r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    let leer = |r: &mut BufReader<TcpStream>| -> Result<Vec<u8>, String> {
        let mut v = Vec::new();
        (&mut *r).take(MAX_LINEA as u64).read_until(b'\n', &mut v).map_err(|e| e.to_string())?;
        if v.is_empty() {
            return Err("El servidor ha cerrado la conexión.".into());
        }
        Ok(v)
    };
    // El saludo puede ser de varias líneas (SMTP: "220-...").
    let mut l = leer(&mut r)?;
    while l.len() > 3 && l[3] == b'-' {
        l = leer(&mut r)?;
    }
    if !saludo_ok(&l) {
        return Err(format!("Saludo inesperado: {}", String::from_utf8_lossy(&l).trim()));
    }
    (&s).write_all(ida).map_err(|e| e.to_string())?;
    loop {
        let l = leer(&mut r)?;
        if l.starts_with(b"* ") || (l.len() > 3 && l[3] == b'-') {
            continue; // respuestas sueltas antes de la que importa
        }
        if !bien(&l) {
            return Err(format!("El servidor no acepta STARTTLS ({}); sin cifrar no sigo.", String::from_utf8_lossy(&l).trim()));
        }
        break;
    }
    if !r.buffer().is_empty() {
        return Err("El servidor ha mandado datos antes de cifrar: corto la conexión.".into());
    }
    drop(r);
    tls(s, servidor)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Con red: TLS directo y STARTTLS contra servidores reales, sin entrar. `cargo test -- --ignored red_real`.
    #[test]
    #[ignore]
    fn red_real() {
        for (srv, puerto) in [("ssl0.ovh.net", 993), ("mail.tapiasbravo.com", 993)] {
            let mut c = Con::new(tls(tcp(srv, puerto).unwrap(), srv).unwrap());
            let l = c.linea().unwrap();
            assert!(l.starts_with(b"* OK"), "{srv}: {}", String::from_utf8_lossy(&l));
        }
        let srv = "mail.freemem.space";
        let f = starttls(tcp(srv, 143).unwrap(), srv, |l| l.starts_with(b"* OK"), b"a0 STARTTLS\r\n", |l| l.starts_with(b"a0 OK")).unwrap();
        let mut c = Con::new(f);
        c.enviar(b"a1 CAPABILITY\r\n").unwrap();
        let l = c.linea().unwrap();
        assert!(String::from_utf8_lossy(&l).contains("IMAP4"), "{}", String::from_utf8_lossy(&l));
        c.enviar(b"a2 LOGOUT\r\n").unwrap();
        let mut p = Con::new(tls(tcp("ssl0.ovh.net", 995).unwrap(), "ssl0.ovh.net").unwrap());
        assert!(p.linea().unwrap().starts_with(b"+OK"));
        // Un nombre que no coincide con el certificado tiene que fallar.
        let ip = tcp("ssl0.ovh.net", 993).unwrap();
        assert!(tls(ip, "otro-nombre.example.com").is_err(), "un certificado de otro nombre no vale");
    }
}
