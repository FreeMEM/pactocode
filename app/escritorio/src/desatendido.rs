//! Modo desatendido: mientras la persona no está delante, los agentes siguen con lo suyo, pero sin pasarse de tokens, y
//! al volver hay un resumen de lo que pasó. Diseño en UX.md ("Modo desatendido").
//!
//! Se enciende:
//! - a mano, con el botón de la barra o desde el móvil vinculado (y se apaga igual: no se quita solo);
//! - solo, al bloquear la sesión gráfica de esta máquina (logind) o tras `minutos` sin tocar PactoCode en el
//!   ordenador (el móvil no cuenta: tocarlo es estar fuera); se quita al volver;
//! - solo, dentro de una franja de `horario` (hora de esta máquina); se quita al acabar la franja.
//! Apagarlo a mano mientras dura una causa automática lo deja apagado hasta que esa causa termine.
//!
//! Mientras está encendido, `terminal::repartir` no da trabajo nuevo a una consola cuya cuenta pase del `tope` de la
//! ventana de 5 horas, ni a una cuya cuenta no tenga datos de uso: se queda en la cola para luego.
//!
//! Los permisos que piden las consolas de PactoCode los decide la lista blanca (`permisos.rs`): lo permitido, lo negado
//! y lo que se quedó parado esperando a la persona se apunta aquí, para el resumen.
//!
//! Se guarda en `desatendido.json`, en la carpeta de datos: los ajustes, lo forzado a mano y la última sesión.

use crate::servidor::{ts, Estado};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Mutex;

pub const MINUTOS: u64 = 15;
pub const TOPE: f64 = 80.0;

#[derive(Default)]
pub struct Desatendido {
    i: Mutex<Interno>,
}

#[derive(Default)]
struct Interno {
    cargado: bool,
    ajustes: Value,
    /// Lo forzado por la persona: (encendido, desde dónde).
    manual: Option<(bool, String)>,
    /// Encendido ahora: (motivo, desde).
    activo: Option<(String, u64)>,
    /// Última vez que se tocó PactoCode desde el ordenador.
    actividad: u64,
    /// Peticiones que no se repartieron por el tope durante esta sesión.
    retenidas: BTreeSet<u64>,
    /// Lo que decidió la lista blanca en esta sesión: {permitidos: n, negados: [...], parados: [...]}.
    permisos: Value,
    /// La última sesión cerrada: de cuándo a cuándo y por qué, para el resumen al volver.
    ultima: Value,
    /// Lo último que vio el hilo del sistema: (pantalla bloqueada, dentro del horario).
    visto: (bool, bool),
}

fn fichero(e: &Estado) -> std::path::PathBuf {
    e.datos.join("desatendido.json")
}

/// Los ajustes con sus valores por defecto: 15 minutos, tope del 80 % y sin horario.
fn con_defecto(a: &Value) -> Value {
    json!({
        "minutos": a["minutos"].as_u64().filter(|m| (1..=240).contains(m)).unwrap_or(MINUTOS),
        "tope": a["tope"].as_f64().filter(|t| (1.0..=100.0).contains(t)).unwrap_or(TOPE),
        "horario": a["horario"].as_array().cloned().unwrap_or_default(),
    })
}

impl Interno {
    fn cargar(&mut self, e: &Estado) {
        if self.cargado {
            return;
        }
        self.cargado = true;
        let v: Value = std::fs::read_to_string(fichero(e)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
        self.ajustes = con_defecto(&v["ajustes"]);
        self.manual = v["manual"]["encendido"].as_bool().map(|b| (b, v["manual"]["por"].as_str().unwrap_or("").to_string()));
        if let Some(m) = v["activo"]["motivo"].as_str() {
            self.activo = Some((m.to_string(), v["activo"]["desde"].as_u64().unwrap_or_else(ts)));
        }
        self.ultima = v["ultima"].clone();
        // Hasta que el hilo mire, lo visto es lo que tenía encendido: así otra llamada no lo apaga antes de tiempo.
        let m = self.activo.as_ref().map(|x| x.0.as_str());
        self.visto = (m == Some("bloqueo"), m == Some("horario"));
        self.marcar(e);
        // Al arrancar, como si se acabara de tocar: si no, un reinicio lo encendería por inactividad.
        self.actividad = ts();
    }

    fn guardar(&self, e: &Estado) {
        let v = json!({"ajustes": self.ajustes,
            "manual": self.manual.as_ref().map(|(b, por)| json!({"encendido": b, "por": por})),
            "activo": self.activo.as_ref().map(|(m, d)| json!({"motivo": m, "desde": d})),
            "ultima": self.ultima});
        let tmp = fichero(e).with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(&v).unwrap()).is_ok() {
            let _ = std::fs::rename(&tmp, fichero(e));
        }
        self.marcar(e);
    }

    /// La marca `desatendido.encendido` en la carpeta de datos: el gancho de permisos de las consolas solo pregunta a
    /// PactoCode si está, para no gastar una llamada en cada herramienta con el modo apagado.
    fn marcar(&self, e: &Estado) {
        let f = e.datos.join("desatendido.encendido");
        if self.activo.is_some() {
            let _ = std::fs::write(&f, "");
        } else {
            let _ = std::fs::remove_file(&f);
        }
    }

    /// Recalcula si está encendido y por qué. `visto`: lo que acaba de ver el hilo (pantalla bloqueada, dentro del
    /// horario), o None si nadie ha mirado el sistema y vale lo último visto. Devuelve si cambió.
    fn recalcular(&mut self, visto: Option<(bool, bool)>, ahora: u64) -> bool {
        if let Some(v) = visto {
            self.visto = v;
        }
        let (bloq, horario) = self.visto;
        let minutos = self.ajustes["minutos"].as_u64().unwrap_or(MINUTOS);
        let auto = if bloq {
            Some("bloqueo")
        } else if ahora.saturating_sub(self.actividad) >= minutos * 60 {
            Some("inactividad")
        } else if horario {
            Some("horario")
        } else {
            None
        };
        // Lo apagado a mano dura hasta que se acabe la causa automática; lo encendido a mano, hasta apagarlo.
        if self.manual.as_ref().is_some_and(|(b, _)| !b) && auto.is_none() {
            self.manual = None;
        }
        let motivo: Option<String> = match &self.manual {
            Some((true, por)) => Some(if por == "ordenador" { "manual".into() } else { format!("móvil: {por}") }),
            Some((false, _)) => None,
            None => auto.map(String::from),
        };
        let antes = self.activo.clone();
        match (&antes, motivo) {
            (None, Some(m)) => {
                self.activo = Some((m, ahora));
                self.retenidas.clear();
                self.permisos = vacios();
            }
            (Some((_, desde)), Some(m)) => self.activo = Some((m, *desde)),
            (Some((m0, desde)), None) => {
                self.ultima = json!({"desde": desde, "hasta": ahora, "motivo": m0, "retenidas": self.retenidas.iter().collect::<Vec<_>>(), "permisos": self.permisos});
                self.activo = None;
                self.retenidas.clear();
                self.permisos = Value::Null;
            }
            (None, None) => {}
        }
        antes.as_ref().map(|x| &x.0) != self.activo.as_ref().map(|x| &x.0)
    }

    fn publico(&self) -> Value {
        json!({"activo": self.activo.is_some(),
            "motivo": self.activo.as_ref().map(|x| x.0.clone()),
            "desde": self.activo.as_ref().map(|x| x.1),
            "manual": self.manual.as_ref().map(|(b, por)| json!({"encendido": b, "por": por})),
            "retenidas": self.retenidas.iter().collect::<Vec<_>>(), "permisos": self.permisos,
            "ajustes": self.ajustes, "ultima": self.ultima, "actividad": self.actividad})
    }
}

/// ¿Está ahora (día de la semana 1-7, minutos desde medianoche) dentro de alguna franja? Una franja que pasa de medianoche
/// ("22:00" a "07:00") cuenta para el día en que empieza y la mañana siguiente.
pub fn en_horario(horario: &Value, dia: u32, min: u32) -> bool {
    let hm = |s: &Value| s.as_str().and_then(|s| s.split_once(':')).and_then(|(h, m)| Some(h.trim().parse::<u32>().ok()? * 60 + m.trim().parse::<u32>().ok()?));
    horario.as_array().into_iter().flatten().any(|f| {
        let (Some(a), Some(b)) = (hm(&f["desde"]), hm(&f["hasta"])) else { return false };
        let dias: Vec<u32> = f["dias"].as_array().map(|l| l.iter().filter_map(|d| d.as_u64().map(|d| d as u32)).collect()).unwrap_or_else(|| (1..=7).collect());
        let ayer = if dia == 1 { 7 } else { dia - 1 };
        if a <= b {
            dias.contains(&dia) && min >= a && min < b
        } else {
            (dias.contains(&dia) && min >= a) || (dias.contains(&ayer) && min < b)
        }
    })
}

/// Día de la semana (1 lunes … 7 domingo) y minutos desde medianoche, en la hora de esta máquina.
fn ahora_local() -> Option<(u32, u32)> {
    let o = nucleo::orden("date").arg("+%u %H %M").output().ok()?;
    let t = String::from_utf8_lossy(&o.stdout);
    let mut p = t.split_whitespace().map(|x| x.parse::<u32>().ok());
    let (d, h, m) = (p.next()??, p.next()??, p.next()??);
    Some((d, h * 60 + m))
}

/// ¿Está bloqueada la sesión gráfica de esta máquina? Solo las sesiones locales (no ssh) de la persona. En una máquina
/// sin escritorio (se trabaja por ssh) no hay ninguna y nunca lo está.
fn bloqueada() -> bool {
    let Ok(o) = nucleo::orden("loginctl").args(["list-sessions", "--no-legend"]).output() else { return false };
    let yo = std::env::var("USER").unwrap_or_default();
    String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| {
        let c: Vec<&str> = l.split_whitespace().collect();
        (c.len() > 2 && c[2] == yo).then(|| c[0].to_string())
    }).any(|s| {
        let Ok(o) = nucleo::orden("loginctl").args(["show-session", &s, "-p", "Type", "-p", "Remote", "-p", "LockedHint"]).output() else { return false };
        let t = String::from_utf8_lossy(&o.stdout);
        (t.contains("Type=x11") || t.contains("Type=wayland")) && t.contains("Remote=no") && t.contains("LockedHint=yes")
    })
}

impl Desatendido {
    pub fn estado(&self, e: &Estado) -> Value {
        let mut i = self.i.lock().unwrap();
        i.cargar(e);
        i.publico()
    }

    pub fn activo(&self, e: &Estado) -> bool {
        let mut i = self.i.lock().unwrap();
        i.cargar(e);
        i.activo.is_some()
    }

    pub fn tope(&self, e: &Estado) -> f64 {
        let mut i = self.i.lock().unwrap();
        i.cargar(e);
        i.ajustes["tope"].as_f64().unwrap_or(TOPE)
    }

    /// Se ha tocado PactoCode desde el ordenador.
    pub fn actividad(&self, e: &Estado) {
        let volver = {
            let mut i = self.i.lock().unwrap();
            i.cargar(e);
            i.actividad = ts();
            matches!(&i.activo, Some((m, _)) if m == "inactividad")
        };
        if volver {
            self.mirar(e, false);
        }
    }

    /// La persona lo enciende o lo apaga a mano (`por`: "ordenador" o el nombre del aparato).
    pub fn forzar(&self, e: &Estado, encendido: bool, por: &str) {
        {
            let mut i = self.i.lock().unwrap();
            i.cargar(e);
            i.manual = Some((encendido, por.to_string()));
            // Apagarlo a mano es estar delante.
            if !encendido {
                i.actividad = ts();
            }
        }
        self.mirar(e, false);
    }

    pub fn ajustar(&self, e: &Estado, a: &Value) -> Value {
        {
            let mut i = self.i.lock().unwrap();
            i.cargar(e);
            let mut n = i.ajustes.clone();
            for k in ["minutos", "tope", "horario"] {
                if !a[k].is_null() {
                    n[k] = a[k].clone();
                }
            }
            i.ajustes = con_defecto(&n);
            i.guardar(e);
        }
        self.mirar(e, false);
        self.estado(e)
    }

    /// Una petición que no se reparte por el tope.
    pub fn retener(&self, id: u64) {
        self.i.lock().unwrap().retenidas.insert(id);
    }

    /// Lo que decidió la lista blanca: `tipo` "permitido", "negado" o "parado"; de los dos últimos se guarda qué fue
    /// (los 30 más recientes), del primero solo cuántos.
    pub fn anotar_permiso(&self, tipo: &str, que: Value) {
        let mut i = self.i.lock().unwrap();
        if i.activo.is_none() {
            return;
        }
        if !i.permisos.is_object() {
            i.permisos = vacios();
        }
        if tipo == "permitido" {
            let n = i.permisos["permitidos"].as_u64().unwrap_or(0);
            i.permisos["permitidos"] = json!(n + 1);
            return;
        }
        let k = if tipo == "negado" { "negados" } else { "parados" };
        if let Some(l) = i.permisos[k].as_array_mut() {
            l.push(que);
            if l.len() > 30 {
                l.remove(0);
            }
        }
    }

    /// Recalcula si está encendido y por qué. `sistema`: mirar también el bloqueo y la hora (lo hace el hilo, cada 20 s).
    pub fn mirar(&self, e: &Estado, sistema: bool) {
        // El bloqueo y la hora cuestan órdenes del sistema: solo los mira el hilo. Las demás llamadas usan lo último que
        // vio (Interno::visto), para no apagar ni encender por no haber mirado.
        let visto = sistema.then(|| (bloqueada(), ahora_local()));
        let cambio = {
            let mut i = self.i.lock().unwrap();
            i.cargar(e);
            let visto = visto.map(|(bloq, hora)| (bloq, hora.is_some_and(|(d, m)| en_horario(&i.ajustes["horario"], d, m))));
            let cambio = i.recalcular(visto, ts());
            if cambio {
                i.guardar(e);
            }
            cambio.then(|| i.publico())
        };
        if let Some(v) = cambio {
            e.emitir("desatendido", &v);
        }
    }
}

fn vacios() -> Value {
    json!({"permitidos": 0, "negados": [], "parados": []})
}

/// Cada 20 s: el bloqueo de la sesión, la inactividad y el horario.
pub fn vigilar(e: std::sync::Arc<Estado>) {
    std::thread::spawn(move || loop {
        e.desatendido.mirar(&e, true);
        std::thread::sleep(std::time::Duration::from_secs(20));
    });
}

/// ¿Puede la consola de esta cuenta recibir trabajo nuevo en desatendido? Solo si su cuenta tiene datos de uso y la
/// ventana de 5 horas va por debajo del tope. Devuelve por qué no, si no puede.
pub fn sin_margen(uso: &Value, cuenta: &str, tope: f64) -> Option<String> {
    let g = uso.as_array().into_iter().flatten().find(|g| g["carpetas"].as_array().is_some_and(|l| l.iter().any(|c| c == cuenta)));
    let Some(g) = g else { return Some(format!("la cuenta {cuenta} no tiene datos de uso")) };
    match g["cinco_h"]["uso"].as_f64() {
        None => Some(format!("la cuenta {} no tiene datos de uso", g["correo"].as_str().unwrap_or(cuenta))),
        Some(u) if u >= tope => Some(format!("la cuenta {} va al {u:.0} % de sus 5 horas (tope {tope:.0} %)", g["correo"].as_str().unwrap_or(cuenta))),
        _ => None,
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn franjas_del_horario() {
        let h = json!([{"dias": [1, 2, 3, 4, 5], "desde": "09:00", "hasta": "14:00"}, {"desde": "23:00", "hasta": "07:30"}]);
        assert!(en_horario(&h, 1, 9 * 60));
        assert!(!en_horario(&h, 1, 14 * 60));
        assert!(!en_horario(&h, 6, 10 * 60));
        // La de noche, todos los días, pasando de medianoche.
        assert!(en_horario(&h, 6, 23 * 60 + 30));
        assert!(en_horario(&h, 7, 7 * 60));
        assert!(!en_horario(&h, 7, 8 * 60));
        let solo_viernes = json!([{"dias": [5], "desde": "22:00", "hasta": "02:00"}]);
        assert!(en_horario(&solo_viernes, 6, 60));
        assert!(!en_horario(&solo_viernes, 5, 60));
        assert!(!en_horario(&json!([]), 1, 600));
    }

    fn interno() -> Interno {
        Interno { cargado: true, ajustes: con_defecto(&json!({})), actividad: 1_000, ..Default::default() }
    }

    #[test]
    fn apagado_a_mano_con_la_pantalla_bloqueada_no_vuelve_solo() {
        let mut i = interno();
        // El hilo ve la pantalla bloqueada: se enciende.
        i.recalcular(Some((true, false)), 1_010);
        assert_eq!(i.activo.as_ref().map(|x| x.0.as_str()), Some("bloqueo"));
        // Desde el móvil se apaga (una llamada que no mira el sistema): se apaga y no se olvida que fue a mano.
        i.manual = Some((false, "móvil".into()));
        i.actividad = 1_020;
        i.recalcular(None, 1_020);
        assert!(i.activo.is_none());
        assert!(i.manual.is_some(), "con la pantalla aún bloqueada, lo apagado a mano sigue");
        // El hilo vuelve a ver la pantalla bloqueada: sigue apagado.
        i.recalcular(Some((true, false)), 1_040);
        assert!(i.activo.is_none());
        // Al desbloquear se acaba la causa y se olvida lo de a mano.
        i.recalcular(Some((false, false)), 1_060);
        assert!(i.activo.is_none() && i.manual.is_none());
    }

    #[test]
    fn apagado_a_mano_en_el_horario_aguanta_otras_llamadas() {
        let mut i = interno();
        i.recalcular(Some((false, true)), 1_010);
        assert_eq!(i.activo.as_ref().map(|x| x.0.as_str()), Some("horario"));
        i.manual = Some((false, "ordenador".into()));
        i.recalcular(None, 1_020);
        assert!(i.activo.is_none());
        // Otra llamada sin mirar el sistema (guardar ajustes, por ejemplo) no borra lo de a mano.
        i.recalcular(None, 1_030);
        assert!(i.manual.is_some());
        i.recalcular(Some((false, true)), 1_040);
        assert!(i.activo.is_none(), "dentro de la franja, sigue apagado");
        i.recalcular(Some((false, false)), 1_060);
        assert!(i.manual.is_none());
    }

    #[test]
    fn margen_de_la_cuenta() {
        let uso = json!([{"correo": "a@b", "carpetas": ["desarrollo"], "cinco_h": {"uso": 85.0}},
                         {"correo": "c@d", "carpetas": ["otra"], "cinco_h": {"uso": 12.0}},
                         {"correo": "e@f", "carpetas": ["vacia"], "cinco_h": null}]);
        assert!(sin_margen(&uso, "desarrollo", 80.0).unwrap().contains("85 %"));
        assert_eq!(sin_margen(&uso, "otra", 80.0), None);
        assert!(sin_margen(&uso, "vacia", 80.0).unwrap().contains("no tiene datos"));
        assert!(sin_margen(&uso, "nadie", 80.0).is_some());
    }
}
