//! Un programa Pacto como sistema de PactoCode, exacto: todo sale de las firmas (efectos, llaves, modos de paso,
//! contratos) y del comprobador, no de adivinar. Cada hecho lleva `origen: firma` y su fichero:línea.
//!
//! El análisis del lenguaje lo hace el binario `pacto` del compilador en Rust (`pacto modelo` y `check --json`), o,
//! si no lo hay, el prototipo en Python (`python3 -m pacto`), que responde lo mismo; aquí solo se traduce a piezas,
//! conexiones, datos, promesas, un recorrido y hallazgos.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// La carpeta que contiene el paquete `pacto/` del prototipo, subiendo desde el fichero.
pub fn raiz_prototipo(fichero: &Path) -> Option<PathBuf> {
    let mut d = fichero.parent()?.to_path_buf();
    loop {
        if d.join("pacto/__main__.py").is_file() {
            return Some(d);
        }
        if !d.pop() {
            return None;
        }
    }
}

/// Con qué se analiza y ejecuta un programa: el binario `pacto` o, si no lo hay, el prototipo en Python (con su
/// PYTHONPATH si no es el del repositorio).
#[derive(Debug, Clone, PartialEq)]
pub enum Programa {
    Binario(PathBuf),
    Python(Option<PathBuf>),
}

/// Dónde y con qué se lanza Pacto para un fichero. `carpeta` es a la que llegan sus llaves de disco. `respaldo` es el
/// prototipo, si lo hay, para cuando el binario no arranca.
#[derive(Debug, Clone)]
pub struct Lanzador {
    pub carpeta: PathBuf,
    pub programa: Programa,
    pub respaldo: Option<Programa>,
}

/// El binario `pacto`, por este orden: `PACTOCODE_PACTO`; el compilado en el repositorio de Pacto
/// (`compilador/target/release/pacto`); `pacto` en el `PATH`.
pub fn binario_pacto(raiz: Option<&Path>) -> Option<PathBuf> {
    binario_con(raiz, std::env::var_os("PACTOCODE_PACTO"), std::env::var_os("PATH"))
}

fn binario_con(raiz: Option<&Path>, var: Option<std::ffi::OsString>, path: Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(b) = var.map(PathBuf::from).filter(|b| ejecutable(b)) {
        return Some(b);
    }
    if let Some(b) = raiz.map(|r| r.join("compilador/target/release/pacto")).filter(|b| ejecutable(b)) {
        return Some(b);
    }
    std::env::split_paths(&path?).map(|d| d.join("pacto")).find(|b| ejecutable(b))
}

/// Un fichero que se puede ejecutar. Un binario sin permiso de ejecución (por ejemplo, un paquete que lo instaló mal)
/// no cuenta: se sigue con el prototipo.
fn ejecutable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Dónde se lanza Pacto para un fichero: en la raíz del repositorio de Pacto que lo contiene o, si no está en
/// ninguno, en la carpeta del fichero. Con el binario si lo hay; si no, con el prototipo del repositorio o con el que
/// trae PactoCode instalado (`PACTOCODE_PROTOTIPO`).
fn donde(f: &Path) -> Option<Lanzador> {
    donde_con(f, std::env::var_os("PACTOCODE_PACTO"), std::env::var_os("PATH"))
}

fn donde_con(f: &Path, var: Option<std::ffi::OsString>, path: Option<std::ffi::OsString>) -> Option<Lanzador> {
    let raiz = raiz_prototipo(f);
    let carpeta = raiz.clone().unwrap_or_else(|| f.parent().unwrap_or(Path::new("/")).to_path_buf());
    let python = if raiz.is_some() {
        Some(Programa::Python(None))
    } else {
        std::env::var_os("PACTOCODE_PROTOTIPO").map(PathBuf::from).filter(|p| p.join("pacto/__main__.py").is_file()).map(|p| Programa::Python(Some(p)))
    };
    if let Some(b) = binario_con(raiz.as_deref(), var, path) {
        return Some(Lanzador { carpeta, programa: Programa::Binario(b), respaldo: python });
    }
    python.map(|programa| Lanzador { carpeta, programa, respaldo: None })
}

/// Lo que se dice cuando no hay con qué abrir un `.pacto`.
const SIN_PACTO: &str = "No encuentro Pacto: ni el binario (PACTOCODE_PACTO, compilador/target/release/pacto o pacto en el PATH) ni el prototipo (una carpeta pacto/ con __main__.py) por encima del fichero.";

/// Lo más que se espera a Pacto: el doble del plazo de la traza (10 s), para que esta corte antes y explique.
const PLAZO: std::time::Duration = std::time::Duration::from_secs(20);

/// Lanza un programa de Pacto (binario o prototipo) con sus tuberías, sin esperarlo.
fn arrancar(programa: &Programa, carpeta: &Path, args: &[&str]) -> Result<std::process::Child, String> {
    use std::process::Stdio;
    let mut c = match programa {
        Programa::Binario(b) => crate::orden(b),
        Programa::Python(ruta_py) => {
            let mut c = crate::orden("python3");
            if let Some(p) = ruta_py {
                c.env("PYTHONPATH", p);
            }
            c.arg("-m").arg("pacto");
            c
        }
    };
    let quien = match programa {
        Programa::Binario(b) => b.display().to_string(),
        Programa::Python(_) => "python3 (el prototipo; compila compilador/ de Pacto o pon PACTOCODE_PACTO para usar el binario)".into(),
    };
    c.args(args).current_dir(carpeta)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .map_err(|e| format!("No puedo lanzar {quien}: {e}"))
}

/// Lanza Pacto. `entrada` es lo que el programa leerá por teclado (`read_line`); sin ella, leer da `None`.
fn prototipo(l: &Lanzador, args: &[&str], entrada: &str) -> Result<Value, String> {
    use std::io::Write;
    // Si el binario no arranca (otra arquitectura, un fichero roto), se prueba con el prototipo, si lo hay.
    let mut h = match arrancar(&l.programa, &l.carpeta, args) {
        Ok(h) => h,
        Err(e) => match &l.respaldo {
            Some(r) => {
                eprintln!("[pactocode] {e}; sigo con el prototipo");
                arrancar(r, &l.carpeta, args).map_err(|e2| format!("{e}. Y con el prototipo tampoco: {e2}"))?
            }
            None => return Err(e),
        },
    };
    if let Some(mut i) = h.stdin.take() {
        let _ = i.write_all(entrada.as_bytes());
    }
    // La salida se lee en hilos (si no, un programa que escribe mucho llena la tubería y se queda esperando) y el
    // proceso tiene un plazo duro: la traza ya corta el programa a los 10 s (R0010), pero si aun así no acaba, se
    // mata, para que ejecutar un .pacto desde la pantalla nunca deje un hilo colgado.
    let leer = |r: Option<Box<dyn std::io::Read + Send>>| std::thread::spawn(move || {
        let mut v = Vec::new();
        if let Some(mut r) = r { let _ = r.read_to_end(&mut v); }
        v
    });
    let (so, se) = (leer(h.stdout.take().map(|x| Box::new(x) as _)), leer(h.stderr.take().map(|x| Box::new(x) as _)));
    let fin = std::time::Instant::now() + PLAZO;
    loop {
        match h.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < fin => std::thread::sleep(std::time::Duration::from_millis(20)),
            Ok(None) => {
                let _ = h.kill();
                let _ = h.wait();
                return Err(format!("Pacto no terminó en {} s y lo he parado.", PLAZO.as_secs()));
            }
            Err(e) => return Err(format!("Pacto falló: {e}")),
        }
    }
    let o = (so.join().unwrap_or_default(), se.join().unwrap_or_default());
    serde_json::from_slice(&o.0).map_err(|_| {
        let err = String::from_utf8_lossy(&o.1);
        format!("Pacto no dio un modelo: {}", err.lines().last().unwrap_or("sin salida"))
    })
}

/// Recursos del sistema que toca cada efecto.
fn recurso(efecto: &str) -> (&'static str, &'static str, &'static str) {
    match efecto {
        "console.print" => ("pantalla", "Pantalla", "pantalla"),
        "console.read" => ("teclado", "Teclado", "teclado"),
        e if e.starts_with("fs.") => ("disco", "Disco", "ficheros"),
        e if e.starts_with("clock.") => ("reloj", "Reloj", "reloj"),
        _ => ("sistema-otro", "Otro recurso", "externo"),
    }
}

const VERBO: &[(&str, &str)] = &[("console.print", "escribe en"), ("console.read", "lee de"), ("fs.read", "lee de"),
    ("fs.write", "escribe en"), ("clock.read", "consulta")];

fn firma(f: &Value) -> String {
    let ps: Vec<String> = f["parametros"].as_array().into_iter().flatten().map(|p| {
        let modo = p["modo"].as_str().unwrap_or("own");
        format!("{}: {}{}", p["nombre"].as_str().unwrap_or(""), if modo == "own" { "" } else { modo }, if modo == "own" { p["tipo"].as_str().unwrap_or("").to_string() } else { format!(" {}", p["tipo"].as_str().unwrap_or("")) })
    }).collect();
    let ef: Vec<&str> = f["efectos"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let dev = f["devuelve"].as_str().filter(|d| !d.is_empty() && *d != "Unit" && *d != "()").map(|d| format!(" -> {d}")).unwrap_or_default();
    format!("fn {}({}){}{}", f["nombre"].as_str().unwrap_or(""), ps.join(", "), dev,
        if ef.is_empty() { String::new() } else { format!(" effects {{ {} }}", ef.join(", ")) })
}

/// Traduce el modelo del prototipo y sus diagnósticos. `ruta` es la que se cita en cada `codigo`.
pub fn traducir(id: &str, ruta: &str, pm: &Value, chk: &Value) -> Value {
    let c = |l: &Value| json!([{"ruta": ruta, "linea": l.as_u64().unwrap_or(1)}]);
    let c1 = |l: &Value| json!({"ruta": ruta, "linea": l.as_u64().unwrap_or(1)});
    let fns: Vec<&Value> = pm["funciones"].as_array().into_iter().flatten().collect();
    let llaves: Vec<&str> = pm["llaves_pedidas"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut piezas = vec![json!({"id": "quien", "nombre": "Quien lo ejecuta", "tipo": "persona", "capa": "quien",
        "que": if llaves.is_empty() { "No entrega ninguna llave: el programa no puede tocar nada fuera de sí.".to_string() }
               else { format!("Entrega a main las llaves {}. Nadie más puede fabricarlas.", llaves.iter().map(|l| format!("Key[{l}]")).collect::<Vec<_>>().join(", ")) },
        "origen": "firma"})];
    let mut conexiones = Vec::new();
    let mut recursos: Vec<(String, String, String)> = Vec::new();
    let mut promesas = Vec::new();
    for f in &fns {
        let n = f["nombre"].as_str().unwrap_or("");
        let pura = f["pura"].as_bool().unwrap_or(false) && f["usos_de_llave"].as_array().is_none_or(|u| u.is_empty());
        let capa = if n == "main" { "entrada" } else if pura { "puras" } else { "efectos" };
        let expl: Vec<&str> = f["explicacion"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let que = f["doc"].as_str().filter(|d| !d.is_empty()).map(String::from).unwrap_or_else(|| expl.first().map(|x| x.to_string()).unwrap_or_default());
        piezas.push(json!({"id": format!("f-{n}"), "nombre": n, "tipo": if pura { "funcion pura" } else { "funcion" }, "capa": capa, "que": que,
            "firma": firma(f), "explica": expl, "codigo": c(&f["linea"]), "origen": "firma"}));
        if n == "main" && !llaves.is_empty() {
            conexiones.push(json!({"de": "quien", "a": "f-main", "efecto": "llave", "lleva": llaves.iter().map(|l| format!("Key[{l}]")).collect::<Vec<_>>().join(", "),
                "codigo": c(&f["linea"]), "origen": "firma"}));
        }
        for l in f["llamadas"].as_array().into_iter().flatten() {
            let args: Vec<String> = l["args"].as_array().into_iter().flatten().map(|a| {
                let m = a["modo"].as_str().unwrap_or("own");
                let e = a["expresion"].as_str().unwrap_or("");
                if a["llave"] == true { format!("llave {} ({m})", a["tipo_llave"].as_str().unwrap_or("")) } else if m == "own" { e.to_string() } else { format!("{m} {e}") }
            }).collect();
            conexiones.push(json!({"de": format!("f-{n}"), "a": format!("f-{}", l["fn"].as_str().unwrap_or("")), "efecto": "call", "lleva": args.join(", "),
                "codigo": c(&l["linea"]), "origen": "firma"}));
        }
        let declarados: Vec<&str> = f["efectos"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let restr: Vec<&Value> = f["restricciones"].as_array().into_iter().flatten().collect();
        let mut vistos = std::collections::HashSet::new();
        for u in f["usos_de_llave"].as_array().into_iter().flatten() {
            let ef = u["efecto"].as_str().unwrap_or("");
            if !vistos.insert(ef.to_string()) {
                continue;
            }
            let (rid, rn, rt) = recurso(ef);
            if !recursos.iter().any(|r| r.0 == rid) {
                recursos.push((rid.into(), rn.into(), rt.into()));
            }
            let carpeta = restr.iter().find(|r| r["a"] == u["variable"]).and_then(|r| r["carpeta"].as_str());
            conexiones.push(json!({"de": format!("f-{n}"), "a": rid, "efecto": ef,
                "lleva": carpeta.map(|x| format!("solo dentro de \"{x}\"")).unwrap_or_default(),
                "codigo": c(&u["linea"]), "origen": if declarados.contains(&ef) { "firma" } else { "analisis" }}));
        }
        for (k, tipo) in [("requires", "Antes de entrar"), ("ensures", "Al salir")] {
            for (i, r) in f[k].as_array().into_iter().flatten().enumerate() {
                let frase = r["frase"].as_str().filter(|x| !x.is_empty()).map(String::from).unwrap_or_else(|| r["codigo"].as_str().unwrap_or("").to_string());
                promesas.push(json!({"id": format!("{k}-{n}-{i}"), "frase": format!("{tipo} de {n}: {frase}"), "condicion": r["codigo"], "cumple": [format!("f-{n}")],
                    "pruebas": [], "estado": "sin prueba", "nota": "Nivel 1: se comprueba en cada ejecución; si no se cumple, el programa se para con este mensaje.",
                    "codigo": c(&f["linea"]), "origen": "firma"}));
            }
        }
    }
    for (rid, rn, rt) in &recursos {
        piezas.push(json!({"id": rid, "nombre": rn, "tipo": rt, "capa": "recursos", "que": format!("{rn} de la máquina. Solo se llega con una llave."), "origen": "firma"}));
    }
    // Datos: los tipos del programa, guardados en las funciones que los reciben o devuelven.
    let mut datos = Vec::new();
    for t in pm["tipos"].as_array().into_iter().flatten() {
        let tn = t["nombre"].as_str().unwrap_or("");
        let toca = |s: &str| s.split(|ch: char| !ch.is_alphanumeric() && ch != '_').any(|w| w == tn);
        let donde: Vec<String> = fns.iter().filter(|f| toca(f["devuelve"].as_str().unwrap_or(""))
            || f["parametros"].as_array().into_iter().flatten().any(|p| toca(p["tipo"].as_str().unwrap_or(""))))
            .map(|f| format!("f-{}", f["nombre"].as_str().unwrap_or(""))).collect();
        if donde.is_empty() {
            continue;
        }
        datos.push(json!({"id": format!("t-{tn}"), "nombre": tn, "sensible": false, "donde": donde,
            "vida": if t["clase"] == "enum" { "Una de varias formas fijas (enum): el comprobador obliga a tratar todas." } else { "Un registro (record): sus campos viajan juntos." },
            "ven": [], "origen": "firma"}));
    }
    // Recorrido: lo que hace main, en el orden en que está escrito.
    let mut pasos = Vec::new();
    if let Some(m) = fns.iter().find(|f| f["nombre"] == "main") {
        if !llaves.is_empty() {
            pasos.push((0, json!({"de": "quien", "a": "f-main", "tipo": "senal", "lleva": llaves.iter().map(|l| format!("Key[{l}]")).collect::<Vec<_>>().join(", "),
                "m": "Quien lo ejecuta entrega las llaves a main.", "codigo": c1(&m["linea"])})));
        }
        for l in m["llamadas"].as_array().into_iter().flatten() {
            let a = l["fn"].as_str().unwrap_or("");
            let callee = fns.iter().find(|f| f["nombre"] == a);
            pasos.push((l["linea"].as_u64().unwrap_or(0), json!({"de": "f-main", "a": format!("f-{a}"), "tipo": "peticion",
                "lleva": l["args"].as_array().into_iter().flatten().filter_map(|x| x["expresion"].as_str()).collect::<Vec<_>>().join(", "),
                "m": format!("main llama a {a}.{}", callee.and_then(|f| f["doc"].as_str()).filter(|d| !d.is_empty()).map(|d| format!(" {d}")).unwrap_or_default()),
                "codigo": c1(&l["linea"])})));
        }
        for u in m["usos_de_llave"].as_array().into_iter().flatten() {
            let ef = u["efecto"].as_str().unwrap_or("");
            let verbo = VERBO.iter().find(|v| v.0 == ef).map(|v| v.1).unwrap_or("usa");
            pasos.push((u["linea"].as_u64().unwrap_or(0), json!({"de": "f-main", "a": recurso(ef).0, "tipo": "externo", "lleva": ef,
                "m": format!("main {verbo} {} con la llave {}.", recurso(ef).1.to_lowercase(), u["llave"].as_str().unwrap_or("")), "codigo": c1(&u["linea"])})));
        }
    }
    pasos.sort_by_key(|p| p.0);
    let recorridos = if pasos.len() > 1 { vec![json!({"id": "ejecutar", "nombre": "Ejecutar el programa", "origen": "firma",
        "que": "Lo que hace main, en el orden del código.", "pasos": pasos.into_iter().map(|p| p.1).collect::<Vec<_>>()})] } else { vec![] };
    // Hallazgos: lo que dice el comprobador.
    let hallazgos: Vec<Value> = chk["diagnosticos"].as_array().into_iter().flatten().map(|d| {
        let f = d["donde"]["funcion"].as_str().unwrap_or("");
        let tipo = d["tipo"].as_str().unwrap_or("");
        let seguridad = ["llave", "efecto", "carpeta"].iter().any(|k| tipo.contains(k));
        let arreglo = d["arreglos"].as_array().and_then(|a| a.first()).and_then(|a| a["descripcion"].as_str()).unwrap_or("");
        json!({"tipo": if seguridad { "seguridad" } else if tipo.contains("sin_usar") { "muerto" } else { "otro" },
            "gravedad": if d["gravedad"] == "error" { if seguridad { "alta" } else { "media" } } else { "baja" },
            "frase": format!("{} ({})", d["mensaje"].as_str().unwrap_or(""), d["codigo"].as_str().unwrap_or("")),
            "piezas": if f.is_empty() { json!([]) } else { json!([format!("f-{f}")]) }, "codigo": c(&d["donde"]["linea"]),
            "verificado": true, "arreglo": arreglo, "estado": "abierto", "auto": true, "origen": "firma"})
    }).collect();
    let ok = chk["ok"] == true;
    let modulo = pm["modulo"].as_str().unwrap_or(id);
    let usadas: std::collections::HashSet<&str> = piezas.iter().filter_map(|p| p["capa"].as_str()).collect();
    let capas: Vec<Value> = [("quien", "Quien lo ejecuta"), ("entrada", "Entrada"), ("efectos", "Funciones con efectos"), ("puras", "Funciones puras"), ("recursos", "Recursos de la máquina")]
        .iter().filter(|(c, _)| usadas.contains(c)).map(|(c, n)| json!({"id": c, "nombre": n})).collect();
    json!({"version": 0,
        "sistema": {"id": id, "nombre": modulo, "pacto": true, "nivel": pm["nivel"],
            "que": format!("Programa Pacto de nivel {}. Mapa exacto: todo sale de las firmas y del comprobador{}.", pm["nivel"].as_u64().unwrap_or(1),
                if ok { ", que lo da por bueno" } else { ", que encuentra problemas (mira Auditar)" }),
            "fuente": {"ruta": ruta, "repo": "pacto"}},
        "capas": capas, "piezas": piezas, "conexiones": conexiones, "datos": datos, "promesas": promesas, "roles": [],
        "recorridos": recorridos, "cambios": [], "hallazgos": hallazgos})
}

/// El sistema de un fichero `.pacto`.
pub fn modelo(fichero: &Path, id: &str) -> Result<Value, String> {
    let f = fichero.canonicalize().map_err(|e| format!("{}: {e}", fichero.display()))?;
    let l = donde(&f).ok_or(SIN_PACTO)?;
    modelo_con(&l, &f, id)
}

fn modelo_con(l: &Lanzador, f: &Path, id: &str) -> Result<Value, String> {
    let s = f.to_string_lossy().to_string();
    let pm = prototipo(l, &["modelo", &s], "")?;
    let chk = prototipo(l, &["check", &s, "--json"], "").unwrap_or(json!({"ok": true, "diagnosticos": []}));
    Ok(traducir(id, &s, &pm, &chk))
}

fn llave_recurso(etiqueta: &str) -> &'static str {
    if etiqueta.contains("FsRead") || etiqueta.contains("FsWrite") { "disco" } else if etiqueta.contains("Clock") { "reloj" } else { "pantalla" }
}

/// La ejecución real del intérprete como recorrido (`origen: traza`), con los valores que viajaron.
pub fn recorrido_de_traza(t: &Value, negadas: &[String], cuando: &str) -> Value {
    let mut pila: Vec<String> = Vec::new();
    let mut pasos = Vec::new();
    let corto = |v: &Value| -> String { let s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string()); s.chars().take(120).collect() };
    for e in t["eventos"].as_array().into_iter().flatten() {
        if pasos.len() >= 300 {
            break;
        }
        let f = e["fn"].as_str().unwrap_or("");
        match e["t"].as_str().unwrap_or("") {
            "llamada" => {
                let args: Vec<String> = e["args"].as_object().into_iter().flatten().map(|(k, v)| {
                    let m = v["modo"].as_str().unwrap_or("own");
                    format!("{}{k} = {}", if m == "own" { String::new() } else { format!("{m} ") }, corto(&v["valor"]))
                }).collect();
                let de = e["desde"].as_str().map(|d| format!("f-{d}")).unwrap_or_else(|| "quien".into());
                pasos.push(json!({"de": de, "a": format!("f-{f}"), "tipo": if de == "quien" { "senal" } else { "peticion" }, "lleva": args.join(", "),
                    "m": if de == "quien" { format!("Quien lo ejecuta arranca main y le da {}.", if args.is_empty() { "nada".into() } else { args.join(", ") }) }
                             else { format!("{} llama a {f}.", e["desde"].as_str().unwrap_or("")) }}));
                pila.push(f.to_string());
            }
            "retorno" => {
                pila.pop();
                let a = pila.last().map(|x| format!("f-{x}")).unwrap_or_else(|| "quien".into());
                pasos.push(json!({"de": format!("f-{f}"), "a": a, "tipo": "respuesta", "lleva": corto(&e["valor"]), "m": format!("{f} devuelve {}.", corto(&e["valor"]))}));
            }
            "efecto" => {
                let ef = e["efecto"].as_str().unwrap_or("");
                let det: Vec<String> = e["detalle"].as_array().into_iter().flatten().map(&corto).collect();
                pasos.push(json!({"de": format!("f-{f}"), "a": recurso(ef).0, "tipo": "externo", "lleva": det.join(", "),
                    "m": format!("{f} usa {ef} con {}: {} → {}", corto(&e["llave"]), det.join(", "), corto(&e["resultado"]))}));
            }
            "restriccion" => {
                pasos.push(json!({"de": format!("f-{f}"), "a": llave_recurso(e["llave"].as_str().unwrap_or("")), "tipo": "senal", "lleva": corto(&e["nueva"]),
                    "m": format!("{f} restringe la llave: de {} a {}. Desde aquí no puede salir de ahí.", corto(&e["llave"]), corto(&e["nueva"]))}));
            }
            "contrato" => {
                let ok = e["ok"] == true;
                if !ok {
                    pasos.push(json!({"de": format!("f-{f}"), "a": format!("f-{f}"), "tipo": "senal", "lleva": corto(&e["texto"]),
                        "m": format!("No se cumple {} de {f}: {}", e["clase"].as_str().unwrap_or(""), corto(&e["texto"])), "problema": true}));
                }
            }
            "fallo" => {
                let de = if f.is_empty() { "f-main".to_string() } else { format!("f-{f}") };
                pasos.push(json!({"de": de.clone(), "a": de, "tipo": "senal", "lleva": e["codigo"], "m": format!("El programa se para: {} ({})", corto(&e["mensaje"]), e["codigo"].as_str().unwrap_or("")), "problema": true}));
            }
            _ => {}
        }
    }
    // Una llave negada no deja eventos: se cuenta con el diagnóstico.
    if pasos.is_empty() {
        if let Some(d) = t["diagnosticos"].as_array().and_then(|d| d.iter().rev().find(|x| x["gravedad"] == "ejecucion")) {
            pasos.push(json!({"de": "quien", "a": "f-main", "tipo": "senal", "lleva": d["codigo"], "m": format!("No arranca: {}", d["mensaje"].as_str().unwrap_or("")), "problema": true}));
        }
    }
    let salida = t["salida"].as_str().unwrap_or("");
    json!({"id": "traza", "nombre": format!("Ejecución real ({cuando})"), "origen": "traza",
        "que": format!("Lo que pasó al ejecutarlo de verdad{}. Termina con código {}.", if negadas.is_empty() { String::new() } else { format!(", negando {}", negadas.join(", ")) }, t["codigo"]),
        "salida": salida, "codigo_salida": t["codigo"], "negadas": negadas, "pasos": pasos})
}

/// Ejecuta un programa con el intérprete de Pacto (llaves limitadas a la carpeta de `donde`; con `negadas`,
/// esas llaves no se conceden) y devuelve su recorrido real.
pub fn ejecutar(fichero: &Path, negadas: &[String], entrada: &str, cuando: &str) -> Result<Value, String> {
    if entrada.len() > 64 * 1024 {
        return Err("Lo que se escribe por teclado no puede pasar de 64 KB.".into());
    }
    let f = fichero.canonicalize().map_err(|e| format!("{}: {e}", fichero.display()))?;
    let l = donde(&f).ok_or(SIN_PACTO)?;
    let s = f.to_string_lossy().to_string();
    let mut args = vec!["traza".to_string(), s];
    for n in negadas {
        if !n.chars().all(char::is_alphanumeric) {
            return Err(format!("Llave no válida: {n}"));
        }
        args.push("--deny".into());
        args.push(n.clone());
    }
    if !entrada.is_empty() {
        args.push("--stdin".into());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let t = prototipo(&l, &refs, entrada)?;
    let mut r = recorrido_de_traza(&t, negadas, cuando);
    if !entrada.is_empty() {
        r["entrada"] = json!(entrada);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un bucle sin fin, ejecutado como desde la pantalla: vuelve en unos 10 s con el fallo R0010 en vez de colgarse.
    /// Tarda eso, así que va aparte: cargo test -p pactocode-nucleo -- --ignored bucle_sin_fin
    #[test]
    #[ignore]
    fn un_bucle_sin_fin_no_cuelga() {
        let f = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fallos/f16_bucle_sin_fin.pacto");
        let t0 = std::time::Instant::now();
        let r = ejecutar(&f.canonicalize().unwrap(), &[], "", "ahora").expect("la traza debe volver");
        assert!(t0.elapsed() < PLAZO, "tardó {:?}", t0.elapsed());
        assert!(r["pasos"].as_array().unwrap().iter().any(|p| p["lleva"] == "R0010" && p["problema"] == true), "sin el paso del fallo R0010: {r}");
    }

    /// Con un binario `pacto` (aquí, uno de mentira que apunta sus argumentos), PactoCode lo lanza a él y no a python3.
    #[test]
    fn usa_el_binario_si_existe() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pactocode-binario-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prog = dir.join("gastos.pacto");
        std::fs::write(&prog, "module ej.gastos\nfn main() {}\n").unwrap();
        let bin = dir.join("pacto");
        let pm = r#"{"modulo": "ej.gastos", "nivel": 1, "llaves_pedidas": [], "tipos": [], "funciones": [{"nombre": "main", "doc": "", "linea": 2, "parametros": [], "devuelve": "()", "efectos": [], "pura": true, "requires": [], "ensures": [], "restricciones": [], "usos_de_llave": [], "llamadas": [], "explicacion": []}]}"#;
        std::fs::write(&bin, format!("#!/bin/sh\necho \"$@\" >> \"{}\"\nif [ \"$1\" = modelo ]; then echo '{pm}'; else echo '{{\"ok\": true, \"diagnosticos\": []}}'; fi\n",
                                     dir.join("llamadas").display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let f = prog.canonicalize().unwrap();
        let l = donde_con(&f, Some(bin.clone().into_os_string()), Some("".into())).expect("debe encontrar el binario");
        assert_eq!(l.programa, Programa::Binario(bin.clone()));
        assert_eq!(l.carpeta, dir.canonicalize().unwrap());
        let m = modelo_con(&l, &f, "gastos").expect("el binario da el modelo");
        assert!(m["piezas"].as_array().unwrap().iter().any(|p| p["id"] == "f-main"), "sin la pieza main: {m}");
        let llamadas = std::fs::read_to_string(dir.join("llamadas")).unwrap();
        assert_eq!(llamadas, format!("modelo {0}\ncheck {0} --json\n", f.display()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un binario sin permiso de ejecución no cuenta, y si el que hay no arranca (aquí, un fichero que no es un
    /// programa), se lanza el respaldo en su lugar.
    #[test]
    fn sin_binario_que_arranque_sigue_el_respaldo() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pactocode-respaldo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prog = dir.join("gastos.pacto");
        std::fs::write(&prog, "module ej.gastos\nfn main() {}\n").unwrap();
        let f = prog.canonicalize().unwrap();
        // Sin permiso de ejecución: no se elige.
        let quieto = dir.join("pacto-quieto");
        std::fs::write(&quieto, "#!/bin/sh\necho '{}'\n").unwrap();
        std::fs::set_permissions(&quieto, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(binario_con(None, Some(quieto.into_os_string()), Some("".into())), None);
        // Con permiso pero sin poder arrancar: se usa el respaldo (aquí, otro binario que sí da el modelo).
        let roto = dir.join("pacto-roto");
        std::fs::write(&roto, [0u8, 1, 2, 3]).unwrap();
        std::fs::set_permissions(&roto, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bueno = dir.join("pacto-bueno");
        let pm = r#"{"modulo": "ej.gastos", "nivel": 1, "llaves_pedidas": [], "tipos": [], "funciones": []}"#;
        std::fs::write(&bueno, format!("#!/bin/sh\nif [ \"$1\" = modelo ]; then echo '{pm}'; else echo '{{\"ok\": true, \"diagnosticos\": []}}'; fi\n")).unwrap();
        std::fs::set_permissions(&bueno, std::fs::Permissions::from_mode(0o755)).unwrap();
        let l = Lanzador { carpeta: dir.clone(), programa: Programa::Binario(roto), respaldo: Some(Programa::Binario(bueno)) };
        let m = modelo_con(&l, &f, "gastos").expect("el respaldo da el modelo");
        assert_eq!(m["sistema"]["id"], "gastos");
        // Sin respaldo, el error dice qué no se pudo lanzar.
        let solo = Lanzador { respaldo: None, ..l };
        assert!(modelo_con(&solo, &f, "gastos").unwrap_err().contains("No puedo lanzar"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn traduce_un_programa() {
        let pm = json!({"modulo": "ej.gastos", "nivel": 1, "llaves_pedidas": ["Console", "FsRead"], "tipos": [{"nombre": "Expense", "clase": "record"}],
            "funciones": [
                {"nombre": "total", "doc": "Suma.", "linea": 3, "parametros": [{"nombre": "xs", "modo": "ref", "tipo": "List[Expense]"}], "devuelve": "Int",
                 "efectos": [], "pura": true, "requires": [{"codigo": "n > 0", "frase": "al menos uno"}], "ensures": [], "restricciones": [], "usos_de_llave": [], "llamadas": [], "explicacion": []},
                {"nombre": "main", "doc": "", "linea": 9, "parametros": [], "devuelve": "Unit", "efectos": ["console.print", "fs.read"], "pura": false,
                 "requires": [], "ensures": [], "restricciones": [{"de": "disk", "a": "data", "carpeta": "datos", "linea": 10}],
                 "usos_de_llave": [{"variable": "data", "llave": "FsRead", "metodo": "read_text", "efecto": "fs.read", "linea": 11},
                                   {"variable": "out", "llave": "Console", "metodo": "print", "efecto": "console.print", "linea": 14}],
                 "llamadas": [{"fn": "total", "args": [{"modo": "ref", "expresion": "xs", "llave": false}], "linea": 12}], "explicacion": []}]});
        let chk = json!({"ok": true, "diagnosticos": []});
        let m = traducir("gastos", "/x/gastos.pacto", &pm, &chk);
        let ids: Vec<&str> = m["piezas"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
        assert_eq!(ids, ["quien", "f-total", "f-main", "disco", "pantalla"]);
        let pasos: Vec<&str> = m["recorridos"][0]["pasos"].as_array().unwrap().iter().filter_map(|p| p["a"].as_str()).collect();
        assert_eq!(pasos, ["f-main", "disco", "f-total", "pantalla"]);
        assert!(m["conexiones"].as_array().unwrap().iter().any(|c| c["a"] == "disco" && c["lleva"] == "solo dentro de \"datos\""));
        assert_eq!(m["promesas"][0]["frase"], "Antes de entrar de total: al menos uno");
        assert_eq!(m["datos"][0]["donde"], json!(["f-total"]));
        assert_eq!(crate::validar(&m), Vec::<String>::new());
    }

    #[test]
    fn traza_a_recorrido() {
        let t = json!({"codigo": 0, "salida": "ok\n", "eventos": [
            {"t": "llamada", "fn": "main", "desde": null, "args": {"out": {"modo": "own", "valor": "<llave Console>"}}},
            {"t": "llamada", "fn": "total", "desde": "main", "args": {"xs": {"modo": "ref", "valor": "[1]"}}},
            {"t": "retorno", "fn": "total", "valor": "1"},
            {"t": "efecto", "fn": "main", "efecto": "console.print", "llave": "<llave Console>", "detalle": ["\"ok\""], "resultado": "()"},
            {"t": "retorno", "fn": "main", "valor": "()"}]});
        let r = recorrido_de_traza(&t, &[], "ahora");
        let de_a: Vec<(String, String)> = r["pasos"].as_array().unwrap().iter().map(|p| (p["de"].as_str().unwrap().into(), p["a"].as_str().unwrap().into())).collect();
        assert_eq!(de_a, [("quien", "f-main"), ("f-main", "f-total"), ("f-total", "f-main"), ("f-main", "pantalla"), ("f-main", "quien")]
            .map(|(a, b)| (a.to_string(), b.to_string())));
    }
}
