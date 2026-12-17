//! Cliente IMAP4rev1 pequeño, solo lo que hace falta: entrar, listar carpetas, abrir una en solo lectura (EXAMINE),
//! traer cabeceras y mensajes sin marcarlos como leídos (BODY.PEEK) y buscar. En la fase 1 no cambia nada del buzón.

use super::red::{self, Con, Seguridad};
use serde_json::{json, Value};

pub struct Imap {
    c: Con,
    n: u32,
}

/// Una respuesta sin etiqueta ("* ..."): su texto, con las marcas {n} de los literales, y los literales en orden.
pub struct Resp {
    pub texto: String,
    pub lit: Vec<Vec<u8>>,
}

enum Arg<'a> {
    Atomo(&'a str),
    Cadena(&'a [u8]),
}

/// "{123}" o "{123+}" al final de una línea: le sigue un literal de 123 bytes.
fn literal_al_final(l: &[u8]) -> Option<usize> {
    if !l.ends_with(b"}") {
        return None;
    }
    let i = l.iter().rposition(|c| *c == b'{')?;
    std::str::from_utf8(&l[i + 1..l.len() - 1]).ok()?.trim_end_matches('+').parse().ok()
}

impl Imap {
    pub fn conectar(servidor: &str, puerto: u16, seg: Seguridad, usuario: &str, clave: &str) -> Result<Imap, String> {
        let s = red::tcp(servidor, puerto)?;
        let f = match seg {
            Seguridad::Tls => red::tls(s, servidor)?,
            Seguridad::StartTls => red::starttls(s, servidor, |l| l.starts_with(b"* OK"), b"a0 STARTTLS\r\n", |l| l.starts_with(b"a0 OK"))?,
        };
        let mut c = Con::new(f);
        if seg == Seguridad::Tls {
            let l = c.linea()?;
            if !l.starts_with(b"* OK") && !l.starts_with(b"* PREAUTH") {
                return Err(format!("Saludo IMAP inesperado: {}", String::from_utf8_lossy(&l)));
            }
        }
        let mut i = Imap { c, n: 0 };
        i.orden(&[Arg::Atomo("LOGIN"), Arg::Cadena(usuario.as_bytes()), Arg::Cadena(clave.as_bytes())])
            .map_err(|e| if e.contains("Leyendo") || e.contains("cerrado") { e } else { format!("El servidor no acepta el usuario o la contraseña ({e}).") })?;
        Ok(i)
    }

    /// Manda una orden y devuelve sus respuestas sin etiqueta. Un NO o BAD es un error con el texto del servidor.
    fn orden(&mut self, args: &[Arg]) -> Result<Vec<Resp>, String> {
        self.n += 1;
        let tag = format!("a{}", self.n);
        let mut linea: Vec<u8> = tag.clone().into_bytes();
        for a in args {
            linea.push(b' ');
            match a {
                Arg::Atomo(s) => linea.extend_from_slice(s.as_bytes()),
                Arg::Cadena(b) if b.len() < 1000 && b.iter().all(|c| (0x20..0x7f).contains(c)) => {
                    linea.push(b'"');
                    for c in b.iter() {
                        if *c == b'"' || *c == b'\\' {
                            linea.push(b'\\');
                        }
                        linea.push(*c);
                    }
                    linea.push(b'"');
                }
                Arg::Cadena(b) => {
                    // Literal: la línea hasta aquí, esperar el "+" del servidor y mandar los bytes tal cual.
                    linea.extend_from_slice(format!("{{{}}}\r\n", b.len()).as_bytes());
                    self.c.enviar(&linea)?;
                    linea.clear();
                    loop {
                        let l = self.c.linea()?;
                        if l.starts_with(b"+") {
                            break;
                        }
                        if l.starts_with(tag.as_bytes()) {
                            return Err(String::from_utf8_lossy(&l[tag.len()..]).trim().to_string());
                        }
                    }
                    linea.extend_from_slice(b);
                }
            }
        }
        linea.extend_from_slice(b"\r\n");
        self.c.enviar(&linea)?;
        let mut v = Vec::new();
        loop {
            let l = self.c.linea()?;
            if l.starts_with(tag.as_bytes()) && l.get(tag.len()) == Some(&b' ') {
                let resto = String::from_utf8_lossy(&l[tag.len() + 1..]).to_string();
                if resto.starts_with("OK") {
                    return Ok(v);
                }
                return Err(resto.trim_start_matches("NO ").trim_start_matches("BAD ").to_string());
            }
            if l.starts_with(b"+") {
                continue;
            }
            let mut r = Resp { texto: String::from_utf8_lossy(&l).into_owned(), lit: Vec::new() };
            let mut ult = l;
            while let Some(n) = literal_al_final(&ult) {
                r.lit.push(self.c.exacto(n)?);
                ult = self.c.linea()?;
                r.texto.push_str(&String::from_utf8_lossy(&ult));
            }
            v.push(r);
        }
    }

    /// Las carpetas que se pueden abrir: su nombre en el servidor (para pedirla), el que se lee y su uso especial.
    pub fn carpetas(&mut self) -> Result<Vec<Value>, String> {
        let rs = self.orden(&[Arg::Atomo("LIST"), Arg::Cadena(b""), Arg::Atomo("*")])?;
        let mut v = Vec::new();
        for r in rs {
            let Some(t) = r.texto.strip_prefix("* LIST ") else { continue };
            let Some(cierre) = t.find(')') else { continue };
            let marcas = t[..cierre].trim_start_matches('(').to_lowercase();
            if marcas.contains("\\noselect") || marcas.contains("\\nonexistent") {
                continue;
            }
            // Detrás de las marcas: el separador (entre comillas o NIL) y el nombre (comillas, átomo o literal).
            let resto = t[cierre + 1..].trim_start();
            let resto = if let Some(x) = resto.strip_prefix("NIL") { x } else if resto.starts_with('"') {
                let fin = if resto[1..].starts_with('\\') { 4 } else { 3 };
                resto.get(fin..).unwrap_or("")
            } else { resto };
            let resto = resto.trim();
            let nombre = if let Some(l) = r.lit.first() { String::from_utf8_lossy(l).into_owned() } else if resto.starts_with('"') {
                resto[1..resto.len().saturating_sub(1)].replace("\\\"", "\"").replace("\\\\", "\\")
            } else { resto.to_string() };
            let uso = ["sent", "drafts", "trash", "junk", "archive", "flagged", "all"].into_iter().find(|u| marcas.contains(&format!("\\{u}")));
            let uso = uso.or_else(|| (nombre.eq_ignore_ascii_case("INBOX")).then_some("inbox"));
            v.push(json!({"id": nombre, "nombre": utf7_imap(&nombre), "uso": uso}));
        }
        // La bandeja de entrada primero; luego las especiales; luego el resto por nombre.
        let peso = |c: &Value| match c["uso"].as_str() { Some("inbox") => 0, Some("sent") => 1, Some("drafts") => 2, Some(_) => 3, None => 4 };
        v.sort_by(|a, b| peso(a).cmp(&peso(b)).then(a["nombre"].as_str().cmp(&b["nombre"].as_str())));
        Ok(v)
    }

    /// Abre una carpeta en solo lectura. Devuelve cuántos mensajes tiene.
    pub fn examinar(&mut self, carpeta: &str) -> Result<u32, String> {
        let rs = self.orden(&[Arg::Atomo("EXAMINE"), Arg::Cadena(carpeta.as_bytes())]).map_err(|e| format!("No puedo abrir la carpeta {carpeta}: {e}"))?;
        Ok(rs.iter().find_map(|r| r.texto.strip_prefix("* ")?.strip_suffix(" EXISTS")?.parse().ok()).unwrap_or(0))
    }

    /// Las cabeceras de un conjunto de mensajes ("1:20" por número, o por UID con `por_uid`).
    pub fn cabeceras(&mut self, conjunto: &str, por_uid: bool) -> Result<Vec<Value>, String> {
        if conjunto.is_empty() {
            return Ok(vec![]);
        }
        let pide = "(UID FLAGS RFC822.SIZE BODY.PEEK[HEADER.FIELDS (FROM TO CC SUBJECT DATE MESSAGE-ID IN-REPLY-TO)])";
        let ord: &[Arg] = if por_uid { &[Arg::Atomo("UID FETCH"), Arg::Atomo(conjunto), Arg::Atomo(pide)] } else { &[Arg::Atomo("FETCH"), Arg::Atomo(conjunto), Arg::Atomo(pide)] };
        let rs = self.orden(ord)?;
        let mut v = Vec::new();
        for r in rs {
            if !r.texto.contains(" FETCH (") {
                continue;
            }
            let (Some(uid), Some(cab)) = (numero_tras(&r.texto, "UID "), r.lit.first()) else { continue };
            let marcas = r.texto.split_once("FLAGS (").and_then(|(_, x)| x.split_once(')')).map(|x| x.0.to_lowercase()).unwrap_or_default();
            let mut m = super::resumen(cab);
            m["uid"] = json!(uid);
            m["tam"] = json!(numero_tras(&r.texto, "RFC822.SIZE ").unwrap_or(0));
            m["leido"] = json!(marcas.contains("\\seen"));
            m["marcado"] = json!(marcas.contains("\\flagged"));
            m["contestado"] = json!(marcas.contains("\\answered"));
            v.push(m);
        }
        v.sort_by_key(|m| std::cmp::Reverse(m["uid"].as_u64().unwrap_or(0)));
        Ok(v)
    }

    /// Los últimos `n` mensajes de la carpeta abierta.
    pub fn recientes(&mut self, existen: u32, n: u32) -> Result<Vec<Value>, String> {
        if existen == 0 {
            return Ok(vec![]);
        }
        self.cabeceras(&format!("{}:{}", existen.saturating_sub(n.max(1) - 1).max(1), existen), false)
    }

    /// Un mensaje entero sin marcarlo como leído. Si es enorme, solo su principio (y lo dice).
    pub fn mensaje(&mut self, uid: u32) -> Result<(Vec<u8>, bool), String> {
        let rs = self.orden(&[Arg::Atomo("UID FETCH"), Arg::Atomo(&uid.to_string()), Arg::Atomo("(RFC822.SIZE)")])?;
        let tam = rs.iter().find_map(|r| numero_tras(&r.texto, "RFC822.SIZE ")).ok_or("Ese mensaje ya no está en la carpeta.")?;
        let recortado = tam as usize > red::MAX_LITERAL / 2;
        let pide = if recortado { format!("(BODY.PEEK[]<0.{}>)", red::MAX_LITERAL / 2) } else { "(BODY.PEEK[])".to_string() };
        let rs = self.orden(&[Arg::Atomo("UID FETCH"), Arg::Atomo(&uid.to_string()), Arg::Atomo(&pide)])?;
        let b = rs.into_iter().find(|r| r.texto.contains(" FETCH (") && !r.lit.is_empty()).and_then(|mut r| r.lit.pop()).ok_or("El servidor no ha mandado el mensaje.")?;
        Ok((b, recortado))
    }

    /// UIDs de los mensajes de la carpeta abierta que llevan el texto (en remitente, asunto o cuerpo).
    pub fn buscar(&mut self, texto: &str) -> Result<Vec<u32>, String> {
        let ascii = texto.is_ascii();
        let args: Vec<Arg> = if ascii { vec![Arg::Atomo("UID SEARCH TEXT"), Arg::Cadena(texto.as_bytes())] } else { vec![Arg::Atomo("UID SEARCH CHARSET UTF-8 TEXT"), Arg::Cadena(texto.as_bytes())] };
        let rs = self.orden(&args)?;
        let mut v: Vec<u32> = rs.iter().filter_map(|r| r.texto.strip_prefix("* SEARCH")).flat_map(|x| x.split_whitespace().filter_map(|n| n.parse().ok()).collect::<Vec<_>>()).collect();
        v.sort_unstable();
        Ok(v)
    }

    pub fn salir(mut self) {
        let _ = self.orden(&[Arg::Atomo("LOGOUT")]);
    }
}

fn numero_tras(t: &str, clave: &str) -> Option<u32> {
    // Con un espacio o un paréntesis delante, para no confundir "UID" con el final de otra palabra.
    let i = [format!(" {clave}"), format!("({clave}")].iter().find_map(|k| t.find(k.as_str()).map(|i| i + k.len()))?;
    t[i..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// Los nombres de carpeta de IMAP van en "UTF-7 modificado" (RFC 3501, 5.1.3): "Env&AO0-ados" es "Enviados".
pub fn utf7_imap(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.split('&');
    out.push_str(it.next().unwrap_or(""));
    for trozo in it {
        let (cod, resto) = trozo.split_once('-').unwrap_or((trozo, ""));
        if cod.is_empty() {
            out.push('&');
        } else {
            let bits: Vec<u8> = cod.bytes().filter_map(|c| match c {
                b'A'..=b'Z' => Some(c - b'A'),
                b'a'..=b'z' => Some(c - b'a' + 26),
                b'0'..=b'9' => Some(c - b'0' + 52),
                b'+' => Some(62),
                b',' => Some(63),
                _ => None,
            }).collect();
            let mut bytes = Vec::new();
            let (mut acc, mut n) = (0u32, 0);
            for b in bits {
                acc = (acc << 6) | b as u32;
                n += 6;
                if n >= 8 {
                    n -= 8;
                    bytes.push((acc >> n) as u8);
                    acc &= (1 << n) - 1;
                }
            }
            let u16s: Vec<u16> = bytes.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect();
            out.push_str(&String::from_utf16_lossy(&u16s));
        }
        out.push_str(resto);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_utf7() {
        assert_eq!(utf7_imap("INBOX.Programaci&APM-n"), "INBOX.Programación");
        assert_eq!(utf7_imap("Env&AO0-o"), "Envío");
        assert_eq!(utf7_imap("Correo &- basura"), "Correo & basura");
        assert_eq!(utf7_imap("&ZeVnLIqe-"), "日本語");
    }

    #[test]
    fn numeros_y_literales() {
        let t = "* 3 FETCH (UID 812 FLAGS (\\Seen) RFC822.SIZE 4021 BODY[HEADER.FIELDS (FROM)] {42}";
        assert_eq!(numero_tras(t, "UID "), Some(812));
        assert_eq!(numero_tras(t, "RFC822.SIZE "), Some(4021));
        assert_eq!(literal_al_final(t.as_bytes()), Some(42));
        assert_eq!(literal_al_final(b"x {7+}"), Some(7));
        assert_eq!(literal_al_final(b"x {a}"), None);
    }
}
