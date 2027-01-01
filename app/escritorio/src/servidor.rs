//! Sirve la interfaz en http://127.0.0.1:<puerto>/ y la mantiene al día: vigila `modelos/` y avisa a cada página
//! abierta por eventos (SSE). Lo que el usuario mira y decide vuelve aquí, y el MCP lo lee.
//!
//! Solo escucha en 127.0.0.1 y rechaza peticiones con otro Host u Origin.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

const PLANTILLA: &str = include_str!("../../../plantilla.html");

pub struct Estado {
    pub base: PathBuf,
    pub datos: PathBuf,
    pub puerto: u16,
    pub peticiones: Mutex<Vec<Value>>,
    siguiente: std::sync::atomic::AtomicU64,
    pub modelos: Mutex<Map<String, Value>>,
    pub errores: Mutex<nucleo::Errores>,
    pub seleccion: Mutex<Value>,
    pub decisiones: Mutex<Map<String, Value>>,
    /// Por sistema, lo que la persona vio la última vez (piezas, problemas y cambios): da "Desde tu última visita".
    pub visto: Mutex<Map<String, Value>>,
    pub remoto: AtomicBool,
    pub aparatos: crate::aparatos::Aparatos,
    pub terminales: crate::terminal::Terminales,
    /// Las consolas que te necesitan (esperan permiso o respuesta, o han terminado): número → aviso. No se guarda.
    pub avisos: Mutex<HashMap<u64, Value>>,
    /// El último aviso de cada consola (espera, termina, sigue), aunque la persona ya lo haya quitado: dice si su
    /// agente trabaja o espera cuando el agente no lo dice por sí mismo (`terminal::estado_consola`).
    pub eventos: Mutex<HashMap<u64, String>>,
    /// Las sesiones de Claude conectadas por MCP: proceso de Claude -> (último latido, carpeta).
    pub latidos: Mutex<HashMap<u32, (u64, String)>>,
    /// La bandeja de avisos: lo que los agentes te han señalado (senalar y las respuestas a peticiones), de todos los
    /// proyectos, con leído o no. Se guarda en estado.json; los 200 últimos.
    pub senales: Mutex<Vec<Value>>,
    siguiente_senal: std::sync::atomic::AtomicU64,
    tx: broadcast::Sender<(String, String)>,
}

/// Segundos desde 1970: la página lo enseña en la hora local de quien mira, con el día ("ayer 00:09").
pub fn ts() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn hora() -> String {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3600, s / 60 % 60, s % 60)
}

impl Estado {
    pub fn nuevo(base: PathBuf, datos: PathBuf, puerto: u16) -> Arc<Self> {
        let _ = std::fs::create_dir_all(datos.join("modelos"));
        // Las decisiones y las peticiones sobreviven a cerrar PactoCode: viven en estado.json, en la carpeta de datos.
        let guardado: Value = std::fs::read_to_string(datos.join("estado.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        let peticiones: Vec<Value> = guardado["peticiones"].as_array().cloned().unwrap_or_default();
        let decisiones: Map<String, Value> = guardado["decisiones"].as_object().cloned().unwrap_or_default();
        let visto: Map<String, Value> = guardado["visto"].as_object().cloned().unwrap_or_default();
        let siguiente = peticiones.iter().filter_map(|p| p["id"].as_u64()).max().unwrap_or(0) + 1;
        let senales: Vec<Value> = guardado["senales"].as_array().cloned().unwrap_or_default();
        let siguiente_senal = guardado["siguiente_senal"].as_u64()
            .max(senales.iter().filter_map(|s| s["id"].as_u64()).max().map(|n| n + 1)).unwrap_or(1);
        Arc::new(Estado {
            base,
            datos,
            puerto,
            peticiones: Mutex::new(peticiones),
            siguiente: std::sync::atomic::AtomicU64::new(siguiente),
            modelos: Mutex::default(),
            errores: Mutex::default(),
            seleccion: Mutex::new(Value::Null),
            decisiones: Mutex::new(decisiones),
            aparatos: Default::default(),
            terminales: Default::default(),
            avisos: Default::default(),
            eventos: Default::default(),
            latidos: Default::default(),
            visto: Mutex::new(visto),
            remoto: AtomicBool::new(false),
            senales: Mutex::new(senales),
            siguiente_senal: std::sync::atomic::AtomicU64::new(siguiente_senal),
            tx: broadcast::channel(256).0,
        })
    }

    /// Donde se guardan los proyectos que abre la persona.
    /// La carpeta de las consolas y peticiones de PactoCode mismo: la del repositorio de Pacto si corre desde su
    /// código; instalado, la carpeta personal.
    pub fn carpeta_propia(&self) -> PathBuf {
        match self.base.parent() {
            Some(p) if self.base.join("app/Cargo.toml").is_file() => p.to_path_buf(),
            _ => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| self.base.clone()),
        }
    }

    pub fn carpeta(&self) -> PathBuf {
        self.datos.join("modelos")
    }

    /// Los avisos de las consolas que siguen abiertas, del más antiguo al más nuevo. Un aviso es de una consola concreta
    /// (su número y su proceso): si el proceso de las consolas se reinicia, las reabiertas pueden repetir número, y el
    /// aviso de antes no debe llevar a otra consola ni quedarse en "Te necesita" sin llevar a ninguna.
    pub fn avisos(&self) -> Value {
        let lista = self.terminales.lista();
        let vivas: Vec<(u64, Value)> = lista.as_array().map(|l| l.iter().filter(|t| t["viva"] == true).filter_map(|t| Some((t["id"].as_u64()?, t["pid"].clone()))).collect()).unwrap_or_default();
        let mut a = self.avisos.lock().unwrap();
        // Sin lista (el proceso de las consolas aún no contesta) no se tira nada: vuelve a mirarse cuando conteste.
        a.retain(|id, x| vivas.is_empty() || vivas.iter().any(|(i, pid)| i == id && (x["pid"].is_null() || &x["pid"] == pid)));
        let mut v: Vec<Value> = a.values().cloned().collect();
        // Con el nombre y el proyecto de ahora: la pestaña pudo cambiar de los dos desde que avisó.
        for x in v.iter_mut() {
            if let Some(t) = lista.as_array().into_iter().flatten().find(|t| t["id"] == x["id"]) {
                x["titulo"] = json!(crate::terminal::etiqueta(t));
                x["sis"] = t["sis"].clone();
            }
        }
        v.sort_by_key(|x| x["t"].as_u64().unwrap_or(0));
        json!(v)
    }

    pub fn quitar_aviso(&self, id: u64) {
        if self.avisos.lock().unwrap().remove(&id).is_some() {
            self.emitir("avisos", &self.avisos());
        }
    }

    /// Lo que manda el gancho de Claude Code de una consola (`pactocode-aviso.sh`): `espera` (pide permiso o lleva
    /// rato esperando), `termina` (acabó su turno) o `sigue` (le han escrito: el aviso se quita). La consola se
    /// reconoce por su fichero de la barra de estado (`PACTOCODE_BARRA`), que es suyo.
    pub fn ultimo_evento(&self, id: u64) -> Option<String> {
        self.eventos.lock().unwrap().get(&id).cloned()
    }

    /// La consola de ese fichero de la barra de estado (`PACTOCODE_BARRA`), si es de este PactoCode.
    pub fn consola_de_barra(&self, barra: &str) -> Option<u64> {
        if barra.is_empty() {
            return None;
        }
        std::fs::read_dir(self.datos.join("barras")).ok()?.flatten().find_map(|d| {
            let n = d.file_name().to_string_lossy().into_owned();
            let id = n.strip_prefix('c')?.strip_suffix(".json")?.parse::<u64>().ok()?;
            (std::fs::read_link(d.path()).ok()?.to_string_lossy() == barra).then_some(id)
        })
    }

    pub fn aviso(&self, barra: &str, evento: &str, mensaje: &str, sesion: &str) -> Result<(), String> {
        let id = self.consola_de_barra(barra).ok_or("Esa consola no es de este PactoCode.")?;
        if !["espera", "termina", "sigue"].contains(&evento) {
            return Err("Evento desconocido.".into());
        }
        self.eventos.lock().unwrap().insert(id, evento.to_string());
        // La sesión que dicen los ganchos, en la ficha de la consola: así se reabre con ella tras un apagón aunque el
        // agente no pinte barra de estado (Codex, Gemini). La de Claude Code la reescribe su barra con lo mismo.
        if crate::agente::sesion_valida(sesion) {
            let f = std::path::Path::new(barra);
            let mut v: Value = std::fs::read_to_string(f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
            if v.is_object() && v["sesion"] != sesion {
                v["sesion"] = json!(sesion);
                let _ = std::fs::write(f, v.to_string());
            }
        }
        if evento == "sigue" {
            self.quitar_aviso(id);
            return Ok(());
        }
        let que = match evento {
            "termina" => "ha terminado su turno".to_string(),
            _ if mensaje.contains("permission") => format!("pide permiso: {mensaje}"),
            _ if mensaje.contains("waiting for your input") => "lleva un rato esperando tu respuesta".to_string(),
            _ => if mensaje.is_empty() { "te espera".to_string() } else { mensaje.to_string() },
        };
        // Un "termina" no tapa un permiso pendiente de la misma consola.
        if evento == "termina" && self.avisos.lock().unwrap().get(&id).is_some_and(|x| x["evento"] == "espera" && x["que"].as_str().is_some_and(|q| q.starts_with("pide permiso"))) {
            return Ok(());
        }
        self.poner_aviso(id, evento, &que);
        Ok(())
    }

    /// Pone (o cambia) el aviso de una consola.
    pub fn poner_aviso(&self, id: u64, evento: &str, que: &str) {
        let t = self.terminales.lista().as_array().and_then(|l| l.iter().find(|x| x["id"].as_u64() == Some(id)).cloned()).unwrap_or(Value::Null);
        self.avisos.lock().unwrap().insert(id, json!({"id": id, "evento": evento, "que": que, "t": ts(), "hora": hora(),
            "titulo": t["titulo"], "sis": t["sis"], "cwd": t["cwd"], "pid": t["pid"]}));
        self.emitir("avisos", &self.avisos());
    }

    /// Todas las carpetas con modelos: los ejemplos de PactoCode y los proyectos abiertos.
    pub fn carpetas(&self) -> Vec<PathBuf> {
        vec![self.base.join("modelos"), self.carpeta()]
    }

    pub fn ficheros(&self) -> Vec<PathBuf> {
        self.carpetas().iter().flat_map(|c| nucleo::ficheros(c)).collect()
    }

    pub fn pedir(&self, mut p: Value) -> u64 {
        // Lo mismo ya pedido y sin hacer (mismo sistema y mismo botón, `ref`): no se duplica, aunque se pida desde
        // otra ventana o desde el móvil. Se devuelve la que ya hay.
        if let Some(r) = p["ref"].as_str().filter(|r| !r.is_empty()) {
            let ps = self.peticiones.lock().unwrap();
            if let Some(x) = ps.iter().find(|x| x["estado"] == "pendiente" && x["ref"].as_str() == Some(r) && x["sis"] == p["sis"]) {
                return x["id"].as_u64().unwrap_or(0);
            }
        }
        let n = self.siguiente.fetch_add(1, Ordering::Relaxed);
        p["id"] = json!(n);
        p["estado"] = json!("pendiente");
        // La carpeta del proyecto: el canal se la lleva a la sesión de Claude que trabaja ahí, no a todas.
        if let Some(c) = p["sis"].as_str().and_then(|s| self.modelos.lock().unwrap().get(s)?["sistema"]["fuente"]["ruta"].as_str().map(String::from)) {
            p["carpeta"] = json!(c);
        }
        p["hora"] = json!(hora());
        p["ts"] = json!(ts());
        self.peticiones.lock().unwrap().push(p.clone());
        self.guardar_estado();
        self.emitir("peticiones", &json!(*self.peticiones.lock().unwrap()));
        n
    }

    /// Apunta como hecha, sin pasar por ningún agente, una petición que ya estaba hecha (ya_hecho.rs): queda en
    /// Peticiones con la respuesta de PactoCode, y el botón deja de decir "Solicitado".
    pub fn ya_hecha(&self, mut p: Value, respuesta: &str) -> u64 {
        let n = self.siguiente.fetch_add(1, Ordering::Relaxed);
        p["id"] = json!(n);
        p["estado"] = json!("hecha");
        p["sin_agente"] = json!(true);
        p["respuesta"] = json!(respuesta);
        p["hora"] = json!(hora());
        p["ts"] = json!(ts());
        p["resuelta"] = json!(hora());
        p["ts_resuelta"] = json!(ts());
        self.peticiones.lock().unwrap().push(p);
        self.guardar_estado();
        self.emitir("peticiones", &json!(*self.peticiones.lock().unwrap()));
        n
    }

    /// Marca una petición como hecha, con la respuesta de Claude, y se la enseña a la persona.
    pub fn resolver(&self, id: u64, respuesta: &str) -> Result<(), String> {
        let sis = {
            let mut ps = self.peticiones.lock().unwrap();
            let p = ps.iter_mut().find(|p| p["id"] == id).ok_or(format!("No hay ninguna petición {id}."))?;
            p["estado"] = json!("hecha");
            p["respuesta"] = json!(respuesta);
            p["resuelta"] = json!(hora());
            p["ts_resuelta"] = json!(ts());
            p["sis"].clone()
        };
        self.guardar_estado();
        self.emitir("peticiones", &json!(*self.peticiones.lock().unwrap()));
        self.senal(json!({"texto": respuesta, "sis": sis, "peticion": id}), None);
        Ok(())
    }

    /// Retira una petición que nadie ha empezado (la persona cambió de idea, o es de un proyecto que ya no abre).
    /// Una que ya tiene Claude no se retira: está trabajando en ella.
    pub fn retirar(&self, id: u64) -> Result<(), String> {
        {
            let mut ps = self.peticiones.lock().unwrap();
            let i = ps.iter().position(|p| p["id"] == id).ok_or(format!("No hay ninguna petición {id}."))?;
            if ps[i]["estado"] != "pendiente" { return Err("Esa petición ya está hecha.".into()); }
            if !ps[i]["recogida"].is_null() { return Err("El agente ya está trabajando en ella; pídele en su consola que la deje.".into()); }
            ps.remove(i);
        }
        self.guardar_estado();
        self.emitir("peticiones", &json!(*self.peticiones.lock().unwrap()));
        Ok(())
    }

    pub fn guardar_estado(&self) {
        let v = json!({"peticiones": *self.peticiones.lock().unwrap(), "decisiones": *self.decisiones.lock().unwrap(), "visto": *self.visto.lock().unwrap(),
            "senales": *self.senales.lock().unwrap(), "siguiente_senal": self.siguiente_senal.load(Ordering::Relaxed)});
        let tmp = self.datos.join("estado.json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&v).unwrap()).is_ok() {
            let _ = std::fs::rename(&tmp, self.datos.join("estado.json"));
        }
    }

    /// El sistema abierto cuya carpeta contiene esta, el más concreto (pacto contiene pactocode: desde
    /// pactocode/app es pactocode). Vacío si ninguno: «Sin proyecto». Nunca el que la persona está mirando.
    pub fn sistema_de_carpeta(&self, carpeta: &Path) -> String {
        let c = carpeta.canonicalize().unwrap_or_else(|_| carpeta.to_path_buf());
        self.modelos.lock().unwrap().iter()
            .filter_map(|(id, m)| {
                let r = m["sistema"]["fuente"]["ruta"].as_str().filter(|r| !r.is_empty())?;
                let r = Path::new(r).canonicalize().unwrap_or_else(|_| PathBuf::from(r));
                c.starts_with(&r).then(|| (r.components().count(), id.clone()))
            })
            .max().map(|(_, id)| id).unwrap_or_default()
    }

    /// Un aviso de un agente a la bandeja: se le asigna su proyecto (el que dice, si existe; si no, el de la carpeta
    /// de la sesión), se guarda sin leer y se enseña en las pantallas (evento foco: aviso flotante y piezas).
    pub fn senal(&self, mut f: Value, carpeta: Option<&Path>) -> Value {
        if !f.is_object() {
            f = json!({});
        }
        let dicho = f["sis"].as_str().filter(|s| self.modelos.lock().unwrap().contains_key(*s)).map(String::from);
        let sis = dicho.unwrap_or_else(|| carpeta.map(|c| self.sistema_de_carpeta(c)).unwrap_or_default());
        let o = f.as_object_mut().unwrap();
        o.insert("sis".into(), json!(sis));
        o.insert("id".into(), json!(self.siguiente_senal.fetch_add(1, Ordering::Relaxed)));
        o.insert("ts".into(), json!(ts()));
        o.insert("leido".into(), json!(false));
        o.remove("carpeta");
        if let Some(c) = carpeta {
            o.insert("carpeta".into(), json!(c.to_string_lossy()));
        }
        {
            let mut l = self.senales.lock().unwrap();
            l.push(f.clone());
            let sobra = l.len().saturating_sub(200);
            l.drain(..sobra);
        }
        self.guardar_estado();
        self.emitir("foco", &f);
        self.emitir("senales", &self.senales());
        f
    }

    pub fn senales(&self) -> Value {
        json!(*self.senales.lock().unwrap())
    }

    /// Marca leídos los avisos que se dicen (`ids`) o todos los de un proyecto (`sis`, vacío = «Sin proyecto»). No borra.
    pub fn leer(&self, v: &Value) {
        let ids: HashSet<u64> = v["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
        let sis = v["sis"].as_str();
        {
            let mut l = self.senales.lock().unwrap();
            for s in l.iter_mut() {
                if s["id"].as_u64().is_some_and(|i| ids.contains(&i)) || sis.is_some_and(|x| s["sis"].as_str().unwrap_or("") == x) {
                    s["leido"] = json!(true);
                }
            }
        }
        self.guardar_estado();
        self.emitir("senales", &self.senales());
    }

    pub fn remoto(&self) -> bool {
        self.remoto.load(Ordering::Relaxed)
    }

    pub fn emitir(&self, evento: &str, datos: &Value) {
        let _ = self.tx.send((evento.to_string(), datos.to_string()));
    }

    pub fn clientes(&self) -> usize {
        self.tx.receiver_count()
    }

    pub fn estado(&self) -> Value {
        json!({
            "seleccion": *self.seleccion.lock().unwrap(),
            "decisiones": *self.decisiones.lock().unwrap(),
            "visto": *self.visto.lock().unwrap(),
            "errores": *self.errores.lock().unwrap(),
            "peticiones": *self.peticiones.lock().unwrap(),
            "clientes": self.clientes(),
            "conectadas": self.conectadas(),
        })
    }

    /// Las peticiones por hacer. Es lo que pregunta cada sesión de Claude conectada más de una vez por segundo
    /// (`mcp::avisar`): sin las ya hechas ni el resto del estado, que son cientos de KB.
    pub fn pendientes(&self) -> Vec<Value> {
        self.peticiones.lock().unwrap().iter().filter(|p| p["estado"] == "pendiente").cloned().collect()
    }

    /// Las sesiones de Claude que tienen el MCP de PactoCode y han dado señales en los últimos 30 s.
    pub fn conectadas(&self) -> Value {
        let ahora = ts();
        let pids: Vec<u32> = {
            let mut l = self.latidos.lock().unwrap();
            l.retain(|pid, (t, _)| ahora.saturating_sub(*t) < 30 && std::path::Path::new(&format!("/proc/{pid}")).exists());
            l.keys().copied().collect()
        };
        let mut v: Vec<Value> = crate::agentes::sesiones_de(&pids).into_values().collect();
        v.sort_by_key(|x| x["pid"].as_u64());
        json!(v)
    }

    /// ¿Es esta petición de la carpeta en la que trabaja la sesión `pid`? Por el directorio de trabajo del proceso; la
    /// carpeta de la petición, la suya o (las viejas) la del modelo de su sistema. Si no se puede saber, sí.
    fn es_de_su_carpeta(&self, p: &Value, pid: u32) -> bool {
        let Ok(aqui) = std::fs::read_link(format!("/proc/{pid}/cwd")) else { return true };
        let carpeta = p["carpeta"].as_str().map(String::from)
            .or_else(|| p["sis"].as_str().and_then(|s| self.modelos.lock().unwrap().get(s)?["sistema"]["fuente"]["ruta"].as_str().map(String::from)));
        crate::terminal::toca(carpeta.as_deref(), &aqui, Some(&self.carpeta_propia()))
    }

    /// Las peticiones recogidas que nadie va a terminar vuelven a la cola, para que el reparto se las dé a otra consola:
    /// la sesión que las tenía ya no existe, o lleva más de 15 minutos esperando sin cerrarlas (las acabó sin llamar a
    /// resolver_peticion, o solo las miró). Se mira como mucho cada 30 s.
    pub fn soltar_olvidadas(&self) {
        static ULTIMA: Mutex<Option<std::time::Instant>> = Mutex::new(None);
        {
            let mut u = ULTIMA.lock().unwrap();
            if u.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
                return;
            }
            *u = Some(std::time::Instant::now());
        }
        let recogidas: Vec<(u64, u64, f64)> = self.peticiones.lock().unwrap().iter()
            .filter(|p| p["estado"] == "pendiente" && !p["recogida"].is_null())
            .filter_map(|p| Some((p["id"].as_u64()?, p["recogida"]["pid"].as_u64()?, p["recogida"]["ts"].as_f64().unwrap_or(0.0)))).collect();
        if recogidas.is_empty() {
            return;
        }
        let ahora = ts() as f64;
        let pids: Vec<u32> = recogidas.iter().map(|(_, pid, _)| *pid as u32).collect();
        let sesiones = crate::agentes::sesiones_de(&pids);
        let soltar: Vec<u64> = recogidas.into_iter().filter(|(_, pid, t)| {
            match sesiones.get(&(*pid as u32)).and_then(|s| s["estado"].as_str()) {
                None => true,
                Some("esperando") => ahora - t > 900.0,
                Some(_) => false,
            }
        }).map(|(id, _, _)| id).collect();
        // Y las que se quedó una sesión de otra carpeta (antes de que recogida lo mirara): no las va a hacer.
        let ajenas: Vec<u64> = self.peticiones.lock().unwrap().iter()
            .filter(|p| p["estado"] == "pendiente" && p["recogida"]["pid"].as_u64().is_some_and(|pid| !self.es_de_su_carpeta(p, pid as u32)))
            .filter_map(|p| p["id"].as_u64()).collect();
        let soltar: Vec<u64> = soltar.into_iter().chain(ajenas).collect::<HashSet<_>>().into_iter().collect();
        if soltar.is_empty() {
            return;
        }
        {
            let mut ps = self.peticiones.lock().unwrap();
            for p in ps.iter_mut().filter(|p| p["id"].as_u64().is_some_and(|i| soltar.contains(&i))) {
                // Se recuerda quién la tuvo, para decirlo en la pantalla.
                p["soltada"] = json!({"por": p["recogida"]["por"].clone(), "ts": ts()});
                p["recogida"] = Value::Null;
            }
        }
        eprintln!("[pactocode] vuelven a la cola las peticiones {soltar:?}: su sesión ya no está o no las cerró");
        self.guardar_estado();
        self.emitir("peticiones", &json!(*self.peticiones.lock().unwrap()));
    }

    /// Una sesión de Claude ha recogido estas peticiones (las leyó con que_mira_el_usuario o le llegaron por el canal).
    pub fn recogida(&self, ids: &[u64], pid: u32) {
        let por = crate::agentes::sesion_de(pid).and_then(|s| s["nombre"].as_str().map(String::from)).unwrap_or_else(|| "un agente".into());
        let mut cambia = false;
        {
            let mut ps = self.peticiones.lock().unwrap();
            // Solo las de la carpeta donde trabaja esa sesión: una sesión de otro proyecto que solo mira las peticiones
            // (que_mira_el_usuario, también desde un servidor MCP de una versión anterior) no se las queda.
            for p in ps.iter_mut().filter(|p| p["estado"] == "pendiente" && p["id"].as_u64().is_some_and(|i| ids.contains(&i)) && self.es_de_su_carpeta(p, pid)) {
                if p["recogida"]["pid"].as_u64() != Some(pid as u64) {
                    p["recogida"] = json!({"por": por, "pid": pid, "ts": ts()});
                    cambia = true;
                }
            }
        }
        if cambia {
            self.guardar_estado();
            self.emitir("peticiones", &json!(*self.peticiones.lock().unwrap()));
        }
    }

    fn plantilla(&self) -> String {
        std::fs::read_to_string(self.base.join("plantilla.html")).unwrap_or_else(|_| PLANTILLA.to_string())
    }

    /// Vuelve a leer los modelos. Si un fichero tiene errores, se sigue enseñando su última versión buena.
    pub fn recargar(&self, avisar: bool) {
        let (mut nuevos, errores) = nucleo::cargar_varias(&self.carpetas());
        let fuentes: HashSet<String> = self
            .ficheros()
            .iter()
            .filter_map(|f| nucleo::leer(f).ok())
            .filter_map(|v| v["sistema"]["id"].as_str().map(String::from))
            .collect();
        let viejos = {
            let mut m = self.modelos.lock().unwrap();
            let viejos = m.clone();
            // El sistema de agentes no viene de un fichero: lo pone su propio hilo.
            if let Some(a) = viejos.get("agentes") {
                nuevos.insert("agentes".into(), a.clone());
            }
            for (i, v) in &viejos {
                if !nuevos.contains_key(i) && fuentes.contains(i) {
                    nuevos.insert(i.clone(), v.clone());
                }
            }
            *m = nuevos.clone();
            viejos
        };
        *self.errores.lock().unwrap() = errores.clone();
        if !avisar {
            return;
        }
        for (i, m) in &nuevos {
            if viejos.get(i) != Some(m) {
                self.emitir("modelo", m);
            }
        }
        for i in viejos.keys().filter(|i| !nuevos.contains_key(*i)) {
            self.emitir("borrado", &json!({"id": i}));
        }
        if !errores.is_empty() {
            let e = serde_json::to_value(&errores).unwrap();
            eprintln!("[pactocode] errores: {e}");
            self.emitir("errores", &e);
        }
    }
}

fn firma(e: &Estado) -> (Vec<(String, SystemTime)>, Option<SystemTime>) {
    let mut v: Vec<(String, SystemTime)> = e
        .carpetas()
        .iter()
        .filter_map(|c| std::fs::read_dir(c).ok())
        .flat_map(|it| {
            it.filter_map(Result::ok)
                .filter(|d| d.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|d| Some((d.path().to_string_lossy().into_owned(), d.metadata().ok()?.modified().ok()?)))
        })
        .collect();
    v.sort();
    let p = std::fs::metadata(e.base.join("plantilla.html")).and_then(|m| m.modified()).ok();
    (v, p)
}

/// Cada segundo, mira si ha cambiado algún programa Pacto abierto y, si es así, rehace su mapa: así se ve crecer el
/// programa mientras Claude (o la persona) lo escribe.
fn vigilar_pacto(e: Arc<Estado>) {
    std::thread::spawn(move || {
        let mut vistos: HashMap<String, std::time::SystemTime> = HashMap::new();
        loop {
            let pactos: Vec<(String, String)> = e.modelos.lock().unwrap().iter().filter(|(_, m)| m["sistema"]["pacto"] == true)
                .filter_map(|(i, m)| Some((i.clone(), m["sistema"]["fuente"]["ruta"].as_str()?.to_string()))).collect();
            for (id, ruta) in pactos {
                let Ok(t) = std::fs::metadata(&ruta).and_then(|m| m.modified()) else { continue };
                if vistos.insert(id.clone(), t).is_some_and(|antes| antes != t) {
                    if let Err(err) = crate::proyectos::abrir_pacto(&e, std::path::Path::new(&ruta)) {
                        eprintln!("[pactocode] no pude rehacer {id}: {err}");
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Cada 5 segundos, las sesiones de Claude de esta máquina como un sistema más (solo en memoria).
fn vigilar_agentes(e: Arc<Estado>) {
    let mut antes = Value::Null;
    std::thread::spawn(move || loop {
        let c = e.conectadas();
        if c != antes {
            e.emitir("conectadas", &c);
            antes = c;
        }
        // Lo que cambia solo con el reloj (ahora, toca, por_dia y dias de cada cuota) se guarda, para quien pida el
        // modelo, pero no se manda a las pantallas: sin esto, cada 5 s salían unos 20 KB a cada una.
        let m = crate::agentes::modelo();
        let cambia = {
            let mut g = e.modelos.lock().unwrap();
            let cambia = g.get("agentes").map(crate::agentes::sin_reloj) != Some(crate::agentes::sin_reloj(&m));
            g.insert("agentes".into(), m.clone());
            cambia
        };
        if cambia {
            e.emitir("modelo", &m);
        }
        std::thread::sleep(Duration::from_secs(5));
    });
}

/// Avisa en cuanto cambia un modelo o la plantilla: el sistema operativo lo cuenta (inotify en Linux, FSEvents en
/// macOS, ReadDirectoryChanges en Windows), sin preguntar cada poco. Los cambios que llegan juntos (un guardado escribe
/// a un temporal y lo renombra) se agrupan durante 40 ms. Si el sistema no deja vigilar, se pregunta cada 600 ms.
fn vigilar(e: Arc<Estado>) {
    use notify::{RecursiveMode, Watcher};
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let mut w = match notify::recommended_watcher(tx) {
        Ok(w) => w,
        Err(err) => {
            eprintln!("[pactocode] no puedo vigilar ficheros ({err}); pregunto cada 600 ms");
            return sondear(e);
        }
    };
    let mut ok = true;
    for c in e.carpetas().iter().chain(std::iter::once(&e.base)) {
        if c.is_dir() && w.watch(c, RecursiveMode::NonRecursive).is_err() {
            ok = false;
        }
    }
    if !ok {
        return sondear(e);
    }
    std::thread::spawn(move || {
        let _w = w; // vive mientras vive el hilo
        let mut antes = firma(&e);
        while let Ok(primero) = rx.recv() {
            let mut evs = vec![primero];
            while let Ok(x) = rx.recv_timeout(Duration::from_millis(40)) {
                evs.push(x);
            }
            let toca = evs.iter().flatten().flat_map(|ev| ev.paths.iter())
                .any(|p| p.extension().is_some_and(|x| x == "json") || p.file_name().is_some_and(|n| n == "plantilla.html"));
            if !toca {
                continue;
            }
            let ahora = firma(&e);
            if ahora.0 != antes.0 {
                e.recargar(true);
            }
            if ahora.1 != antes.1 {
                e.emitir("recarga", &json!({}));
            }
            antes = ahora;
        }
    });
}

fn sondear(e: Arc<Estado>) {
    std::thread::spawn(move || {
        let mut antes = firma(&e);
        loop {
            std::thread::sleep(Duration::from_millis(600));
            let ahora = firma(&e);
            if ahora.0 != antes.0 {
                e.recargar(true);
            }
            if ahora.1 != antes.1 {
                e.emitir("recarga", &json!({}));
            }
            antes = ahora;
        }
    });
}

fn propia(e: &Estado, h: &HeaderMap) -> bool {
    let propios = [format!("127.0.0.1:{}", e.puerto), format!("localhost:{}", e.puerto)];
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !propios.iter().any(|p| p == host) {
        return false;
    }
    match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        None => true,
        Some(o) => propios.iter().any(|p| o.split("://").nth(1) == Some(p.as_str())),
    }
}

async fn cuenta_get(State(e): State<Arc<Estado>>, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let sis = q.get("sis").cloned().unwrap_or_default();
    let e2 = e.clone();
    sin_cache(Json(tokio::task::spawn_blocking(move || crate::terminal::cuenta(&e2, &sis)).await.unwrap_or_default()))
}

/// Lo último que dejó la barra de estado de Claude Code en cada consola (cuenta, modelo, contexto, uso).
async fn barras(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let e2 = e.clone();
    sin_cache(Json(tokio::task::spawn_blocking(move || crate::terminal::barras(&e2)).await.unwrap_or_default()))
}

/// Lo de `/usage` de cada cuenta de Anthropic de esta máquina (sesión de 5 h y semana), para Inicio.
async fn uso(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    sin_cache(Json(tokio::task::spawn_blocking(crate::agentes::uso_cuentas).await.unwrap_or_default()))
}

/// Leer el correo (GET): cuentas, carpetas, lista, mensaje y buscar. Solo desde este ordenador.
async fn correo(State(e): State<Arc<Estado>>, ruta: axum::http::Uri, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (datos, p, q) = (e.datos.clone(), ruta.path().to_string(), q.0);
    let r = tokio::task::spawn_blocking(move || {
        let g = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
        match p.as_str() {
            "/api/correo/cuentas" => Ok(crate::correo::lista_cuentas(&datos)),
            "/api/correo/carpetas" => crate::correo::carpetas(&datos, g("cuenta")),
            "/api/correo/lista" => crate::correo::lista(&datos, g("cuenta"), g("carpeta"), g("n").parse().unwrap_or(40)),
            "/api/correo/mensaje" => crate::correo::leer(&datos, g("cuenta"), g("carpeta"), g("uid")),
            "/api/correo/buscar" => Ok(crate::correo::buscar(&datos, Some(g("cuenta")).filter(|x| !x.is_empty()), g("q"), Some(g("carpeta")), 50)),
            _ => Err("No hay esa ruta de correo.".into()),
        }
    }).await.unwrap_or_else(|_| Err("Falló el correo.".into()));
    match r {
        Ok(x) => sin_cache(Json(x)),
        Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
    }
}

/// Ajustes → Acerca de: la versión, el commit y la fecha con que se compiló (build.rs) y si es la instalada o una copia
/// de trabajo, con su carpeta.
pub fn version(e: &Estado) -> Value {
    let commit = env!("PACTOCODE_COMMIT");
    let instalado = e.base.canonicalize().ok().zip(crate::instalado().canonicalize().ok()).is_some_and(|(a, b)| a == b);
    json!({"version": env!("CARGO_PKG_VERSION"), "commit": (!commit.is_empty()).then_some(commit),
        "cambios": !env!("PACTOCODE_CAMBIOS").is_empty(), "compilado": env!("PACTOCODE_COMPILADO").parse::<u64>().ok(),
        "instalado": instalado, "ruta": e.base, "ejecutable": std::env::current_exe().ok()})
}

async fn version_api(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    sin_cache(Json(version(&e)))
}

/// Ajustes → Agentes: cada agente instalado, con sus cuentas y si ya tiene puestos los ganchos de PactoCode. Solo desde
/// el ordenador.
async fn conexiones(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let e2 = e.clone();
    sin_cache(Json(tokio::task::spawn_blocking(move || crate::terminal::conexiones(&e2)).await.unwrap_or(Value::Null)))
}

async fn senales(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    sin_cache(Json(e.senales()))
}

async fn avisos(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    sin_cache(Json(e.avisos()))
}

async fn tareas(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let e2 = e.clone();
    sin_cache(Json(tokio::task::spawn_blocking(move || crate::tareas::lista(&e2)).await.unwrap_or_default()))
}

/// "Ciérralo": abre Claude Code en la raíz de un repositorio con trabajo sin cerrar, con el encargo de revisarlo y
/// proponer cómo cerrarlo (nucleo::pendiente::encargo). Solo vale una raíz que hoy tenga algo pendiente: lo que llega
/// de la página no elige carpetas a su antojo.
fn cerrar_pendiente(e: &Arc<Estado>, raiz: &str) -> Result<Value, String> {
    let modelos: Vec<Value> = e.modelos.lock().unwrap().values().cloned().collect();
    let p = crate::github::sin_pr(nucleo::pendiente::todos(&modelos)).into_iter().find(|p| p["raiz"].as_str() == Some(raiz))
        .ok_or("Ese repositorio ya no tiene nada sin cerrar.")?;
    let sis = p["sistema"].as_str().unwrap_or("").to_string();
    let c = crate::terminal::abrir_en(e, &sis, "agente", Some(PathBuf::from(raiz)), Some("Ciérralo".into()), Some(nucleo::pendiente::encargo(&p)))?;
    if let Some(id) = c["id"].as_u64() {
        e.poner_aviso(id, "espera", "te propondrá cómo cerrar lo pendiente: los commits, tras tu visto bueno");
    }
    Ok(c)
}

/// Trabajo sin cerrar en los repositorios de todos los sistemas: cambios sin commit, commits sin subir, ramas que no
/// están en GitHub, ramas subidas sin PR y git stash (nucleo::pendiente y github::sin_pr). Solo lee git y GitHub.
async fn pendiente(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let modelos: Vec<Value> = e.modelos.lock().unwrap().values().cloned().collect();
    sin_cache(Json(tokio::task::spawn_blocking(move || json!(crate::github::sin_pr(nucleo::pendiente::todos(&modelos)))).await.unwrap_or_default()))
}

/// Lo abierto en cada proyecto (abierto.rs): cada rama con su carpeta, su PR y quién trabaja en ella.
async fn abierto(State(e): State<Arc<Estado>>, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let fresco = q.contains_key("fresco");
    sin_cache(Json(tokio::task::spawn_blocking(move || crate::abierto::lista(&e, fresco)).await.unwrap_or_default()))
}

async fn terminales(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    sin_cache(Json(e.terminales.lista()))
}

/// El WebSocket de una consola. Más estricto que el resto: el Origin es obligatorio y ha de ser PactoCode, porque
/// los navegadores no aplican la política de mismo origen a los WebSocket.
async fn terminal_ws(State(e): State<Arc<Estado>>, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>,
                     ws: axum::extract::ws::WebSocketUpgrade) -> Response {
    if !propia(&e, &h) || !h.contains_key(header::ORIGIN) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(id) = q.get("id").and_then(|i| i.parse::<u64>().ok()) else { return StatusCode::NOT_FOUND.into_response() };
    let e2 = e.clone();
    if !tokio::task::spawn_blocking(move || crate::terminal::existe(&e2, id)).await.unwrap_or(false) {
        return StatusCode::NOT_FOUND.into_response();
    }
    ws.on_upgrade(move |s| crate::terminal::conectar(e, id, s))
}

/// Una imagen pegada en una consola (Ctrl+V con una captura). Claude Code la buscaría en el portapapeles de esta
/// máquina, que no es el de la persona si mira PactoCode desde otro ordenador por un túnel: la página la manda aquí,
/// se guarda en la carpeta de datos y su ruta se escribe en la consola, como al arrastrar un fichero.
async fn terminal_imagen(State(e): State<Arc<Estado>>, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>, cuerpo: Bytes) -> Response {
    if !propia(&e, &h) || !h.contains_key(header::ORIGIN) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let ext = match h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("") {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response(),
    };
    let Some(id) = q.get("id").and_then(|i| i.parse::<u64>().ok()) else { return StatusCode::NOT_FOUND.into_response() };
    let r = tokio::task::spawn_blocking(move || crate::terminal::pegar_imagen(&e, id, ext, &cuerpo)).await
        .unwrap_or_else(|_| Err("Falló al guardar la imagen.".into()));
    match r {
        Ok(ruta) => sin_cache(Json(json!({"ruta": ruta}))),
        Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
    }
}

/// La imagen cuya ruta ha salido escrita en una consola (una captura que hizo el agente), para enseñarla allí mismo.
/// Solo desde el ordenador y desde la propia página: otra web no puede pedirla ni con un `<img>`.
async fn terminal_ver_imagen(State(e): State<Arc<Estado>>, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>) -> Response {
    let de_fuera = h.get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_some_and(|v| v != "same-origin" && v != "none");
    if !propia(&e, &h) || de_fuera || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let ruta = q.get("ruta").cloned().unwrap_or_default();
    match tokio::task::spawn_blocking(move || crate::terminal::imagen_de(&ruta)).await {
        Ok(Some((datos, tipo, fecha))) => ([
            (header::CONTENT_TYPE, tipo.to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::CACHE_CONTROL, "no-store".into()),
            (header::ETAG, format!("\"{fecha}\"")),
        ], datos).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Las imágenes que la persona pegó en una consola: el número que enseña Claude Code y su fichero.
async fn terminal_pegadas(State(e): State<Arc<Estado>>, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>) -> Response {
    let de_fuera = h.get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_some_and(|v| v != "same-origin" && v != "none");
    if !propia(&e, &h) || de_fuera || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let id = q.get("id").and_then(|x| x.parse().ok()).unwrap_or(0);
    match tokio::task::spawn_blocking(move || crate::terminal::pegadas(&e, id)).await {
        Ok(v) => sin_cache(Json(v)),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn sin_cache(r: impl IntoResponse) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], r).into_response()
}

async fn raiz(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    sin_cache(Html(nucleo::pagina(&e.plantilla(), None)))
}

/// Para instalar la página en el móvil (PWA): nombre, colores e iconos. Arranca en Inicio.
async fn manifiesto() -> Response {
    let m = json!({"name": "PactoCode", "short_name": "PactoCode", "start_url": "/#inicio", "scope": "/", "display": "standalone",
        "background_color": "#f4f6fc", "theme_color": "#1d4ed8", "lang": "es",
        "icons": [{"src": "/icono-192.png", "sizes": "192x192", "type": "image/png"}, {"src": "/icono-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable"}]});
    ([(header::CONTENT_TYPE, "application/manifest+json")], m.to_string()).into_response()
}
async fn icono192() -> Response { ([(header::CONTENT_TYPE, "image/png")], &include_bytes!("../icons/movil-192.png")[..]).into_response() }
async fn icono512() -> Response { ([(header::CONTENT_TYPE, "image/png")], &include_bytes!("../icons/movil-512.png")[..]).into_response() }

async fn modelos(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let m = Value::Object(e.modelos.lock().unwrap().clone());
    sin_cache(Json(m))
}

async fn estado(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut v = e.estado();
    // Por qué puerta mira: la página del móvil no enseña lo que solo se hace desde el ordenador.
    v["puerta"] = json!(if h.contains_key("x-pactocode-aparato") { "aparato" } else { "ordenador" });
    if !h.contains_key("x-pactocode-aparato") {
        v["aparatos"] = crate::aparatos::publica(&crate::aparatos::lista(&e));
        v["puerta_aparatos"] = json!(std::env::var("PACTOCODE_REMOTO").ok());
        // Los sistemas cuya carpeta no está en esta máquina (abiertos en otra, o movidos): en ellos no se abren
        // consolas, y la página lo dice en vez de ofrecer un botón que no puede funcionar.
        let sin: Vec<String> = e.modelos.lock().unwrap().iter()
            .filter(|(_, m)| m["sistema"]["fuente"]["ruta"].as_str().is_some_and(|r| !std::path::Path::new(r).exists()))
            .map(|(id, _)| id.clone()).collect();
        v["sin_carpeta"] = json!(sin);
    }
    sin_cache(Json(v))
}

async fn pendientes(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    sin_cache(Json(json!({"peticiones": e.pendientes()})))
}

async fn sugerencias(State(e): State<Arc<Estado>>, h: HeaderMap, q: axum::extract::Query<HashMap<String, String>>) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (e2, dir) = (e.clone(), q.get("dir").cloned());
    match tokio::task::spawn_blocking(move || crate::proyectos::sugerencias(&e2, dir.as_deref())).await {
        Ok(v) => sin_cache(Json(v)),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Una captura de pantalla de un sistema: vive en la carpeta "capturas" junto a su modelo.
async fn captura(State(e): State<Arc<Estado>>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (Some(sis), Some(f)) = (q.get("sis"), q.get("f")) else { return StatusCode::BAD_REQUEST.into_response() };
    if f.is_empty() || f.starts_with('.') || !f.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(ruta) = crate::proyectos::carpeta_de(&e, sis).map(|d| d.join("capturas").join(f)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let tipo = match f.rsplit('.').next() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    match tokio::fs::read(&ruta).await {
        Ok(b) => ([(axum::http::header::CONTENT_TYPE, tipo), (axum::http::header::CACHE_CONTROL, "no-cache")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// ¿Sigue valiendo el mapa de un sistema? Qué citas ya no existen y qué ficheros citados cambiaron desde su commit.
async fn frescura(State(e): State<Arc<Estado>>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(m) = q.get("sis").and_then(|s| e.modelos.lock().unwrap().get(s).cloned()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let sis = q.get("sis").cloned().unwrap_or_default();
    let e2 = e.clone();
    match tokio::task::spawn_blocking(move || {
        let hecho = crate::mcp::fuente(&e2, &sis).ok().and_then(|f| std::fs::metadata(f).and_then(|x| x.modified()).ok());
        nucleo::frescura::frescura(&m, hecho)
    }).await {
        Ok(Some(mut f)) => {
            f["aviso"] = json!(nucleo::frescura::aviso(&f));
            sin_cache(Json(f))
        }
        Ok(None) => sin_cache(Json(json!(null))),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn mapa_ia(State(e): State<Arc<Estado>>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(m) = q.get("sis").and_then(|s| e.modelos.lock().unwrap().get(s).cloned()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let pedido: Option<u64> = q.get("nivel").and_then(|n| n.parse().ok());
    let sis = q.get("sis").cloned().unwrap_or_default();
    let e2 = e.clone();
    let r = tokio::task::spawn_blocking(move || {
        // Sin nivel, el mismo que recibe Claude con la herramienta mapa.
        let nivel = pedido.unwrap_or_else(|| nucleo::mapa::nivel_util(&m)).clamp(1, 3);
        let mut texto = nucleo::mapa::mapa(&m, nivel, None);
        let (ficheros, tokens_ficheros) = nucleo::mapa::tokens_de_ficheros(&m).unwrap_or((0, 0));
        // Los mismos avisos que recibe Claude (mcp.rs, mapa): si el mapa puede estar viejo o la copia va por detrás.
        let hecho = crate::mcp::fuente(&e2, &sis).ok().and_then(|f| std::fs::metadata(f).and_then(|x| x.modified()).ok());
        let mut avisos = Vec::new();
        if let Some(av) = nucleo::frescura::frescura(&m, hecho).as_ref().and_then(nucleo::frescura::aviso) {
            avisos.push(av);
        }
        if let Some(av) = m["sistema"]["fuente"]["ruta"].as_str().and_then(|r| nucleo::frescura::aviso_detras(std::path::Path::new(r))) {
            avisos.push(av);
        }
        for av in avisos.iter().rev() {
            texto = match texto.split_once('\n') { Some((t, r)) => format!("{t}\n{av}\n{r}"), None => format!("{texto}\n{av}") };
        }
        json!({"tokens": texto.len() / 4, "texto": texto, "ficheros": ficheros, "tokens_ficheros": tokens_ficheros, "nivel": nivel, "avisos": avisos})
    }).await;
    match r {
        Ok(v) => sin_cache(Json(v)),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn github_pr(State(e): State<Arc<Estado>>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let sis = q.get("sis").cloned().unwrap_or_default();
    let (Some(repo), Some(n)) = (q.get("repo").cloned(), q.get("n").and_then(|n| n.parse::<u64>().ok())) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(m) = e.modelos.lock().unwrap().get(&sis).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(ruta) = m["sistema"]["fuente"]["ruta"].as_str().map(String::from) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::task::spawn_blocking(move || crate::github::pr(std::path::Path::new(&ruta), &m, &repo, n)).await {
        Ok(Ok(v)) => sin_cache(Json(v)),
        Ok(Err(err)) => sin_cache(Json(json!({"error": err}))),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Unas líneas de código alrededor de una cita del modelo (solo lo citado, dentro del sistema, con secretos tapados).
/// El modo Ficheros: el árbol (`/api/ficheros`), un fichero entero (`/leer`) y los bytes de una imagen (`/crudo`). Solo
/// lectura y solo dentro de las carpetas del proyecto (nucleo::ficheros).
async fn ficheros(State(e): State<Arc<Estado>>, h: HeaderMap, ruta: axum::http::Uri, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (sis, r) = (q.get("sis").cloned().unwrap_or_default(), q.get("ruta").cloned().unwrap_or_default());
    let Some(m) = e.modelos.lock().unwrap().get(&sis).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let que = ruta.path().to_string();
    if que == "/api/ficheros/crudo" {
        return match tokio::task::spawn_blocking(move || nucleo::ficheros::crudo(&m, &r)).await {
            Ok(Ok((b, tipo))) => {
                let mut res = (StatusCode::OK, b).into_response();
                let hs = res.headers_mut();
                hs.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(tipo));
                hs.insert("x-content-type-options", header::HeaderValue::from_static("nosniff"));
                hs.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; script-src 'none'"));
                hs.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
                res
            }
            Ok(Err(err)) => (StatusCode::NOT_FOUND, err).into_response(),
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
    }
    let v = tokio::task::spawn_blocking(move || if que == "/api/ficheros/leer" { nucleo::ficheros::leer(&m, &r) } else { Ok(nucleo::ficheros::arbol(&m)) }).await;
    match v {
        Ok(Ok(v)) => sin_cache(Json(v)),
        Ok(Err(err)) => sin_cache(Json(json!({"error": err}))),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// El editor elegido en esta máquina y los que hay instalados.
async fn editor(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) || h.contains_key("x-pactocode-aparato") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let datos = e.datos.clone();
    sin_cache(Json(tokio::task::spawn_blocking(move || crate::editor::elegido(&datos)).await.unwrap_or_default()))
}

async fn fragmento(State(e): State<Arc<Estado>>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (sis, ruta) = (q.get("sis").cloned().unwrap_or_default(), q.get("ruta").cloned().unwrap_or_default());
    let linea = q.get("linea").and_then(|l| l.parse::<usize>().ok()).unwrap_or(1);
    let Some(m) = e.modelos.lock().unwrap().get(&sis).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::task::spawn_blocking(move || nucleo::fragmento::fragmento(&m, &ruta, linea)).await {
        Ok(Ok(v)) => sin_cache(Json(v)),
        Ok(Err(err)) => sin_cache(Json(json!({"error": err}))),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn inventario(State(e): State<Arc<Estado>>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let sis = q.get("sis").cloned().unwrap_or_default();
    let Some(m) = e.modelos.lock().unwrap().get(&sis).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(ruta) = m["sistema"]["fuente"]["ruta"].as_str().map(std::path::PathBuf::from).filter(|r| r.is_dir()) else {
        return sin_cache(Json(json!({"maquinas": [], "fuentes": {}})));
    };
    match tokio::task::spawn_blocking(move || nucleo::operar::inventario(&ruta, &m)).await {
        Ok(v) => sin_cache(Json(v)),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn github(State(e): State<Arc<Estado>>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let sis = q.get("sis").cloned().unwrap_or_default();
    let Some(m) = e.modelos.lock().unwrap().get(&sis).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(ruta) = m["sistema"]["fuente"]["ruta"].as_str().map(String::from) else {
        return sin_cache(Json(json!({"repos": []})));
    };
    let fresco = q.contains_key("fresco");
    match tokio::task::spawn_blocking(move || crate::github::leer(&sis, std::path::Path::new(&ruta), &m, fresco)).await {
        Ok(v) => sin_cache(Json(v)),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn eventos(State(e): State<Arc<Estado>>, h: HeaderMap) -> Response {
    if !propia(&e, &h) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let flujo = BroadcastStream::new(e.tx.subscribe())
        .filter_map(|r| r.ok().map(|(ev, d)| Ok::<_, Infallible>(Event::default().event(ev).data(d))));
    sin_cache(Sse::new(flujo).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

async fn recibir(State(e): State<Arc<Estado>>, ruta: axum::http::Uri, h: HeaderMap, cuerpo: Bytes) -> Response {
    let json_ok = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("application/json"));
    if !propia(&e, &h) || !json_ok {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(mut v) = serde_json::from_slice::<Value>(if cuerpo.is_empty() { b"{}" } else { &cuerpo }) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // Lo que manda un aparato vinculado (el móvil) lleva su nombre: se ve quién aprobó qué.
    let aparato = h.get("x-pactocode-aparato").and_then(|x| x.to_str().ok()).and_then(|id| crate::aparatos::nombre(&e, id));
    if let (Some(a), Some(o)) = (&aparato, v.as_object_mut()) {
        o.insert("aparato".into(), json!(a));
    }
    let por_aparato = h.contains_key("x-pactocode-aparato");
    match ruta.path() {
        "/api/vincular" => {
            let https = h.get("x-pactocode-https").is_some();
            return crate::aparatos::respuesta_vincular(&e, &v, https);
        }
        "/api/aparatos/codigo" | "/api/aparatos/quitar" if por_aparato => return StatusCode::FORBIDDEN.into_response(),
        "/api/aparatos/codigo" => {
            let Ok(dir) = std::env::var("PACTOCODE_REMOTO") else {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": "La puerta del móvil está cerrada. Arranca PactoCode con PACTOCODE_REMOTO=127.0.0.1:8941 (o la dirección de tu red privada)."}))).into_response();
            };
            let (codigo, caduca) = crate::aparatos::codigo_nuevo(&e);
            let base = v["url"].as_str().filter(|u| u.starts_with("http://") || u.starts_with("https://")).map(|u| u.trim_end_matches('/').to_string())
                .or_else(|| std::env::var("PACTOCODE_REMOTO_URL").ok()).unwrap_or_else(|| format!("http://{dir}"));
            let url = format!("{base}/#vincular={codigo}");
            let qr = crate::aparatos::qr_svg(&url).unwrap_or_default();
            return sin_cache(Json(json!({"url": url, "base": base, "caduca": caduca, "qr": qr})));
        }
        "/api/aparatos/quitar" => {
            let ok = crate::aparatos::quitar(&e, v["id"].as_str().unwrap_or(""));
            return sin_cache(Json(json!({"ok": ok})));
        }
        "/api/seleccion" => {
            v["hora"] = json!(hora());
            *e.seleccion.lock().unwrap() = v;
        }
        "/api/visto" => {
            // La página manda, por sistema, la huella de lo que la persona acaba de ver. Se guarda para que la ventana y
            // el navegador compartan las novedades, y para que Claude sepa qué no ha visto aún (herramienta novedades).
            let Some(nuevo) = v["visto"].as_object() else { return StatusCode::BAD_REQUEST.into_response() };
            {
                let mut vs = e.visto.lock().unwrap();
                for (k, x) in nuevo {
                    if x["piezas"].is_array() {
                        vs.insert(k.clone(), x.clone());
                    }
                }
            }
            e.guardar_estado();
            e.emitir("visto", &json!(*e.visto.lock().unwrap()));
        }
        "/api/decision" => {
            let clave = format!("{}/{}", v["sis"].as_str().unwrap_or(""), v["cambio"].as_str().unwrap_or(""));
            v["hora"] = json!(hora());
            v["ts"] = json!(ts());
            e.decisiones.lock().unwrap().insert(clave, v);
            e.guardar_estado();
        }
        "/api/disenar" => {
            // Lo que la persona dibuja a mano: piezas y conexiones nuevas, siempre como diseño (aún no existen). Solo
            // se puede quitar lo que sea diseño: lo que ya está en el código no se borra desde aquí.
            let (sis, tipo, op) = (v["sis"].as_str().unwrap_or(""), v["tipo"].as_str().unwrap_or(""), v["op"].as_str().unwrap_or(""));
            if !matches!(tipo, "pieza" | "conexion") || !matches!(op, "poner" | "quitar" | "mover") || (op == "mover" && tipo != "pieza") {
                return StatusCode::BAD_REQUEST.into_response();
            }
            let mut valor = v["valor"].clone();
            let r = crate::mcp::fuente(&e, sis).and_then(|f| {
                if op == "mover" {
                    // Cambiar de capa una pieza diseñada; solo la capa, y solo si existe.
                    let m = nucleo::leer(&f)?;
                    let x = m["piezas"].as_array().and_then(|l| l.iter().find(|x| x["id"] == valor["id"])).ok_or("No está en el modelo.")?;
                    if x["origen"] != "diseno" {
                        return Err("Solo se puede mover lo que es diseño.".to_string());
                    }
                    if !m["capas"].as_array().is_some_and(|c| c.iter().any(|c| c["id"] == valor["capa"])) {
                        return Err("Esa capa no existe.".to_string());
                    }
                    return crate::mcp::cambiar_modelo(&e, &json!({"sistema": sis, "operaciones": [{"tipo": "pieza", "op": "ajustar", "valor": {"id": valor["id"], "capa": valor["capa"]}}]}));
                }
                if op == "quitar" {
                    let m = nucleo::leer(&f)?;
                    let lista = if tipo == "pieza" { "piezas" } else { "conexiones" };
                    let es = |x: &Value| if tipo == "pieza" { x["id"] == valor["id"] } else { x["de"] == valor["de"] && x["a"] == valor["a"] && x["efecto"] == valor["efecto"] };
                    let x = m[lista].as_array().and_then(|l| l.iter().find(|x| es(x))).ok_or("No está en el modelo.")?;
                    if x["origen"] != "diseno" {
                        return Err("Solo se puede quitar lo que es diseño.".to_string());
                    }
                } else {
                    valor["origen"] = json!("diseno");
                    valor["autor"] = json!("persona");
                }
                crate::mcp::cambiar_modelo(&e, &json!({"sistema": sis, "operaciones": [{"tipo": tipo, "op": op, "valor": valor}]}))
            });
            return match r {
                Ok(t) => sin_cache(Json(json!({"ok": true, "texto": t}))),
                Err(err) => sin_cache(Json(json!({"error": err}))),
            };
        }
        "/api/hallazgo" => {
            let (sis, frase, est) = (v["sis"].as_str().unwrap_or(""), v["frase"].as_str().unwrap_or(""), v["estado"].as_str().unwrap_or(""));
            // Sin estado, solo se guarda la nota. La nota vacía la quita.
            let nota = v["nota"].as_str().map(str::trim);
            if !matches!(est, "arreglado" | "aceptado" | "abierto") && !(est.is_empty() && nota.is_some()) {
                return StatusCode::BAD_REQUEST.into_response();
            }
            if nota.is_some_and(|n| n.chars().count() > 4000) {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": "La nota es demasiado larga."}))).into_response();
            }
            let r = crate::mcp::fuente(&e, sis).and_then(|f| {
                let mut m = nucleo::leer(&f)?;
                let l = m["hallazgos"].as_array_mut().ok_or("No encuentro ese problema.")?;
                // El de la posición que se ve en la pantalla, si sigue teniendo esa frase; si no, por su id o su frase.
                // La frase sola no basta: el análisis da la misma a avisos de piezas distintas.
                let pos = v["i"].as_u64().map(|i| i as usize).filter(|&i| l.get(i).is_some_and(|h| h["frase"] == frase))
                    .or_else(|| v["id"].as_str().and_then(|id| l.iter().position(|h| h["id"].as_str() == Some(id))))
                    .or_else(|| { let t: Vec<usize> = (0..l.len()).filter(|&i| l[i]["frase"] == frase).collect(); (t.len() == 1).then(|| t[0]) });
                let h = pos.and_then(|i| l.get_mut(i)).ok_or("No encuentro ese problema (o hay varios con esa frase): recarga y vuelve a probar.")?;
                if !est.is_empty() {
                    h["estado"] = json!(est);
                }
                match nota {
                    Some("") => { h.as_object_mut().map(|o| o.remove("nota")); }
                    Some(n) => h["nota"] = json!(n),
                    None => {}
                }
                crate::mcp::guardar(&e, &f, &m)
            });
            return match r {
                Ok(()) => sin_cache(Json(json!({"ok": true}))),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        // El proyecto en que va un sistema, elegido a mano en Inicio. Vacío: se agrupa por su carpeta.
        "/api/proyecto" => {
            let (sis, proy) = (v["sis"].as_str().unwrap_or(""), v["proyecto"].as_str().unwrap_or("").trim());
            if proy.chars().count() > 60 {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": "El nombre del proyecto es demasiado largo."}))).into_response();
            }
            let r = crate::mcp::fuente(&e, sis).and_then(|f| {
                let mut m = nucleo::leer(&f)?;
                let o = m["sistema"].as_object_mut().ok_or("El modelo no tiene sistema.")?;
                if proy.is_empty() {
                    o.remove("proyecto");
                } else {
                    o.insert("proyecto".into(), json!(proy));
                }
                crate::mcp::guardar(&e, &f, &m)
            });
            return match r {
                Ok(()) => sin_cache(Json(json!({"ok": true}))),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/latido" => {
            if let Some(pid) = v["pid"].as_u64() {
                e.latidos.lock().unwrap().insert(pid as u32, (ts(), v["cwd"].as_str().unwrap_or("").to_string()));
            }
            return sin_cache(Json(json!({"ok": true})));
        }
        "/api/recogida" => {
            let ids: Vec<u64> = v["ids"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
            if let Some(pid) = v["pid"].as_u64() {
                e.recogida(&ids, pid as u32);
            }
            return sin_cache(Json(json!({"ok": true})));
        }
        "/api/resolver" => {
            let r = e.resolver(v["id"].as_u64().unwrap_or(0), v["respuesta"].as_str().unwrap_or("Hecho."));
            return match r {
                Ok(()) => sin_cache(Json(json!({"ok": true}))),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/retirar" => {
            return match e.retirar(v["id"].as_u64().unwrap_or(0)) {
                Ok(()) => sin_cache(Json(json!({"ok": true}))),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/foco" => {
            let carpeta = v["carpeta"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from);
            let f = e.senal(v, carpeta.as_deref());
            return sin_cache(Json(f));
        }
        "/api/leido" => e.leer(&v),
        "/api/peticion" => {
            // Lo que ya está hecho no se le manda al agente: se contesta aquí, sin gastar tokens (ya_hecho.rs).
            let (e2, v2) = (e.clone(), v.clone());
            if let Ok(Some(t)) = tokio::task::spawn_blocking(move || crate::ya_hecho::mirar(&e2, &v2)).await {
                let n = e.ya_hecha(v, &t);
                return sin_cache(Json(json!({"id": n, "ya": t})));
            }
            let n = e.pedir(v);
            return sin_cache(Json(json!({"id": n})));
        }
        "/api/analizar" => {
            let sis = v["sis"].as_str().unwrap_or("").to_string();
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::proyectos::analizar(&e2, &sis)).await;
            return match r {
                Ok(Ok(t)) => sin_cache(Json(json!({"texto": t}))),
                Ok(Err(err)) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        "/api/poner-al-dia" => {
            let sis = v["sis"].as_str().unwrap_or("").to_string();
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::proyectos::poner_al_dia(&e2, &sis)).await;
            return match r {
                Ok(Ok(x)) => sin_cache(Json(x)),
                Ok(Err(err)) => (StatusCode::CONFLICT, Json(json!({"error": err}))).into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        "/api/fusionar" => {
            // Fusionar un PR: lo pulsa la persona en PactoCode, solo desde el ordenador, y escribe el número del PR (se
            // comprueba también aquí: el botón solo no basta). Lo demás lo comprueba github::fusionar justo antes.
            if por_aparato {
                return StatusCode::FORBIDDEN.into_response();
            }
            let (sis, repo, cabeza) = (v["sis"].as_str().unwrap_or("").to_string(), v["repo"].as_str().unwrap_or("").to_string(), v["cabeza"].as_str().unwrap_or("").to_string());
            let Some(n) = v["numero"].as_u64() else { return StatusCode::BAD_REQUEST.into_response() };
            if v["confirma"].as_str().map(str::trim) != Some(n.to_string().as_str()) {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": format!("Escribe {n} para confirmar que quieres fusionarlo.")}))).into_response();
            }
            let Some(m) = e.modelos.lock().unwrap().get(&sis).cloned() else { return StatusCode::NOT_FOUND.into_response() };
            let Some(ruta) = m["sistema"]["fuente"]["ruta"].as_str().map(String::from) else { return StatusCode::NOT_FOUND.into_response() };
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::github::fusionar(std::path::Path::new(&ruta), &repo, n, &cabeza)
                .map(|mut x| { tras_fusionar(&e2, &sis, &mut x); x })).await;
            return match r {
                Ok(Ok(x)) => sin_cache(Json(x)),
                Ok(Err(err)) => (StatusCode::CONFLICT, Json(json!({"error": err}))).into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        "/api/registro" => {
            let sis = v["sis"].as_str().unwrap_or("").to_string();
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::mcp::importar_registro(&e2, &json!({"sistema": sis}))).await;
            return match r {
                Ok(Ok(t)) => sin_cache(Json(json!({"texto": t}))),
                Ok(Err(err)) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        "/api/cuenta" | "/api/cuentas/reglas" | "/api/agente/conectar" => {
            if h.contains_key("x-pactocode-aparato") {
                return StatusCode::FORBIDDEN.into_response();
            }
            let r = if ruta.path() == "/api/cuenta" && v["agente"].is_string() {
                crate::terminal::elegir_agente(&e, v["sis"].as_str().unwrap_or(""), v["agente"].as_str().unwrap_or(""))
            } else if ruta.path() == "/api/cuenta" {
                crate::terminal::elegir_cuenta(&e, v["sis"].as_str().unwrap_or(""), v["cuenta"].as_str().unwrap_or(""))
            } else if ruta.path() == "/api/agente/conectar" {
                crate::terminal::conectar_agente(&e, v["agente"].as_str().unwrap_or(""), v["cuenta"].as_str().unwrap_or(""), v["aplicar"] == true)
            } else {
                crate::terminal::cambiar_reglas(&e, &v["reglas"], &v["correos"])
            };
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/aviso" => {
            let r = e.aviso(v["barra"].as_str().unwrap_or(""), v["evento"].as_str().unwrap_or(""), v["mensaje"].as_str().unwrap_or(""), v["sesion"].as_str().unwrap_or(""));
            return match r {
                Ok(()) => sin_cache(Json(json!({"ok": true}))),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        // Correo: solo desde este ordenador, nunca desde el móvil (lleva contraseñas y el correo entero).
        p if p.starts_with("/api/correo/") => {
            if por_aparato {
                return StatusCode::FORBIDDEN.into_response();
            }
            let (datos, p) = (e.datos.clone(), p.to_string());
            let r = tokio::task::spawn_blocking(move || {
                let id = v["cuenta"].as_str().unwrap_or("");
                match p.as_str() {
                    "/api/correo/importar" => crate::correo::importar_thunderbird(&datos),
                    "/api/correo/cuenta" => crate::correo::poner_cuenta(&datos, v["datos"].clone()),
                    "/api/correo/clave" => crate::correo::poner_clave(&datos, id, v["clave"].as_str().unwrap_or("")),
                    "/api/correo/llaves" => crate::correo::poner_llaves(&datos, id, &v["llaves"]).map(|_| json!({"ok": true})),
                    "/api/correo/quitar" => crate::correo::quitar_cuenta(&datos, id).map(|_| json!({"ok": true})),
                    _ => Err("No hay esa ruta de correo.".into()),
                }
            }).await.unwrap_or_else(|_| Err("Falló el correo.".into()));
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/tareas/crear" | "/api/tareas/consola" => {
            if h.contains_key("x-pactocode-aparato") {
                return StatusCode::FORBIDDEN.into_response();
            }
            let (e2, crear) = (e.clone(), ruta.path() == "/api/tareas/crear");
            let r = tokio::task::spawn_blocking(move || {
                let (sis, nombre) = (v["sis"].as_str().unwrap_or(""), v["nombre"].as_str().unwrap_or(""));
                if crear { crate::tareas::crear(&e2, sis, nombre, v["encargo"].as_str().unwrap_or("")) } else { crate::tareas::abrir_consola(&e2, sis, nombre) }
            }).await.unwrap_or_else(|_| Err("Falló la tarea.".into()));
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/editor" | "/api/editor/abrir" if por_aparato => return StatusCode::FORBIDDEN.into_response(),
        "/api/editor" => {
            let datos = e.datos.clone();
            let r = tokio::task::spawn_blocking(move || crate::editor::guardar(&datos, v["editor"].as_str().unwrap_or(""), v["otra"].as_str().unwrap_or("")))
                .await.unwrap_or_else(|_| Err("Falló al guardar.".into()));
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/editor/abrir" => {
            let Some(m) = e.modelos.lock().unwrap().get(v["sis"].as_str().unwrap_or("")).cloned() else {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": "No conozco ese proyecto."}))).into_response();
            };
            let datos = e.datos.clone();
            let r = tokio::task::spawn_blocking(move || {
                let carpeta = m["sistema"]["fuente"]["ruta"].as_str().filter(|c| std::path::Path::new(c).is_dir())
                    .ok_or("Este proyecto no tiene su carpeta en esta máquina.")?.to_string();
                let f = match v["ruta"].as_str().filter(|r| !r.is_empty()) {
                    Some(r) => Some(nucleo::ficheros::absoluta(&m, r)?.to_string_lossy().into_owned()),
                    None => None,
                };
                crate::editor::abrir(&datos, &carpeta, f.as_deref(), v["linea"].as_u64().map(|l| l as usize))
            }).await.unwrap_or_else(|_| Err("Falló al abrir el editor.".into()));
            return match r {
                Ok(()) => sin_cache(Json(json!({"ok": true}))),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        p if p.starts_with("/api/abierto/") => {
            if h.contains_key("x-pactocode-aparato") {
                return StatusCode::FORBIDDEN.into_response();
            }
            let (e2, p) = (e.clone(), p.to_string());
            let r = tokio::task::spawn_blocking(move || match p.as_str() {
                "/api/abierto/apuntar" => crate::abierto::apuntar(&e2, &v),
                "/api/abierto/cerrar" => crate::abierto::cerrar(&e2, v["raiz"].as_str().unwrap_or(""), &v["claves"], "persona"),
                "/api/abierto/recuperar" => crate::abierto::recuperar(&e2, &v),
                "/api/abierto/auto" => crate::abierto::poner_auto(&e2, v["auto"] == true),
                "/api/abierto/consola" => crate::abierto::abrir_consola(&e2, &v),
                // "Que lo revise la IA": la pide la persona, la apunta el agente (MCP) y la decide la persona.
                "/api/abierto/revisar" => crate::revision::pedir(&e2, &v),
                "/api/abierto/revision" => crate::revision::apuntar(&e2, &v),
                "/api/abierto/fusionar" => crate::revision::fusionar(&e2, &v),
                "/api/abierto/parar" => crate::revision::parar(&v),
                "/api/abierto/sobran" => crate::revision::sobran(&e2, &v),
                _ => Err("No hay esa ruta.".into()),
            }).await.unwrap_or_else(|_| Err("Falló al mirar lo abierto.".into()));
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/pendiente/cerrar" => {
            if h.contains_key("x-pactocode-aparato") {
                return StatusCode::FORBIDDEN.into_response();
            }
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || cerrar_pendiente(&e2, v["raiz"].as_str().unwrap_or("")))
                .await.unwrap_or_else(|_| Err("Falló al abrir la consola.".into()));
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/terminal/traer" => {
            if h.contains_key("x-pactocode-aparato") {
                return StatusCode::FORBIDDEN.into_response();
            }
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::terminal::traer(&e2, v["pid"].as_u64().unwrap_or(0), v["aunque_trabaje"] == true))
                .await.unwrap_or_else(|_| Err("Falló al traer la sesión.".into()));
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/terminal/abrir" | "/api/terminal/cerrar" | "/api/terminal/mover" => {
            if h.contains_key("x-pactocode-aparato") {
                return StatusCode::FORBIDDEN.into_response();
            }
            let (e2, p) = (e.clone(), ruta.path().to_string());
            let id = v["id"].as_u64().unwrap_or(0);
            let r = tokio::task::spawn_blocking(move || match p.as_str() {
                "/api/terminal/abrir" => crate::terminal::abrir(&e2, v["sis"].as_str().unwrap_or(""), v["que"].as_str().unwrap_or("agente")),
                "/api/terminal/mover" => crate::terminal::mover(&e2, id, v["sis"].as_str(), v["antes"].as_u64()),
                _ => crate::terminal::cerrar(&e2, id),
            }).await.unwrap_or_else(|_| Err("Falló al abrir la consola.".into()));
            return match r {
                Ok(x) => sin_cache(Json(x)),
                Err(err) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/vivo" => {
            let sis = v["sis"].as_str().unwrap_or("").to_string();
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::vivo::actualizar(&e2, &sis)).await;
            return match r {
                Ok(Ok(t)) => sin_cache(Json(json!({"texto": t}))),
                Ok(Err(err)) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        "/api/pacto/ejecutar" => {
            let sis = v["sis"].as_str().unwrap_or("").to_string();
            let negadas: Vec<String> = v["negar"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
            let entrada = v["entrada"].as_str().unwrap_or("").to_string();
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::proyectos::ejecutar_pacto(&e2, &sis, &negadas, &entrada)).await;
            return match r {
                Ok(Ok(t)) => sin_cache(Json(json!({"texto": t}))),
                Ok(Err(err)) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        // El explorador del sistema sale en la pantalla de esta máquina: desde un aparato no se abre.
        "/api/elegir-carpeta" if por_aparato => return StatusCode::FORBIDDEN.into_response(),
        "/api/elegir-carpeta" => {
            use crate::elegir::Fallo;
            return match crate::elegir::carpeta(&crate::proyectos::raiz()).await {
                Ok(ruta) => sin_cache(Json(json!({"ruta": ruta}))),
                Err(Fallo::Abierto) => (StatusCode::CONFLICT, Json(json!({"error": "El explorador ya está abierto, quizá detrás de otra ventana."}))).into_response(),
                Err(Fallo::NoSePuede(err)) => (StatusCode::NOT_IMPLEMENTED, Json(json!({"error": err}))).into_response(),
            };
        }
        "/api/abrir" => {
            let ruta = v["ruta"].as_str().unwrap_or("").to_string();
            let e2 = e.clone();
            let r = tokio::task::spawn_blocking(move || crate::proyectos::abrir(&e2, &ruta)).await;
            return match r {
                Ok(Ok(id)) => sin_cache(Json(json!({"id": id}))),
                Ok(Err(err)) => (StatusCode::BAD_REQUEST, Json(json!({"error": err}))).into_response(),
                Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            };
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    }
    StatusCode::NO_CONTENT.into_response()
}

/// Lo que sigue a fusionar un PR desde PactoCode: queda en el registro (`fusiones.jsonl` de la carpeta de datos); los
/// cambios del modelo que son ese PR (`pr: "dueño/repo#N"`) pasan a aplicados, con sus problemas arreglados y tu decisión
/// apuntada; y lo leído de GitHub se olvida, para que el PR deje de salir como abierto. Si algo de esto falla, el PR ya
/// está fusionado: se dice en `aviso`, no se deshace nada.
pub(crate) fn tras_fusionar(e: &Estado, sis: &str, x: &mut Value) {
    crate::github::olvidar(sis);
    // Del fichero fuente del modelo, que es lo que se cambia (lo añadido por el análisis no se puede ajustar).
    let m = crate::mcp::fuente(e, sis).and_then(|f| nucleo::leer(&f)).unwrap_or(Value::Null);
    let pr = format!("{}#{}", x["repo"].as_str().unwrap_or(""), x["numero"]);
    let commit = x["commit"].as_str().unwrap_or("").chars().take(7).collect::<String>();
    let linea = json!({"ts": ts(), "hora": hora(), "sis": sis, "pr": pr, "titulo": x["titulo"], "cabeza": x["cabeza"], "commit": x["commit"]});
    let mut avisos = Vec::new();
    use std::io::Write;
    if let Err(err) = std::fs::OpenOptions::new().create(true).append(true).open(e.datos.join("fusiones.jsonl"))
        .and_then(|mut f| writeln!(f, "{linea}")) {
        avisos.push(format!("No he podido apuntarlo en fusiones.jsonl: {err}."));
    }
    let cambios: Vec<&Value> = m["cambios"].as_array().into_iter().flatten().filter(|c| c["pr"].as_str() == Some(pr.as_str())).collect();
    for c in &cambios {
        let id = c["id"].as_str().unwrap_or("");
        let mut ops = vec![json!({"tipo": "cambio", "op": "ajustar", "valor": {"id": id, "estado": "aplicado",
            "ref": format!("{pr} · fusionado desde PactoCode el {} ({commit})", hora())}})];
        // Solo los problemas que siguen en el modelo: uno que ya no está no impide apuntar lo demás.
        for f in c["hallazgos"].as_array().into_iter().flatten().filter(|f| m["hallazgos"].as_array().is_some_and(|l| l.iter().any(|h| h["frase"] == **f))) {
            ops.push(json!({"tipo": "hallazgo", "op": "ajustar", "valor": {"frase": f, "estado": "arreglado"}}));
        }
        if let Err(err) = crate::mcp::cambiar_modelo(e, &json!({"sistema": sis, "operaciones": ops})) {
            avisos.push(format!("No he podido marcar el cambio {id} como aplicado: {err}"));
        }
        e.decisiones.lock().unwrap().insert(format!("{sis}/{id}"), json!({"sis": sis, "cambio": id, "voto": "aprobar",
            "nota": format!("Fusionado desde PactoCode ({commit})."), "hora": hora(), "ts": ts()}));
    }
    if !cambios.is_empty() {
        e.guardar_estado();
    }
    x["cambios"] = json!(cambios.iter().filter_map(|c| c["id"].as_str()).collect::<Vec<_>>());
    if !avisos.is_empty() {
        x["aviso"] = json!(avisos.join(" "));
    }
}

/// Arranca el servidor si el puerto está libre. Devuelve false si ya lo ocupa otro (por ejemplo, otro PactoCode).
pub fn arrancar(e: Arc<Estado>) -> bool {
    let Ok(escucha) = std::net::TcpListener::bind(("127.0.0.1", e.puerto)) else { return false };
    escucha.set_nonblocking(true).expect("no se pudo preparar el puerto");
    let app = Router::new()
        .route("/", get(raiz))
        .route("/index.html", get(raiz))
        .route("/manifest.webmanifest", get(manifiesto))
        .route("/icono-192.png", get(icono192))
        .route("/icono-512.png", get(icono512))
        .route("/api/modelos", get(modelos))
        .route("/api/estado", get(estado))
        .route("/api/pendientes", get(pendientes))
        .route("/api/terminales", get(terminales))
        .route("/api/barras", get(barras))
        .route("/api/avisos", get(avisos))
        .route("/api/senales", get(senales))
        .route("/api/version", get(version_api))
        .route("/api/agentes/conexiones", get(conexiones))
        .route("/api/correo/cuentas", get(correo))
        .route("/api/correo/carpetas", get(correo))
        .route("/api/correo/lista", get(correo))
        .route("/api/correo/mensaje", get(correo))
        .route("/api/correo/buscar", get(correo))
        .route("/api/correo/importar", post(recibir))
        .route("/api/correo/cuenta", post(recibir))
        .route("/api/correo/clave", post(recibir))
        .route("/api/correo/llaves", post(recibir))
        .route("/api/correo/quitar", post(recibir))
        .route("/api/aviso", post(recibir))
        .route("/api/tareas", get(tareas))
        .route("/api/abierto", get(abierto))
        .route("/api/abierto/{que}", post(recibir))
        .route("/api/pendiente", get(pendiente))
        .route("/api/pendiente/cerrar", post(recibir))
        .route("/api/tareas/crear", post(recibir))
        .route("/api/tareas/consola", post(recibir))
        .route("/api/uso", get(uso))
        .route("/api/cuenta", get(cuenta_get).post(recibir))
        .route("/api/cuentas/reglas", post(recibir))
        .route("/api/agente/conectar", post(recibir))
        .route("/api/terminal/ws", get(terminal_ws))
        .route("/api/terminal/abrir", post(recibir))
        .route("/api/terminal/cerrar", post(recibir))
        .route("/api/terminal/mover", post(recibir))
        .route("/api/terminal/traer", post(recibir))
        .route("/api/terminal/imagen", get(terminal_ver_imagen).post(terminal_imagen).layer(axum::extract::DefaultBodyLimit::max(30 << 20)))
        .route("/api/terminal/pegadas", get(terminal_pegadas))
        .route("/xterm.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../vendor/xterm.js")) }))
        .route("/xterm-fit.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../vendor/addon-fit.js")) }))
        // Sin tarjeta gráfica de verdad va vacío, y las consolas se pintan con la página.
        .route("/xterm-webgl.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], if crate::terminal::hay_tarjeta() { include_str!("../vendor/addon-webgl.js") } else { "" }) }))
        .route("/xterm.css", get(|| async { ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], include_str!("../vendor/xterm.css")) }))
        .route("/api/eventos", get(eventos))
        .route("/api/seleccion", post(recibir))
        .route("/api/decision", post(recibir))
        .route("/api/visto", post(recibir))
        .route("/api/foco", post(recibir))
        .route("/api/leido", post(recibir))
        .route("/api/peticion", post(recibir))
        .route("/api/latido", post(recibir))
        .route("/api/recogida", post(recibir))
        .route("/api/resolver", post(recibir))
        .route("/api/retirar", post(recibir))
        .route("/api/hallazgo", post(recibir))
        .route("/api/proyecto", post(recibir))
        .route("/api/disenar", post(recibir))
        .route("/api/abrir", post(recibir))
        .route("/api/elegir-carpeta", post(recibir))
        .route("/api/pacto/ejecutar", post(recibir))
        .route("/api/analizar", post(recibir))
        .route("/api/poner-al-dia", post(recibir))
        .route("/api/fusionar", post(recibir))
        .route("/api/vivo", post(recibir))
        .route("/api/registro", post(recibir))
        .route("/api/vincular", post(recibir))
        .route("/api/aparatos/codigo", post(recibir))
        .route("/api/aparatos/quitar", post(recibir))
        .route("/api/sugerencias", get(sugerencias))
        .route("/api/mapa", get(mapa_ia))
        .route("/api/frescura", get(frescura))
        .route("/api/github", get(github))
        .route("/api/inventario", get(inventario))
        .route("/api/fragmento", get(fragmento))
        .route("/api/ficheros", get(ficheros))
        .route("/api/ficheros/leer", get(ficheros))
        .route("/api/ficheros/crudo", get(ficheros))
        .route("/api/editor", get(editor).post(recibir))
        .route("/api/editor/abrir", post(recibir))
        .route("/api/github/pr", get(github_pr))
        .route("/api/captura", get(captura))
        .with_state(e.clone());
    // La segunda puerta, para el móvil: solo si se pide (PACTOCODE_REMOTO) y solo para aparatos vinculados.
    let puerta = std::env::var("PACTOCODE_REMOTO").ok().and_then(|d| match std::net::TcpListener::bind(d.as_str()) {
        Ok(l) => { let _ = l.set_nonblocking(true); eprintln!("[pactocode] puerta del móvil en {d} (solo aparatos vinculados)"); Some(l) }
        Err(err) => { eprintln!("[pactocode] no puedo abrir la puerta del móvil en {d}: {err}"); None }
    });
    let app_aparatos = app.clone().layer(axum::middleware::from_fn_with_state(e.clone(), crate::aparatos::filtro));
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("sin motor de tareas");
        rt.block_on(async move {
            if let Some(l) = puerta {
                let l = tokio::net::TcpListener::from_std(l).expect("puerta del móvil");
                tokio::spawn(async move { let _ = axum::serve(l, app_aparatos).await; });
            }
            let escucha = tokio::net::TcpListener::from_std(escucha).expect("puerto");
            axum::serve(escucha, app).await.expect("el servidor se paró");
        });
    });
    vigilar_agentes(e.clone());
    // Las consolas de antes de un apagón, antes de empezar a vigilar (que guardaría la lista vacía).
    crate::terminal::reabrir(&e);
    crate::terminal::vigilar(e.clone());
    // El gancho de los agentes, al día desde el arranque: el de antes aún miraba el modo desatendido, que ya no existe.
    let _ = crate::terminal::script_aviso(&e);
    vigilar_pacto(e.clone());
    crate::abierto::vigilar(e.clone());
    vigilar(e);
    true
}

#[cfg(test)]
mod pruebas_senales {
    use super::*;

    fn estado(nombre: &str) -> (Arc<Estado>, PathBuf) {
        let d = std::env::temp_dir().join(format!("pactocode-senales-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let e = Estado::nuevo(d.clone(), d.clone(), 0);
        {
            let mut m = e.modelos.lock().unwrap();
            for (id, ruta) in [("pacto", "/x/pacto"), ("pactocode", "/x/pacto/pactocode"), ("tachyon", "/x/tachyon")] {
                m.insert(id.into(), json!({"sistema": {"id": id, "nombre": id, "fuente": {"ruta": ruta}}}));
            }
        }
        (e, d)
    }

    #[test]
    fn sin_sistema_va_al_de_su_carpeta_el_mas_concreto() {
        let (e, d) = estado("carpeta");
        let s = |c: &str| e.senal(json!({"texto": "hola"}), Some(Path::new(c)))["sis"].as_str().unwrap().to_string();
        assert_eq!(s("/x/pacto/pactocode/app"), "pactocode");
        assert_eq!(s("/x/pacto/pactocode"), "pactocode");
        assert_eq!(s("/x/pacto/docs"), "pacto");
        assert_eq!(s("/x/tachyon"), "tachyon");
        assert_eq!(s("/x/pactocode-otro"), "", "una carpeta que solo empieza igual no es de pacto");
        assert_eq!(s("/otra"), "", "fuera de todo proyecto: Sin proyecto");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn un_sistema_que_existe_se_respeta_y_uno_que_no_se_deduce() {
        let (e, d) = estado("respeta");
        assert_eq!(e.senal(json!({"texto": "a", "sis": "tachyon"}), Some(Path::new("/x/pacto")))["sis"], "tachyon");
        assert_eq!(e.senal(json!({"texto": "a", "sis": "nada"}), Some(Path::new("/x/pacto")))["sis"], "pacto");
        assert_eq!(e.senal(json!({"texto": "a"}), None)["sis"], "");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn leido_no_borra_y_sobrevive_a_reiniciar() {
        let (e, d) = estado("leido");
        let a = e.senal(json!({"texto": "uno"}), Some(Path::new("/x/tachyon")));
        e.senal(json!({"texto": "dos"}), Some(Path::new("/x/pacto")));
        assert_eq!(a["leido"], false);
        assert!(a["id"].as_u64().is_some() && a["ts"].as_u64().is_some());
        assert_eq!(a["carpeta"], "/x/tachyon", "se ve qué sesión lo dijo");
        e.leer(&json!({"ids": [a["id"]]}));
        let l = e.senales();
        assert_eq!(l.as_array().unwrap().len(), 2, "marcar leído no borra");
        assert_eq!(l[0]["leido"], true);
        assert_eq!(l[1]["leido"], false);
        e.leer(&json!({"sis": "pacto"}));
        drop(e);
        let e2 = Estado::nuevo(d.clone(), d.clone(), 0);
        let l = e2.senales();
        assert_eq!(l.as_array().unwrap().len(), 2, "la bandeja sigue tras reiniciar");
        assert!(l.as_array().unwrap().iter().all(|s| s["leido"] == true));
        let n = e2.senal(json!({"texto": "tres"}), None);
        assert!(n["id"].as_u64() > a["id"].as_u64(), "los números no se repiten tras reiniciar");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn la_bandeja_guarda_los_200_ultimos() {
        let (e, d) = estado("tope");
        for i in 0..205 {
            e.senal(json!({"texto": format!("n{i}")}), None);
        }
        let l = e.senales();
        assert_eq!(l.as_array().unwrap().len(), 200);
        assert_eq!(l[0]["texto"], "n5");
        assert_eq!(l[199]["texto"], "n204");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn pendientes_no_lleva_las_hechas() {
        let (e, d) = estado("pendientes");
        let a = e.pedir(json!({"sis": "tachyon", "texto": "una"}));
        let b = e.pedir(json!({"sis": "tachyon", "texto": "otra"}));
        e.resolver(a, "hecho").unwrap();
        assert_eq!(e.pendientes().iter().map(|p| p["id"].as_u64()).collect::<Vec<_>>(), [Some(b)]);
        assert_eq!(e.estado()["peticiones"].as_array().unwrap().len(), 2, "la pantalla sigue viendo todas");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn la_respuesta_de_una_peticion_entra_en_la_bandeja() {
        let (e, d) = estado("peticion");
        let id = e.pedir(json!({"sis": "tachyon", "texto": "estudia"}));
        e.resolver(id, "Hecho, mira server.rs:10").unwrap();
        let l = e.senales();
        assert_eq!(l[0]["sis"], "tachyon");
        assert_eq!(l[0]["texto"], "Hecho, mira server.rs:10");
        assert_eq!(l[0]["peticion"], id);
        let _ = std::fs::remove_dir_all(d);
    }
}
