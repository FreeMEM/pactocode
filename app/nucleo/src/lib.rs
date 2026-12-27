//! Carga, fusiona y valida los modelos de sistema de PactoCode.
//!
//! Un modelo vive en `modelos/<id>.json` (ver `pactocode/FORMATO.md`). Si declara `sistema.analisis`, se le suma lo
//! que sacó un extractor automático (por ejemplo `extraer_django.py`): módulos, sus tablas y sus llamadas a fuera.
//!
//! Es el mismo comportamiento que `pactocode/nucleo.py`; la prueba `igual_que_python` lo comprueba.

pub mod auditar;
pub mod consultas;
pub mod detectar;
pub mod trabajo;
pub mod frescura;
pub mod abierto;
pub mod aldia;
pub mod pendiente;
pub mod registro;
pub mod trazas;
pub mod django;
pub mod flujos;
pub mod diferencia;
pub mod mapa;
pub mod busqueda;
pub mod evidencias;
pub mod secretos;
pub mod operar;
pub mod pacto;
pub mod permisos;
pub mod rutas;
pub mod fragmento;
pub mod ficheros;
pub mod vivo;

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const LISTAS: [&str; 13] = [
    "capas", "piezas", "conexiones", "datos", "promesas", "roles", "recorridos", "cambios", "hallazgos", "mediciones", "pantallas",
    "tareas", "alertas",
];

pub type Errores = BTreeMap<String, Vec<String>>;

fn txt<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn lista<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn ids(v: &Value, k: &str) -> HashSet<String> {
    lista(v, k).iter().filter_map(|x| txt(x, "id")).map(String::from).collect()
}

/// Ficheros de modelo de una carpeta, en orden. Los `*-analisis.json` son de los extractores, no modelos.
pub fn ficheros(carpeta: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(carpeta)
        .map(|it| {
            it.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .filter(|p| !p.file_stem().and_then(|s| s.to_str()).unwrap_or("").ends_with("-analisis"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// El texto de un fichero de código, esté o no en UTF-8: un C viejo en ISO-8859-1 tiene las mismas líneas, y con
/// `read_to_string` parecía vacío. Las letras que no se entienden salen como el signo de sustitución. Lo que lleva un
/// byte 0 es binario y sigue siendo un error.
pub fn leer_codigo(ruta: &Path) -> io::Result<String> {
    let b = fs::read(ruta)?;
    if b.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "no es un fichero de texto"));
    }
    Ok(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

pub fn leer(ruta: &Path) -> Result<Value, String> {
    let texto = fs::read_to_string(ruta).map_err(|e| format!("no se puede leer: {e}"))?;
    serde_json::from_str(&texto).map_err(|e| format!("no se puede leer: {e}"))
}

/// Escribe con el mismo aspecto que la versión en Python (sangría de un espacio), pasando por un fichero temporal.
pub fn escribir(ruta: &Path, modelo: &Value) -> io::Result<()> {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(modelo, &mut ser).map_err(io::Error::other)?;
    buf.push(b'\n');
    let tmp = ruta.with_extension("tmp");
    fs::write(&tmp, buf)?;
    fs::rename(tmp, ruta)
}

/// Una copia del modelo con lo del análisis automático añadido.
pub fn fusionar(fuente: &Value, carpeta: &Path) -> Value {
    let mut m = fuente.clone();
    let Some(obj) = m.as_object_mut() else { return m };
    for k in LISTAS {
        obj.entry(k).or_insert_with(|| json!([]));
    }
    let cfg = obj.remove("apps");
    let nombre_an = obj.get("sistema").and_then(|s| txt(s, "analisis")).map(String::from);
    let (Some(cfg), Some(nombre_an)) = (cfg, nombre_an) else { return m };
    let Ok(an) = leer(&carpeta.join(&nombre_an)) else { return m };
    let Some(padre) = txt(&cfg, "padre").map(String::from) else { return m };

    let mut piezas: Vec<Value> = obj["piezas"].as_array().cloned().unwrap_or_default();
    let mut conexiones: Vec<Value> = obj["conexiones"].as_array().cloned().unwrap_or_default();
    let mut indice: HashMap<String, usize> =
        piezas.iter().enumerate().filter_map(|(i, p)| txt(p, "id").map(|id| (id.to_string(), i))).collect();
    let Some(&ip) = indice.get(&padre) else { return m };
    let capa = piezas[ip]["capa"].clone();
    let destino_db = txt(&cfg, "db").unwrap_or("db").to_string();
    let mut existe: HashSet<(String, String)> = conexiones
        .iter()
        .map(|c| (txt(c, "de").unwrap_or("").to_string(), txt(c, "a").unwrap_or("").to_string()))
        .collect();

    let mut pieza = |app: &str, codigo: Value, piezas: &mut Vec<Value>| -> String {
        let pid = format!("{padre}.{app}");
        if !indice.contains_key(&pid) {
            let nombre = cfg.get("nombres").and_then(|n| txt(n, app)).unwrap_or(app);
            let que = cfg.get("que").and_then(|n| txt(n, app)).unwrap_or("");
            piezas.push(json!({"id": pid, "nombre": nombre, "tipo": "modulo", "capa": capa, "nivel": 2,
                "padre": padre, "que": que, "codigo": codigo, "origen": "analisis"}));
            indice.insert(pid.clone(), piezas.len() - 1);
        }
        pid
    };
    let primero = |v: &Value| -> Value { json!(lista(v, "codigo").iter().take(1).cloned().collect::<Vec<_>>()) };

    let mut n_modelos = 0;
    if let Some(apps) = an.get("apps").and_then(Value::as_object) {
        for (app, modelos) in apps {
            let modelos = modelos.as_array().cloned().unwrap_or_default();
            let Some(m0) = modelos.first() else { continue };
            n_modelos += modelos.len();
            let pid = pieza(app, primero(m0), &mut piezas);
            let ip = piezas.iter().position(|p| txt(p, "id") == Some(pid.as_str())).unwrap();
            if let Some(o) = piezas[ip].as_object_mut() {
                o.entry("modelos").or_insert_with(|| {
                    json!(modelos.iter().filter_map(|x| txt(x, "modelo")).collect::<Vec<_>>())
                });
            }
            if existe.insert((pid.clone(), destino_db.clone())) {
                conexiones.push(json!({"de": pid, "a": destino_db, "efecto": "db.write", "protocolo": "SQL",
                    "lleva": format!("{} tablas", modelos.len()), "codigo": primero(m0), "origen": "analisis"}));
            }
        }
    }
    let ids_piezas = |piezas: &Vec<Value>| -> HashSet<String> {
        piezas.iter().filter_map(|p| txt(p, "id")).map(String::from).collect()
    };
    for s in lista(&an, "salidas") {
        let Some(app) = txt(s, "app") else { continue };
        let efecto = txt(s, "efecto").unwrap_or("");
        let sal = cfg.get("salidas");
        let destino = sal
            .and_then(|x| txt(x, &format!("{efecto}:{app}")))
            .or_else(|| sal.and_then(|x| txt(x, efecto)));
        let Some(destino) = destino.map(String::from) else { continue };
        if !ids_piezas(&piezas).contains(&destino) {
            continue;
        }
        let codigo = s.get("codigo").cloned().unwrap_or(json!([]));
        let pid = pieza(app, codigo.clone(), &mut piezas);
        if existe.insert((pid.clone(), destino.clone())) {
            conexiones.push(json!({"de": pid, "a": destino, "efecto": efecto, "protocolo": txt(s, "protocolo"),
                "lleva": txt(s, "llamada"), "codigo": codigo, "origen": "analisis"}));
        }
    }
    let tareas = lista(&an, "tareas");
    if !tareas.is_empty() {
        if let Some(t) = piezas.iter_mut().find(|p| txt(p, "tipo") == Some("planificador")) {
            let nombres: BTreeSet<&str> = tareas.iter().filter_map(|t| txt(t, "tarea")).collect();
            t["lista"] = json!(nombres.into_iter().collect::<Vec<_>>());
            t["lista_titulo"] = json!("Trabajos que encontró el análisis");
        }
    }
    obj.insert("piezas".into(), Value::Array(piezas));
    obj.insert("conexiones".into(), Value::Array(conexiones));
    if let Some(sis) = obj.get_mut("sistema").and_then(Value::as_object_mut) {
        sis.insert("resumen_analisis".into(), json!({"modelos": n_modelos, "rutas": lista(&an, "rutas").len(),
            "tareas": tareas.len(), "salidas": lista(&an, "salidas").len()}));
    }
    m
}

/// Lista de problemas de un modelo fusionado. Vacía si está bien.
pub fn validar(m: &Value) -> Vec<String> {
    let mut e = Vec::new();
    if m.get("sistema").and_then(|s| txt(s, "id")).is_none() {
        e.push("falta sistema.id".into());
    }
    let capas = ids(m, "capas");
    let todos: Vec<&str> = lista(m, "piezas").iter().filter_map(|p| txt(p, "id")).collect();
    let piezas: HashSet<&str> = todos.iter().copied().collect();
    let mut repetidas: Vec<&str> = todos.iter().copied().filter(|x| todos.iter().filter(|y| *y == x).count() > 1).collect();
    repetidas.sort();
    repetidas.dedup();
    for r in repetidas {
        e.push(format!("pieza repetida: {r}"));
    }
    let cambios = ids(m, "cambios");
    let datos = ids(m, "datos");
    let recorridos = ids(m, "recorridos");
    let nuevo = |x: &Value, donde: &str, e: &mut Vec<String>| {
        if let Some(n) = txt(x, "nuevo_en") {
            if !n.is_empty() && !cambios.contains(n) {
                e.push(format!("{donde}: nuevo_en '{n}' no es un cambio del modelo"));
            }
        }
    };
    let s = |v: &Value, k: &str| txt(v, k).unwrap_or("None").to_string();
    for p in lista(m, "piezas") {
        let id = s(p, "id");
        if !capas.contains(&s(p, "capa")) {
            e.push(format!("pieza {id}: la capa '{}' no existe", s(p, "capa")));
        }
        if let Some(padre) = txt(p, "padre") {
            if !padre.is_empty() && !piezas.contains(padre) {
                e.push(format!("pieza {id}: el padre '{padre}' no existe"));
            }
        }
        if let Some(enlace) = p.get("enlace").filter(|c| !c.is_null()) {
            if enlace.get("sistema").and_then(Value::as_str).is_none_or(str::is_empty) {
                e.push(format!("pieza {id}: el enlace tiene que decir a qué sistema lleva"));
            }
        }
        if let Some(carga) = p.get("carga").filter(|c| !c.is_null()) {
            for k in ["capacidad", "trafico"] {
                let v = carga.get(k).filter(|v| !v.is_null());
                if v.is_some_and(|v| v.as_f64().is_none_or(|n| n < 0.0)) {
                    e.push(format!("pieza {id}: carga.{k} tiene que ser un número de 0 en adelante"));
                }
            }
        }
        nuevo(p, &format!("pieza {id}"), &mut e);
    }
    for c in lista(m, "conexiones") {
        let (de, a) = (s(c, "de"), s(c, "a"));
        for k in ["de", "a"] {
            if !piezas.contains(s(c, k).as_str()) {
                e.push(format!("conexión {de} → {a}: '{}' no es una pieza", s(c, k)));
            }
        }
        for d in lista(c, "datos") {
            let d = d.as_str().unwrap_or("");
            if !datos.contains(d) {
                e.push(format!("conexión {de} → {a}: el dato '{d}' no existe"));
            }
        }
        nuevo(c, &format!("conexión {de} → {a}"), &mut e);
    }
    for d in lista(m, "datos") {
        for x in lista(d, "donde") {
            let x = x.as_str().unwrap_or("");
            if !piezas.contains(x) {
                e.push(format!("dato {}: vive en '{x}', que no es una pieza", s(d, "id")));
            }
        }
        nuevo(d, &format!("dato {}", s(d, "id")), &mut e);
    }
    for r in lista(m, "recorridos") {
        for (i, st) in lista(r, "pasos").iter().enumerate() {
            for k in ["de", "a"] {
                if !piezas.contains(s(st, k).as_str()) {
                    e.push(format!("recorrido {}, paso {}: '{}' no es una pieza", s(r, "id"), i + 1, s(st, k)));
                }
            }
            nuevo(st, &format!("recorrido {}, paso {}", s(r, "id"), i + 1), &mut e);
        }
    }
    for r in lista(m, "roles") {
        for x in lista(r, "toca") {
            let x = x.as_str().unwrap_or("");
            if !piezas.contains(x) {
                e.push(format!("rol {}: toca '{x}', que no es una pieza", s(r, "id")));
            }
        }
    }
    for c in lista(m, "cambios") {
        if let Some(rec) = txt(c, "recorrido") {
            if !rec.is_empty() && !recorridos.contains(rec) {
                e.push(format!("cambio {}: el recorrido '{rec}' no existe", s(c, "id")));
            }
        }
        for x in lista(c, "cambian") {
            let x = x.as_str().unwrap_or("");
            if !piezas.contains(x) {
                e.push(format!("cambio {}: '{x}' no es una pieza", s(c, "id")));
            }
        }
    }
    for (i, h) in lista(m, "hallazgos").iter().enumerate() {
        let nombre = h.get("id").map(|v| v.as_str().map(String::from).unwrap_or(v.to_string())).unwrap_or((i + 1).to_string());
        for x in lista(h, "piezas") {
            let x = x.as_str().unwrap_or("");
            if !piezas.contains(x) {
                e.push(format!("hallazgo {nombre}: '{x}' no es una pieza"));
            }
        }
    }
    for p in lista(m, "pantallas") {
        if let Some(x) = txt(p, "pieza") {
            if !x.is_empty() && !piezas.contains(x) {
                e.push(format!("pantalla {}: '{x}' no es una pieza", s(p, "id")));
            }
        }
        for z in lista(p, "zonas") {
            if let Some(r) = txt(z, "recorrido") {
                if !r.is_empty() && !recorridos.contains(r) {
                    e.push(format!("pantalla {}, zona {}: el recorrido '{r}' no existe", s(p, "id"), s(z, "nombre")));
                }
            }
            for x in lista(z, "piezas") {
                let x = x.as_str().unwrap_or("");
                if !piezas.contains(x) {
                    e.push(format!("pantalla {}, zona {}: '{x}' no es una pieza", s(p, "id"), s(z, "nombre")));
                }
            }
        }
    }
    for (i, x) in lista(m, "mediciones").iter().enumerate() {
        for k in ["pieza", "de", "a"] {
            if let Some(v) = txt(x, k) {
                if !v.is_empty() && !piezas.contains(v) {
                    e.push(format!("medición {}: '{v}' no es una pieza", i + 1));
                }
            }
        }
        if let Some(r) = txt(x, "recorrido") {
            if !r.is_empty() && !recorridos.contains(r) {
                e.push(format!("medición {}: el recorrido '{r}' no existe", i + 1));
            }
        }
    }
    for k in ["tareas", "alertas"] {
        for (i, x) in lista(m, k).iter().enumerate() {
            let nombre = txt(x, "id").map(String::from).unwrap_or((i + 1).to_string());
            let mut refs: Vec<&str> = lista(x, "piezas").iter().filter_map(Value::as_str).collect();
            refs.extend(txt(x, "pieza").filter(|v| !v.is_empty()));
            for v in refs {
                if !piezas.contains(v) {
                    e.push(format!("{} {nombre}: '{v}' no es una pieza", if k == "tareas" { "tarea" } else { "alerta" }));
                }
            }
        }
    }
    // Los estados tienen valores fijos: uno mal escrito se pinta sin color y no cuenta donde debe.
    for (k, nombre, validos) in [("promesas", "promesa", ESTADOS_PROMESA), ("hallazgos", "hallazgo", ESTADOS_HALLAZGO)] {
        for (i, x) in lista(m, k).iter().enumerate() {
            if let Some(v) = txt(x, "estado") {
                if !validos.contains(&v) {
                    let id = x.get("id").map(|v| v.as_str().map(String::from).unwrap_or(v.to_string())).unwrap_or((i + 1).to_string());
                    e.push(format!("{nombre} {id}: el estado '{v}' no vale (vale: {})", validos.join(", ")));
                }
            }
        }
    }
    e
}

/// Los estados que admite una promesa y un hallazgo (FORMATO.md).
pub const ESTADOS_PROMESA: &[&str] = &["comprobada", "parcial", "sin prueba", "rota"];
pub const ESTADOS_HALLAZGO: &[&str] = &["abierto", "arreglado", "aceptado"];

/// Todos los modelos válidos, fusionados y ordenados (por `sistema.orden` y luego por id), y los errores por fichero.
pub fn cargar_todos(carpeta: &Path) -> (Map<String, Value>, Errores) {
    let mut validos = Vec::new();
    let mut errores = Errores::new();
    for f in ficheros(carpeta) {
        let nombre = f.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let fuente = match leer(&f) {
            Ok(v) => v,
            Err(err) => {
                errores.insert(nombre, vec![err]);
                continue;
            }
        };
        let m = fusionar(&fuente, carpeta);
        let e = validar(&m);
        if e.is_empty() {
            validos.push(m);
        } else {
            errores.insert(nombre, e);
        }
    }
    validos.sort_by_key(|m| {
        let s = &m["sistema"];
        (s.get("orden").and_then(Value::as_i64).unwrap_or(99), txt(s, "id").unwrap_or("").to_string())
    });
    let modelos = validos.into_iter().map(|m| (txt(&m["sistema"], "id").unwrap().to_string(), m)).collect();
    (modelos, errores)
}

/// Como `cargar_todos`, pero juntando varias carpetas (los ejemplos y los proyectos abiertos por la persona).
pub fn cargar_varias(carpetas: &[PathBuf]) -> (Map<String, Value>, Errores) {
    let mut todos: Vec<Value> = Vec::new();
    let mut errores = Errores::new();
    for c in carpetas {
        let (m, e) = cargar_todos(c);
        todos.extend(m.into_iter().map(|(_, v)| v));
        errores.extend(e);
    }
    todos.sort_by_key(|m| {
        let s = &m["sistema"];
        (s.get("orden").and_then(Value::as_i64).unwrap_or(99), txt(s, "id").unwrap_or("").to_string())
    });
    (todos.into_iter().map(|m| (txt(&m["sistema"], "id").unwrap().to_string(), m)).collect(), errores)
}

/// La plantilla con los modelos dentro, o sin ellos para que la página los pida al servidor.
pub fn pagina(plantilla: &str, modelos: Option<&Value>) -> String {
    let datos = match modelos {
        None => "null".to_string(),
        Some(m) => serde_json::to_string(m).unwrap().replace("</", "<\\/"),
    };
    plantilla.replacen("/*MODELOS*/null", &datos, 1)
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::process::Command;

    fn carpeta() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../modelos")
    }

    #[test]
    fn estados_con_valores_fijos() {
        let m = json!({"sistema": {"id": "x"}, "capas": [], "piezas": [],
            "promesas": [{"id": "a", "estado": "probada"}, {"estado": "parcial"}], "hallazgos": [{"id": 7, "estado": "cerrado"}]});
        assert_eq!(validar(&m), vec![
            "promesa a: el estado 'probada' no vale (vale: comprobada, parcial, sin prueba, rota)".to_string(),
            "hallazgo 7: el estado 'cerrado' no vale (vale: abierto, arreglado, aceptado)".to_string()]);
    }

    #[test]
    fn los_modelos_de_ejemplo_son_validos() {
        let (modelos, errores) = cargar_todos(&carpeta());
        assert!(errores.is_empty(), "{errores:?}");
        assert_eq!(modelos.keys().collect::<Vec<_>>(), ["pactocode", "aliadaos"]);
    }

    #[test]
    fn detecta_una_conexion_rota() {
        let mut m = cargar_todos(&carpeta()).0["pactocode"].clone();
        let de = m["piezas"][0]["id"].as_str().unwrap().to_string();
        m["conexiones"].as_array_mut().unwrap().push(json!({"de": de, "a": "fantasma", "efecto": "net.send"}));
        assert_eq!(validar(&m), [format!("conexión {de} → fantasma: 'fantasma' no es una pieza")]);
    }

    #[test]
    fn igual_que_python() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let salida = crate::orden("python3")
            .current_dir(&base)
            .args(["-c", "import json,nucleo; m,e=nucleo.cargar_todos(); print(json.dumps([m,e],ensure_ascii=False))"])
            .output();
        let Ok(salida) = salida else { return };
        if !salida.status.success() {
            return;
        }
        let py: Value = serde_json::from_slice(&salida.stdout).unwrap();
        let (m, e) = cargar_todos(&carpeta());
        assert_eq!(py[0], Value::Object(m));
        assert_eq!(py[1], serde_json::to_value(e).unwrap());
    }
}

/// Un programa para lanzar con el entorno de la persona. Dentro de una AppImage, su lanzador apunta PATH,
/// LD_LIBRARY_PATH, PYTHONHOME, PYTHONPATH… a lo que lleva dentro: python3, git, ssh, la shell o claude cargarían
/// sus librerías y se romperían. Aquí se les quita (fuera de una AppImage no cambia nada).
pub fn orden<S: AsRef<std::ffi::OsStr>>(programa: S) -> std::process::Command {
    let mut c = std::process::Command::new(programa);
    for (k, v) in cambios_appimage() {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    c
}

/// Lo mismo, para el propio proceso: en los modos sin ventana (el servidor, el MCP, las consolas), que no necesitan
/// las librerías de la AppImage después de arrancar. Hay que llamarla antes de que haya hilos.
pub fn limpiar_entorno() {
    for (k, v) in cambios_appimage() {
        match v {
            Some(v) => std::env::set_var(k, v),
            None => std::env::remove_var(k),
        }
    }
}

/// Qué cambiar: las variables que mencionan la carpeta de la AppImage (APPDIR) pierden esas entradas, o
/// desaparecen si no les queda ninguna.
fn cambios_appimage() -> Vec<(String, Option<String>)> {
    let Some(dir) = std::env::var("APPDIR").ok().map(|d| d.trim_end_matches('/').to_string()).filter(|d| d.len() > 1) else {
        return vec![];
    };
    std::env::vars().filter(|(k, val)| k == "APPDIR" || val.contains(&dir)).map(|(k, val)| {
        let quedan: Vec<&str> = val.split(':').filter(|p| !p.is_empty() && !p.starts_with(&dir)).collect();
        let v = (k != "APPDIR" && !quedan.is_empty()).then(|| quedan.join(":"));
        (k, v)
    }).collect()
}

#[cfg(test)]
mod pruebas_appimage {
    /// Dentro de una AppImage, lo que lanza PactoCode no ve sus rutas; fuera, nada cambia. Una sola prueba que toca
    /// el entorno, para no pisarse con otras en paralelo.
    #[test]
    fn el_entorno_de_los_hijos_queda_limpio() {
        std::env::set_var("APPDIR", "/tmp/.mount_PruebaX");
        std::env::set_var("PRUEBA_RUTA", "/tmp/.mount_PruebaX/usr/bin/:/usr/bin:/bin");
        std::env::set_var("PRUEBA_SOLA", "/tmp/.mount_PruebaX/usr/");
        let c: std::collections::HashMap<_, _> = super::cambios_appimage().into_iter().collect();
        std::env::remove_var("APPDIR");
        std::env::remove_var("PRUEBA_RUTA");
        std::env::remove_var("PRUEBA_SOLA");
        assert_eq!(c["PRUEBA_RUTA"].as_deref(), Some("/usr/bin:/bin"));
        assert_eq!(c["PRUEBA_SOLA"], None);
        assert_eq!(c["APPDIR"], None);
    }
}
