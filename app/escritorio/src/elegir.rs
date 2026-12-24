//! "Abrir proyecto…": elegir la carpeta con el explorador del sistema. Se pide al portal de escritorio
//! (xdg-desktop-portal), que abre el de cada uno: Nautilus en GNOME y niri, el de KDE en Plasma… La ventana sale en la
//! máquina donde corre este PactoCode. Sin portal, la página enseña su propia lista de carpetas.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug)]
pub enum Fallo {
    /// Ya hay uno abierto.
    Abierto,
    /// Aquí no se puede: sin portal, sin escritorio…
    NoSePuede(String),
}

static ABIERTO: AtomicBool = AtomicBool::new(false);

/// Mientras vive, hay un explorador abierto. Se suelta también si la página deja de esperar.
struct Turno;

impl Turno {
    fn coger() -> Option<Turno> {
        (!ABIERTO.swap(true, Ordering::SeqCst)).then_some(Turno)
    }
}

impl Drop for Turno {
    fn drop(&mut self) {
        ABIERTO.store(false, Ordering::SeqCst);
    }
}

/// La carpeta elegida, o None si la persona lo cierra sin elegir.
pub async fn carpeta(desde: &Path) -> Result<Option<PathBuf>, Fallo> {
    let _turno = Turno::coger().ok_or(Fallo::Abierto)?;
    pedir(desde).await
}

#[cfg(target_os = "linux")]
async fn pedir(desde: &Path) -> Result<Option<PathBuf>, Fallo> {
    use ashpd::desktop::{file_chooser::SelectedFiles, ResponseError};
    let no = |e: ashpd::Error| Fallo::NoSePuede(e.to_string());
    let r = SelectedFiles::open_file().title("Abrir proyecto").accept_label("Abrir").directory(true).multiple(false)
        .current_folder(desde).map_err(no)?.send().await.and_then(|p| p.response());
    match r {
        Ok(f) => match f.uris().first().and_then(|u| de_uri(u.as_str())) {
            Some(p) => Ok(Some(p)),
            None => Err(Fallo::NoSePuede("lo elegido no es una carpeta de esta máquina".into())),
        },
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(no(e)),
    }
}

#[cfg(not(target_os = "linux"))]
async fn pedir(_desde: &Path) -> Result<Option<PathBuf>, Fallo> {
    Err(Fallo::NoSePuede("este sistema no tiene portal de escritorio".into()))
}

/// La ruta de una dirección `file:///…`, con sus `%20` deshechos. None si no es de esta máquina.
#[cfg(target_os = "linux")]
fn de_uri(u: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let r = u.strip_prefix("file://")?;
    let r = r.strip_prefix("localhost").unwrap_or(r).as_bytes();
    if r.first() != Some(&b'/') {
        return None;
    }
    let (mut b, mut i) = (Vec::with_capacity(r.len()), 0);
    while i < r.len() {
        if r[i] == b'%' {
            b.push(u8::from_str_radix(std::str::from_utf8(r.get(i + 1..i + 3)?).ok()?, 16).ok()?);
            i += 3;
        } else {
            b.push(r[i]);
            i += 1;
        }
    }
    (!b.contains(&0)).then(|| std::ffi::OsString::from_vec(b).into())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn rutas_de_las_direcciones() {
        for (u, p) in [("file:///home/a/b", Some("/home/a/b")), ("file:///a/con%20espacio/%C3%B1u%25", Some("/a/con espacio/ñu%")), ("file://localhost/a", Some("/a")),
            ("file://otra/a", None), ("https://x/a", None), ("file:///a%2", None), ("file:///a%zz", None), ("file:///a%00b", None)] {
            assert_eq!(de_uri(u), p.map(PathBuf::from), "{u}");
        }
    }

    #[test]
    fn uno_a_la_vez() {
        let t = Turno::coger();
        assert!(t.is_some() && Turno::coger().is_none());
        drop(t);
        assert!(Turno::coger().is_some());
    }
}
