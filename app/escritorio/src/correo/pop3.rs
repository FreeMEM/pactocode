//! Cliente POP3 de solo lectura: entrar, contar, cabeceras (TOP n 0) y mensajes (RETR). Nunca manda DELE: lo que
//! hay en el servidor se queda allí para los demás programas de correo de la persona.

use super::red::{self, Con, Seguridad};
use serde_json::{json, Value};

pub struct Pop3 {
    c: Con,
}

impl Pop3 {
    pub fn conectar(servidor: &str, puerto: u16, seg: Seguridad, usuario: &str, clave: &str) -> Result<Pop3, String> {
        let s = red::tcp(servidor, puerto)?;
        let f = match seg {
            Seguridad::Tls => red::tls(s, servidor)?,
            Seguridad::StartTls => red::starttls(s, servidor, |l| l.starts_with(b"+OK"), b"STLS\r\n", |l| l.starts_with(b"+OK"))?,
        };
        let mut p = Pop3 { c: Con::new(f) };
        if seg == Seguridad::Tls {
            let l = p.c.linea()?;
            if !l.starts_with(b"+OK") {
                return Err(format!("Saludo POP3 inesperado: {}", String::from_utf8_lossy(&l)));
            }
        }
        if usuario.contains(['\r', '\n']) || clave.contains(['\r', '\n']) {
            return Err("El usuario o la contraseña llevan un salto de línea.".into());
        }
        p.una(&format!("USER {usuario}"))?;
        p.una(&format!("PASS {clave}")).map_err(|e| format!("El servidor no acepta el usuario o la contraseña ({e})."))?;
        Ok(p)
    }

    /// Una orden de respuesta de una línea.
    fn una(&mut self, orden: &str) -> Result<String, String> {
        self.c.enviar(format!("{orden}\r\n").as_bytes())?;
        let l = self.c.linea()?;
        let t = String::from_utf8_lossy(&l).into_owned();
        match t.strip_prefix("+OK") {
            Some(r) => Ok(r.trim().to_string()),
            None => Err(t.trim_start_matches("-ERR").trim().to_string()),
        }
    }

    /// Una orden de respuesta de varias líneas, terminada en "." y con los puntos del principio doblados.
    fn varias(&mut self, orden: &str) -> Result<Vec<u8>, String> {
        self.una(orden)?;
        let mut v = Vec::new();
        loop {
            let l = self.c.linea()?;
            if l == b"." {
                return Ok(v);
            }
            v.extend_from_slice(l.strip_prefix(b".").filter(|_| l.starts_with(b"..")).unwrap_or(&l));
            v.extend_from_slice(b"\r\n");
            if v.len() > red::MAX_LITERAL {
                return Err("El mensaje es demasiado grande.".into());
            }
        }
    }

    pub fn cuantos(&mut self) -> Result<u32, String> {
        let r = self.una("STAT")?;
        r.split_whitespace().next().and_then(|n| n.parse().ok()).ok_or_else(|| format!("STAT raro: {r}"))
    }

    /// Número → identificador fijo (UIDL), que es lo que se usa para volver a pedir un mensaje.
    pub fn uidl(&mut self) -> Result<Vec<(u32, String)>, String> {
        let b = self.varias("UIDL")?;
        Ok(String::from_utf8_lossy(&b).lines().filter_map(|l| {
            let (n, id) = l.split_once(' ')?;
            Some((n.parse().ok()?, id.trim().to_string()))
        }).collect())
    }

    /// Los últimos `n` mensajes, con sus cabeceras.
    pub fn recientes(&mut self, n: u32) -> Result<Vec<Value>, String> {
        let ids = self.uidl()?;
        let mut v = Vec::new();
        for (num, id) in ids.iter().rev().take(n as usize) {
            let cab = self.varias(&format!("TOP {num} 0"))?;
            let mut m = super::resumen(&cab);
            m["uid"] = json!(id);
            v.push(m);
        }
        Ok(v)
    }

    pub fn mensaje(&mut self, id: &str) -> Result<Vec<u8>, String> {
        let num = self.uidl()?.into_iter().find(|x| x.1 == id).map(|x| x.0).ok_or("Ese mensaje ya no está en el servidor.")?;
        self.varias(&format!("RETR {num}"))
    }

    pub fn salir(mut self) {
        let _ = self.una("QUIT");
    }
}
