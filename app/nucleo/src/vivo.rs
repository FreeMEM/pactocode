//! El estado real de una infraestructura Proxmox (contenedores, nodos, copias PBS) y de sus alertas de Grafana,
//! pasado al modelo como `pieza.estado` y `alerta.estado`. Solo traduce: los datos los trae `escritorio::vivo`
//! por ssh, con un guion fijo que solo lee.
use serde_json::{json, Value};

const DIAS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// Cada cuánto toca una copia, en horas, según el calendario de Proxmox:
/// "2:00" (cada día), "sun 01:00" (cada semana), "mon,thu 02:00" (dos por semana),
/// "2,6,10,14,18,22:30" (seis al día), "*/4:00" (cada cuatro horas), "mon..fri 03:00" (laborables).
pub fn periodo_horas(cal: &str) -> f64 {
    let c = cal.trim().to_lowercase();
    let primera = c.split_whitespace().next().unwrap_or("");
    if DIAS.iter().any(|d| primera.starts_with(d)) {
        if primera.contains("..") {
            return 24.0 * 3.0; // laborables: el hueco más largo es el fin de semana
        }
        return 168.0 / primera.split(',').count().max(1) as f64;
    }
    let horas = c.split(':').next().unwrap_or("");
    if let Some(n) = horas.strip_prefix("*/").and_then(|n| n.parse::<f64>().ok()).filter(|n| *n > 0.0) {
        return n;
    }
    24.0 / horas.split(',').count().max(1) as f64
}

/// "45 min", "5 h", "3 días".
pub fn hace(h: f64) -> String {
    if h < 1.0 {
        format!("{} min", (h * 60.0).round().max(1.0))
    } else if h < 48.0 {
        format!("{} h", h.round())
    } else {
        format!("{} días", (h / 24.0).round())
    }
}

fn cada(per: f64) -> String {
    if (per - 168.0).abs() < 0.5 {
        "cada semana".into()
    } else if (per - 24.0).abs() < 0.5 {
        "cada día".into()
    } else if per > 24.0 && (per / 24.0).fract() < 0.01 {
        format!("cada {} días", (per / 24.0).round())
    } else {
        format!("cada {} h", (per * 10.0).round() / 10.0)
    }
}

fn pct(a: &Value, b: &Value) -> Option<f64> {
    let (a, b) = (a.as_f64()?, b.as_f64()?);
    (b > 0.0).then(|| 100.0 * a / b)
}

fn ord(s: &str) -> u8 {
    match s {
        "caida" | "parada" => 3,
        "aviso" => 2,
        "ok" => 1,
        _ => 0,
    }
}

/// La pieza de un contenedor: por id `ct{vmid}` o por un alias "CT{vmid}".
fn pieza_ct(m: &Value, vmid: &str) -> Option<usize> {
    let id = format!("ct{vmid}");
    m["piezas"].as_array()?.iter().position(|p| {
        p["id"].as_str() == Some(id.as_str())
            || p["alias"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str().is_some_and(|s| s.eq_ignore_ascii_case(&id))))
    })
}

fn pieza_por(m: &Value, f: impl Fn(&Value) -> bool) -> Option<usize> {
    m["piezas"].as_array()?.iter().position(f)
}

/// Los trabajos de copia que cubren un contenedor (por lista, o "todos" sin excluirlo).
fn trabajos_de<'a>(d: &'a Value, vmid: &str) -> Vec<&'a Value> {
    let en = |lista: &Value| lista.as_str().is_some_and(|s| s.split(',').any(|x| x.trim() == vmid));
    d["trabajos"].as_array().into_iter().flatten()
        .filter(|j| j["enabled"].as_i64().unwrap_or(1) != 0)
        .filter(|j| en(&j["vmid"]) || (j["all"].as_i64() == Some(1) && !en(&j["exclude"])))
        .collect()
}

/// Pone en el modelo lo que se ha leído y devuelve el resumen, una línea por cosa que importa.
/// La primera línea es el titular ("25 contenedores: 25 en marcha…").
pub fn aplicar(m: &mut Value, d: &Value, ahora: u64) -> Vec<String> {
    let mut lineas = Vec::new();
    let mut mal: Vec<String> = Vec::new();
    let mut vistos = std::collections::HashSet::new();
    let mut fuera_del_mapa = Vec::new();
    let (mut marcha, mut paradas) = (0, 0);
    let nombre_de = |m: &Value, i: usize| m["piezas"][i]["nombre"].as_str().unwrap_or("").to_string();

    for v in d["vms"].as_array().into_iter().flatten() {
        let vmid = match &v["vmid"] { Value::Number(n) => n.to_string(), Value::String(s) => s.clone(), _ => continue };
        let corre = v["status"].as_str() == Some("running");
        if corre { marcha += 1 } else { paradas += 1 }
        let Some(i) = pieza_ct(m, &vmid) else {
            fuera_del_mapa.push(format!("CT{vmid} ({})", v["name"].as_str().unwrap_or("?")));
            continue;
        };
        vistos.insert(i);
        let mut salud = if corre { "ok" } else { "parada" };
        let mut partes: Vec<String> = Vec::new();
        let mut avisos: Vec<String> = Vec::new();
        if corre {
            let up = v["uptime"].as_f64().unwrap_or(0.0) / 3600.0;
            partes.push(format!("en marcha desde hace {}", hace(up)));
            if let Some(p) = pct(&v["mem"], &v["maxmem"]) {
                partes.push(format!("memoria {:.0} %", p));
                if p >= 90.0 { avisos.push(format!("memoria al {:.0} %", p)) }
            }
        } else {
            partes.push("parado".into());
        }
        if let Some(p) = pct(&v["disk"], &v["maxdisk"]) {
            partes.push(format!("disco {:.0} %", p));
            if p >= 90.0 { avisos.push(format!("disco al {:.0} %", p)) }
        }
        let trabajos = trabajos_de(d, &vmid);
        if trabajos.is_empty() {
            avisos.push("no tiene copia programada".into());
        } else {
            // Vale con que uno de sus trabajos esté al día.
            let mut mejor: Option<(f64, f64, String)> = None; // (retraso relativo, edad h, texto)
            for j in &trabajos {
                let per = periodo_horas(j["schedule"].as_str().unwrap_or("0:00"));
                let alm = j["storage"].as_str().unwrap_or("");
                let ult = d["copias"][alm][&vmid]["ultima"].as_f64().filter(|x| *x > 0.0);
                let (edad, txt) = match ult {
                    Some(t) => {
                        let edad = (ahora as f64 - t).max(0.0) / 3600.0;
                        (edad, format!("copia hace {} ({}, en {alm})", hace(edad), cada(per)))
                    }
                    None => (f64::INFINITY, format!("ninguna copia en {alm} (toca {})", cada(per))),
                };
                let rel = edad / (per * 1.15 + 1.0);
                if mejor.as_ref().is_none_or(|b| rel < b.0) { mejor = Some((rel, edad, txt)) }
            }
            let (rel, _, txt) = mejor.unwrap();
            if rel > 1.0 { avisos.push(format!("copia atrasada: {txt}")) } else { partes.push(txt) }
        }
        if salud == "ok" && !avisos.is_empty() { salud = "aviso" }
        let detalle = if avisos.is_empty() { partes.join(" · ") } else { format!("{}. {}", avisos.join("; "), partes.join(" · ")) };
        if salud != "ok" { mal.push(format!("{}: {}", nombre_de(m, i), if avisos.is_empty() { "parado".into() } else { avisos.join("; ") })) }
        m["piezas"][i]["estado"] = json!({"salud": salud, "detalle": detalle, "ts": ahora, "fuente": "proxmox"});
    }

    // Contenedores que el mapa tenía y el clúster ya no.
    let n_piezas = m["piezas"].as_array().map_or(0, |v| v.len());
    for i in 0..n_piezas {
        let p = &m["piezas"][i];
        let es_ct = p["tipo"] == "contenedor" && p["id"].as_str().is_some_and(|s| s.len() > 2 && s.starts_with("ct") && s[2..].chars().all(|c| c.is_ascii_digit()));
        if es_ct && !vistos.contains(&i) && d["vms"].as_array().is_some_and(|v| !v.is_empty()) {
            mal.push(format!("{}: no está en el clúster", nombre_de(m, i)));
            m["piezas"][i]["estado"] = json!({"salud": "aviso", "detalle": "No está en el clúster: ¿lo han borrado o movido de nodo?", "ts": ahora, "fuente": "proxmox"});
        }
    }

    for n in d["nodos"].as_array().into_iter().flatten() {
        let nombre = n["node"].as_str().unwrap_or("");
        let Some(i) = pieza_por(m, |p| p["id"].as_str() == Some(nombre) || (p["tipo"] == "nodo" && p["nombre"].as_str() == Some(nombre))) else { continue };
        let vivo = n["status"].as_str() == Some("online");
        let mut partes = vec![if vivo { "conectado".to_string() } else { "sin conexión".to_string() }];
        if let Some(c) = n["cpu"].as_f64() { partes.push(format!("procesador {:.0} %", c * 100.0)) }
        if let Some(p) = pct(&n["mem"], &n["maxmem"]) { partes.push(format!("memoria {:.0} %", p)) }
        let salud = if vivo { "ok" } else { "caida" };
        if !vivo { mal.push(format!("{nombre}: sin conexión")) }
        m["piezas"][i]["estado"] = json!({"salud": salud, "detalle": partes.join(" · "), "ts": ahora, "fuente": "proxmox"});
    }

    // El almacén de copias: la pieza de tipo "copias".
    let pbs: Vec<&Value> = d["almacenes"].as_array().into_iter().flatten().filter(|a| a["type"] == "pbs").collect();
    if !pbs.is_empty() {
        if let Some(i) = pieza_por(m, |p| p["tipo"] == "copias") {
            let mut salud = "ok";
            let mut partes = Vec::new();
            for a in &pbs {
                let nombre = a["storage"].as_str().unwrap_or("?");
                let n: u64 = d["copias"][nombre].as_object().map_or(0, |o| o.values().filter_map(|x| x["n"].as_u64()).sum());
                let uso = pct(&a["used"], &a["total"]);
                let activo = a["active"].as_i64().unwrap_or(1) != 0;
                partes.push(format!("{nombre}: {n} copias{}{}", uso.map(|u| format!(", {:.0} % lleno", u)).unwrap_or_default(), if activo { "" } else { ", NO RESPONDE" }));
                if !activo { salud = "caida"; mal.push(format!("{nombre}: el almacén de copias no responde")) }
                else if uso.is_some_and(|u| u >= 85.0) { if ord(salud) < ord("aviso") { salud = "aviso" } mal.push(format!("{nombre}: {:.0} % lleno", uso.unwrap())) }
            }
            m["piezas"][i]["estado"] = json!({"salud": salud, "detalle": partes.join(" · "), "ts": ahora, "fuente": "proxmox"});
        }
    }

    // Alertas de Grafana: por uid, que es el id de la alerta en el mapa.
    let mut disparadas = Vec::new();
    let mut nuevas = Vec::new();
    let mut en_grafana = std::collections::HashSet::new();
    if let Some(reglas) = d["reglas"].as_array() {
        for r in reglas {
            let uid = r["uid"].as_str().unwrap_or("");
            en_grafana.insert(uid.to_string());
            let estado = match r["state"].as_str() { Some("firing") | Some("alerting") => "disparada", Some("pending") => "pendiente", _ => "ok" };
            let Some(a) = m["alertas"].as_array_mut().and_then(|v| v.iter_mut().find(|a| a["id"].as_str() == Some(uid))) else {
                nuevas.push(r["name"].as_str().unwrap_or(uid).to_string());
                continue;
            };
            a["estado"] = json!(estado);
            a["ts"] = json!(ahora);
            match (estado, r["activeAt"].as_str()) {
                ("ok", _) => { a.as_object_mut().map(|o| o.remove("desde")); }
                (_, Some(t)) => a["desde"] = json!(t),
                _ => {}
            }
            if estado == "disparada" { disparadas.push(a["nombre"].as_str().unwrap_or(uid).to_string()) }
        }
    }
    let sin_desplegar: Vec<String> = if en_grafana.is_empty() { vec![] } else {
        m["alertas"].as_array().into_iter().flatten()
            .filter(|a| a["id"].as_str().is_some_and(|id| !en_grafana.contains(id)))
            .map(|a| a["nombre"].as_str().or(a["id"].as_str()).unwrap_or("").to_string()).collect()
    };

    // Titular.
    let n_reglas = d["reglas"].as_array().map_or(0, |v| v.len());
    let mut tit = format!("{} contenedores: {marcha} en marcha", marcha + paradas);
    if paradas > 0 { tit += &format!(", {paradas} parados") }
    if !d["reglas"].is_null() {
        tit += &format!(". {n_reglas} alertas en Grafana: {}", if disparadas.is_empty() { "ninguna saltando".to_string() } else { format!("{} saltando", disparadas.len()) });
    }
    tit += if mal.is_empty() { ". Todo en orden." } else { "." };
    lineas.push(tit);
    for x in &mal { lineas.push(format!("- {x}")) }
    for x in &disparadas { lineas.push(format!("- Saltando: {x}")) }
    if let Some(e) = d["error_grafana"].as_str() { lineas.push(format!("No he podido leer Grafana: {e}")) }
    if !fuera_del_mapa.is_empty() {
        lineas.push(format!("En el clúster y no en el mapa: {}.", fuera_del_mapa.join(", ")));
        let frase = format!("El clúster tiene contenedores que el mapa no enseña: {}. Lo que no sale en el mapa no se ve en Operar.", fuera_del_mapa.join(", "));
        let hs = m["hallazgos"].as_array_mut();
        if let Some(hs) = hs {
            hs.retain(|h| !(h["origen"] == "vivo" && h["tipo"] == "incompleto"));
            hs.push(json!({"tipo": "incompleto", "gravedad": "baja", "frase": frase, "auto": true, "origen": "vivo", "verificado": true,
                "arreglo": "Añadir la pieza al mapa (el agente, con cambiar_modelo), con su capa y sus conexiones."}));
        }
    } else if let Some(hs) = m["hallazgos"].as_array_mut() {
        hs.retain(|h| !(h["origen"] == "vivo" && h["tipo"] == "incompleto"));
    }
    if !nuevas.is_empty() {
        lineas.push(format!("{} alertas de Grafana no están en el mapa: {}.", nuevas.len(), nuevas.iter().take(5).cloned().collect::<Vec<_>>().join(", ")));
    }
    if !sin_desplegar.is_empty() {
        lineas.push(format!("{} alertas del mapa no están en Grafana (¿sin desplegar?): {}.", sin_desplegar.len(), sin_desplegar.iter().take(5).cloned().collect::<Vec<_>>().join(", ")));
    }
    m["sistema"]["vivo"]["leido"] = json!(ahora);
    m["sistema"]["vivo"]["resumen"] = json!(lineas[0]);
    lineas
}

/// Una máquina suelta (servidor2): su salud, la de su sonda externa y la limpieza de sus almacenes de copias.
pub fn aplicar_maquina(m: &mut Value, d: &Value, pieza: &str, sonda: Option<&str>, ahora: u64) -> Vec<String> {
    let mut lineas = Vec::new();
    let nombre = d["nombre"].as_str().unwrap_or(pieza).to_string();
    let mut avisos = Vec::new();
    let mut partes = vec![format!("en marcha desde hace {}", hace(d["arriba"].as_f64().unwrap_or(0.0) / 3600.0))];
    if let (Some(c), Some(n)) = (d["carga"].as_f64(), d["nucleos"].as_f64()) {
        partes.push(format!("carga {:.2}", c));
        if n > 0.0 && c / n > 0.9 { avisos.push(format!("carga alta ({c:.1} con {n} núcleos)")) }
    }
    if let Some(p) = pct(&d["disco"]["usado"], &d["disco"]["total"]) {
        partes.push(format!("disco del sistema {:.0} %", p));
        if p >= 85.0 { avisos.push(format!("disco del sistema al {:.0} %", p)) }
    }
    for a in d["pbs"].as_array().into_iter().flatten() {
        let n = a["nombre"].as_str().unwrap_or("?");
        if let Some(p) = pct(&a["usado"], &a["total"]) {
            partes.push(format!("almacén {n} {:.0} %", p));
            if p >= 85.0 { avisos.push(format!("almacén de copias {n} al {:.0} %", p)) }
        }
        match a["limpieza"]["estado"].as_str() {
            Some("OK") => {}
            Some(e) => avisos.push(format!("la última limpieza del almacén {n} acabó en {e}")),
            None => {}
        }
        if let Some(t) = a["limpieza"]["fin"].as_f64() {
            let h = (ahora as f64 - t) / 3600.0;
            if h > 26.0 { avisos.push(format!("el almacén {n} lleva {} sin limpieza", hace(h))) }
        }
    }
    let salud = if avisos.is_empty() { "ok" } else { "aviso" };
    for x in &avisos { lineas.push(format!("- {nombre}: {x}")) }
    let detalle = if avisos.is_empty() { partes.join(" · ") } else { format!("{}. {}", avisos.join("; "), partes.join(" · ")) };
    if let Some(p) = m["piezas"].as_array_mut().and_then(|v| v.iter_mut().find(|p| p["id"].as_str() == Some(pieza))) {
        p["estado"] = json!({"salud": salud, "detalle": detalle, "ts": ahora, "fuente": "ssh"});
    }
    // La sonda externa: cada comprobación con su estado; las que fallan, con desde cuándo.
    if let (Some(sid), Some(s)) = (sonda, d.get("sonda")) {
        let mut mal = Vec::new();
        let mut bien = 0;
        for (k, c) in s["comprobaciones"].as_object().into_iter().flatten() {
            if c["estado"].as_str() == Some("ok") { bien += 1 } else { mal.push(k.trim_end_matches(')').trim().to_string()) }
        }
        let viva = s["temporizador"].as_str() == Some("active");
        let ultima = s["ultima"].as_f64().map(|t| (ahora as f64 - t) / 3600.0);
        let atrasada = ultima.is_some_and(|h| h > 0.5);
        let (salud, det) = if !viva || atrasada {
            ("caida", format!("La sonda no está pasando{}: nadie vigila al vigilante.", ultima.map(|h| format!(" (última vez hace {})", hace(h))).unwrap_or_default()))
        } else if !mal.is_empty() {
            ("aviso", format!("{} de {} comprobaciones fallan: {}. Solo avisa al cambiar de estado, así que lleva callada desde el primer aviso.", mal.len(), mal.len() + bien, mal.join(", ")))
        } else {
            ("ok", format!("{bien} comprobaciones bien, la última hace {}.", hace(ultima.unwrap_or(0.0))))
        };
        if salud != "ok" { lineas.push(format!("- Sonda externa: {}", det)) }
        if let Some(p) = m["piezas"].as_array_mut().and_then(|v| v.iter_mut().find(|p| p["id"].as_str() == Some(sid))) {
            p["estado"] = json!({"salud": salud, "detalle": det, "ts": ahora, "fuente": "ssh"});
        }
    }
    lineas
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn maquina_con_sonda_que_falla() {
        let ahora = 2_000_000u64;
        let mut m = json!({"piezas": [{"id": "servidor2", "nombre": "servidor2"}, {"id": "sonda", "nombre": "Sonda"}]});
        let d = json!({"nombre": "servidor2", "arriba": 86400.0 * 22.0, "carga": 0.5, "nucleos": 8, "disco": {"usado": 86, "total": 100},
            "sonda": {"temporizador": "active", "ultima": ahora - 120, "comprobaciones": {"App": {"estado": "ok"}, "Panel de servidor1": {"estado": "fallo"}}},
            "pbs": [{"nombre": "parques", "usado": 70, "total": 100, "limpieza": {"estado": "OK", "fin": ahora - 3600 * 4}}]});
        let l = aplicar_maquina(&mut m, &d, "servidor2", Some("sonda"), ahora);
        assert_eq!(m["piezas"][0]["estado"]["salud"], "aviso");
        assert!(m["piezas"][0]["estado"]["detalle"].as_str().unwrap().contains("disco del sistema al 86"));
        assert_eq!(m["piezas"][1]["estado"]["salud"], "aviso");
        assert!(m["piezas"][1]["estado"]["detalle"].as_str().unwrap().contains("Panel de servidor1"));
        assert_eq!(l.len(), 2, "{l:?}");
    }

    #[test]
    fn calendarios() {
        assert_eq!(periodo_horas("2:00"), 24.0);
        assert_eq!(periodo_horas("sun 01:00"), 168.0);
        assert_eq!(periodo_horas("mon,thu 02:00"), 84.0);
        assert_eq!(periodo_horas("2,6,10,14,18,22:30"), 4.0);
        assert_eq!(periodo_horas("*/4:00"), 4.0);
        assert_eq!(periodo_horas("mon..fri 03:00"), 72.0);
    }

    #[test]
    fn copia_semanal_no_es_atraso_y_parado_se_ve() {
        let ahora = 1_000_000_000u64;
        let mut m = json!({"sistema": {"vivo": {"ssh": "x"}}, "piezas": [
            {"id": "ct108", "nombre": "prod-celery", "tipo": "contenedor"},
            {"id": "ct101", "nombre": "parques", "tipo": "contenedor"},
            {"id": "ct102", "nombre": "devel", "tipo": "contenedor"},
            {"id": "ct200", "nombre": "viejo", "tipo": "contenedor"},
            {"id": "servidor1", "nombre": "servidor1", "tipo": "nodo"},
            {"id": "pbs", "nombre": "Copias", "tipo": "copias"}],
            "alertas": [{"id": "a1", "nombre": "Uno"}, {"id": "a2", "nombre": "Dos", "estado": "disparada", "desde": "x"}, {"id": "a3", "nombre": "Tres"}],
            "hallazgos": []});
        let h = |x: f64| ahora as f64 - x * 3600.0;
        let d = json!({
            "vms": [
                {"vmid": 108, "name": "prod-celery", "status": "running", "mem": 47, "maxmem": 100, "disk": 1, "maxdisk": 4, "uptime": 3600},
                {"vmid": 101, "name": "parques", "status": "running", "mem": 95, "maxmem": 100, "disk": 1, "maxdisk": 4, "uptime": 3600},
                {"vmid": 102, "name": "devel", "status": "stopped", "disk": 1, "maxdisk": 4},
                {"vmid": 125, "name": "entrega", "status": "running"}],
            "nodos": [{"node": "servidor1", "status": "online", "cpu": 0.06, "mem": 56, "maxmem": 100}],
            "trabajos": [{"storage": "pbs1", "schedule": "sun 01:00", "vmid": "108"}, {"storage": "pbs1", "schedule": "2:00", "vmid": "101,102"}],
            "copias": {"pbs1": {"108": {"ultima": h(78.6), "n": 3}, "101": {"ultima": h(30.0), "n": 9}}},
            "almacenes": [{"storage": "pbs1", "type": "pbs", "used": 73, "total": 100, "active": 1}],
            "reglas": [{"uid": "a1", "state": "firing", "activeAt": "2026-12-16T07:00:00Z"}, {"uid": "a2", "state": "inactive"}, {"uid": "nueva", "name": "Nueva", "state": "inactive"}]});
        let l = aplicar(&mut m, &d, ahora);
        let est = |id: &str| m["piezas"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap()["estado"].clone();
        assert_eq!(est("ct108")["salud"], "ok", "{}", est("ct108"));
        assert!(est("ct108")["detalle"].as_str().unwrap().contains("cada semana"));
        let g = est("ct101");
        assert_eq!(g["salud"], "aviso");
        assert!(g["detalle"].as_str().unwrap().contains("memoria al 95"), "{g}");
        assert!(g["detalle"].as_str().unwrap().contains("copia atrasada"), "{g}");
        assert_eq!(est("ct102")["salud"], "parada");
        assert_eq!(est("ct200")["salud"], "aviso");
        assert_eq!(est("servidor1")["salud"], "ok");
        assert!(est("pbs")["detalle"].as_str().unwrap().contains("12 copias, 73 % lleno"));
        assert_eq!(m["alertas"][0]["estado"], "disparada");
        assert_eq!(m["alertas"][0]["desde"], "2026-12-16T07:00:00Z");
        assert_eq!(m["alertas"][1]["estado"], "ok");
        assert!(m["alertas"][1].get("desde").is_none());
        assert!(l[0].starts_with("4 contenedores: 3 en marcha, 1 parados. 3 alertas en Grafana: 1 saltando"), "{}", l[0]);
        assert!(l.iter().any(|x| x.contains("CT125 (entrega)")));
        assert!(l.iter().any(|x| x.contains("1 alertas de Grafana no están en el mapa: Nueva")));
        assert!(l.iter().any(|x| x.contains("1 alertas del mapa no están en Grafana") && x.contains("Tres")));
        assert_eq!(m["hallazgos"].as_array().unwrap().len(), 1);
        // Leer otra vez no duplica el hallazgo.
        aplicar(&mut m, &d, ahora);
        assert_eq!(m["hallazgos"].as_array().unwrap().len(), 1);
    }
}
