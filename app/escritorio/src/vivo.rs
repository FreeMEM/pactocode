//! Lee el estado real de una infraestructura por ssh y lo pone en su modelo (`nucleo::vivo`).
//!
//! Se configura en el modelo, `sistema.vivo`:
//! `{"ssh": "root@servidor", "grafana": {"ct": 111, "usuario": "admin", "clave": "/root/secrets/grafana-admin.pass"}}`.
//! PactoCode no guarda contraseñas: entra con la llave ssh de la persona y la clave de Grafana se lee dentro
//! del servidor, sin salir de él. El guion que se ejecuta allí es fijo y solo lee (pvesh get, la API de Grafana).
use crate::mcp::{fuente, guardar};
use crate::servidor::Estado;
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

const GUION: &str = r#"
import json, subprocess
CONF = json.loads(bytes.fromhex(CONF_HEX).decode())
def pv(*a):
    try:
        r = subprocess.run(["pvesh", "get", *a, "--output-format", "json"], capture_output=True, text=True, timeout=60)
        return json.loads(r.stdout) if r.returncode == 0 else None
    except Exception:
        return None
def coge(x, ks):
    return {k: x.get(k) for k in ks}
out = {
    "vms": [coge(v, ("vmid", "name", "status", "cpu", "mem", "maxmem", "disk", "maxdisk", "uptime", "node", "type")) for v in pv("/cluster/resources", "--type", "vm") or []],
    "nodos": [coge(n, ("node", "status", "cpu", "mem", "maxmem", "uptime")) for n in pv("/cluster/resources", "--type", "node") or []],
    "trabajos": [coge(j, ("id", "storage", "schedule", "enabled", "vmid", "all", "exclude")) for j in pv("/cluster/backup") or []],
}
alm, copias = [], {}
for n in out["nodos"]:
    if n.get("status") != "online":
        continue
    for s in pv("/nodes/%s/storage" % n["node"], "--content", "backup") or []:
        if s.get("storage") in copias:
            continue
        alm.append(coge(s, ("storage", "type", "total", "used", "active")))
        c = {}
        for b in pv("/nodes/%s/storage/%s/content" % (n["node"], s["storage"]), "--content", "backup") or []:
            x = c.setdefault(str(b.get("vmid")), {"ultima": 0, "n": 0})
            x["n"] += 1
            x["ultima"] = max(x["ultima"], b.get("ctime") or 0)
        copias[s["storage"]] = c
out["almacenes"], out["copias"] = alm, copias
g = CONF.get("grafana")
if g:
    try:
        clave = open(g.get("clave", "/root/secrets/grafana-admin.pass")).read().strip()
        cmd = ["curl", "-s", "-m", "20", "-u", "%s:%s" % (g.get("usuario", "admin"), clave),
               "http://127.0.0.1:%d/api/prometheus/grafana/api/v1/rules" % int(g.get("puerto", 3000))]
        if g.get("ct"):
            cmd = ["pct", "exec", str(int(g["ct"])), "--"] + cmd
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=40)
        d = json.loads(r.stdout)
        reglas = []
        for gr in d["data"]["groups"]:
            for x in gr["rules"]:
                act = sorted(a.get("activeAt") for a in (x.get("alerts") or []) if a.get("activeAt") and not a["activeAt"].startswith("0001"))
                reglas.append({"uid": x.get("uid"), "name": x.get("name"), "state": x.get("state"), "activeAt": act[0] if act else None})
        out["reglas"] = reglas
    except Exception as e:
        out["error_grafana"] = type(e).__name__
print(json.dumps(out))
"#;

/// Una máquina suelta (servidor2): su disco y carga, la sonda externa (systemd y sus ficheros de estado) y los almacenes
/// de Proxmox Backup Server con su última limpieza. Todo lectura.
const GUION_MAQUINA: &str = r#"
import json, os, subprocess, shutil, time
def run(*a):
    try:
        r = subprocess.run(list(a), capture_output=True, text=True, timeout=40)
        return r.stdout if r.returncode == 0 else None
    except Exception:
        return None
out = {"nombre": os.uname().nodename, "carga": os.getloadavg()[0], "nucleos": os.cpu_count()}
try:
    out["arriba"] = float(open("/proc/uptime").read().split()[0])
except Exception:
    pass
d = shutil.disk_usage("/")
out["disco"] = {"usado": d.used, "total": d.used + d.free}  # como df: lo reservado para root no cuenta como libre
if run("systemctl", "cat", "sonda-externa.timer") is not None:
    act = (run("systemctl", "is-active", "sonda-externa.timer") or "").strip()
    props = dict(l.split("=", 1) for l in (run("systemctl", "show", "sonda-externa.service", "-p", "Result", "-p", "ExecMainStatus") or "").splitlines() if "=" in l)
    est, ultima = {}, None
    base = "/var/lib/sonda-externa"
    for f in sorted(os.listdir(base)) if os.path.isdir(base) else []:
        t = open(os.path.join(base, f)).read().strip()
        if f == "ultima_ejecucion":
            ultima = int(t) if t.isdigit() else None
        else:
            est[f.replace("__", " (").replace("_", " ").strip()] = {"estado": t, "desde": int(os.path.getmtime(os.path.join(base, f)))}
    out["sonda"] = {"temporizador": act, "resultado": props.get("Result"), "salida": props.get("ExecMainStatus"), "ultima": ultima, "comprobaciones": est}
if shutil.which("proxmox-backup-manager"):
    alm = []
    for a in json.loads(run("proxmox-backup-manager", "datastore", "list", "--output-format", "json") or "[]"):
        x = {"nombre": a.get("name"), "comentario": a.get("comment")}
        try:
            u = shutil.disk_usage(a["path"]); x["usado"], x["total"] = u.used, u.used + u.free
        except Exception:
            pass
        try:
            g = json.loads(run("proxmox-backup-manager", "garbage-collection", "status", a["name"], "--output-format", "json") or "{}")
            x["limpieza"] = {"estado": g.get("last-run-state"), "fin": g.get("last-run-endtime")}
        except Exception:
            pass
        alm.append(x)
    out["pbs"] = alm
print(json.dumps(out))
"#;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Quién: solo `usuario@máquina` con letras, números, punto, guion y guion bajo; nunca algo que ssh lea como opción.
fn destino_valido(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.len() < 120 && s.chars().all(|c| c.is_ascii_alphanumeric() || "@._-".contains(c))
}

/// Trae por ssh un registro de acceso (`sistema.registro`: {ssh, ct?, fichero}) a `carpeta`, con su mismo nombre y
/// permisos 0600. Solo lee: `cat` del fichero, dentro del contenedor si hay `ct`. Quien lo llama lo borra al acabar.
pub fn traer_registro(conf: &Value, carpeta: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let destino = conf["ssh"].as_str().unwrap_or("");
    if !destino_valido(destino) {
        return Err(format!("sistema.registro.ssh no es un destino válido (\"{destino}\")."));
    }
    let fichero = conf["fichero"].as_str().unwrap_or("");
    let bueno = fichero.starts_with('/') && !fichero.contains("..") && fichero.len() < 300
        && fichero.chars().all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c));
    if !bueno {
        return Err(format!("sistema.registro.fichero no es una ruta válida (\"{fichero}\")."));
    }
    let mut args: Vec<String> = ["120", "ssh", "-o", "ConnectTimeout=15", "-o", "BatchMode=yes", "--", destino].iter().map(|s| s.to_string()).collect();
    if let Some(ct) = conf["ct"].as_u64() {
        args.extend(["pct".into(), "exec".into(), ct.to_string(), "--".into()]);
    }
    args.extend(["cat".into(), fichero.into()]);
    let sal = Command::new("timeout").args(&args).output().map_err(|e| format!("No puedo lanzar ssh: {e}"))?;
    if !sal.status.success() {
        let err = String::from_utf8_lossy(&sal.stderr);
        return Err(format!("No he podido leer {fichero} en {destino}: {}", err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("sin detalle")));
    }
    std::fs::create_dir_all(carpeta).map_err(|e| e.to_string())?;
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(carpeta, std::fs::Permissions::from_mode(0o700));
    let nombre = std::path::Path::new(fichero).file_name().and_then(|x| x.to_str()).unwrap_or("registro.log");
    let p = carpeta.join(nombre);
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&p).map_err(|e| e.to_string())?;
    f.write_all(&sal.stdout).map_err(|e| e.to_string())?;
    Ok(p)
}

fn atrasadas(m: &Value, datos: &Value) -> Option<String> {
    let ids: std::collections::HashSet<&str> = m["alertas"].as_array()?.iter().filter_map(|a| a["id"].as_str()).collect();
    let faltan: Vec<&str> = datos["reglas"].as_array()?.iter().filter_map(|r| r["uid"].as_str()).filter(|u| !ids.contains(u)).collect();
    let ruta = m["sistema"]["fuente"]["ruta"].as_str()?;
    if faltan.is_empty() || !std::path::Path::new(ruta).is_dir() {
        return None;
    }
    let git = |args: &[&str]| -> Option<String> {
        let o = std::process::Command::new("git").arg("-C").arg(ruta).args(args).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let rama = ["origin/HEAD", "origin/main", "origin/master"].into_iter().find(|r| git(&["rev-parse", "--verify", "-q", r]).is_some())?;
    let mut args = vec!["grep", "-h", "-o", "-F"];
    for u in &faltan {
        args.push("-e");
        args.push(u);
    }
    args.push(rama);
    let vistas: std::collections::HashSet<String> = git(&args).unwrap_or_default().lines().map(|l| l.trim().to_string()).collect();
    let n = faltan.iter().filter(|u| vistas.contains(**u)).count();
    if n == 0 {
        return None;
    }
    let detras = git(&["rev-list", "--count", &format!("HEAD..{rama}")]).unwrap_or_default();
    Some(format!("- De las {} alertas que no están en el mapa, {n} ya están en {rama} y no en la copia local{}: actualiza la copia y analiza de nuevo.",
        faltan.len(), if detras.is_empty() || detras == "0" { String::new() } else { format!(", que va {detras} cambios por detrás") }))
}

/// Ejecuta el guion en el servidor y devuelve lo que ha leído.
pub fn leer(conf: &Value) -> Result<Value, String> {
    let datos = serde_json::json!({"grafana": conf["grafana"]});
    ejecutar(conf["ssh"].as_str().unwrap_or(""), &format!("CONF_HEX = \"{}\"\n{GUION}", hex(datos.to_string().as_bytes())))
}

fn ejecutar(destino: &str, guion: &str) -> Result<Value, String> {
    if !destino_valido(destino) {
        return Err(format!("sistema.vivo.ssh no es un destino válido (\"{destino}\"): tiene que ser usuario@máquina."));
    }
    let mut hijo = Command::new("timeout")
        .args(["120", "ssh", "-o", "ConnectTimeout=15", "-o", "BatchMode=yes", "--", destino, "python3", "-"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| format!("No puedo lanzar ssh: {e}"))?;
    hijo.stdin.take().unwrap().write_all(guion.as_bytes()).map_err(|e| e.to_string())?;
    let sal = hijo.wait_with_output().map_err(|e| e.to_string())?;
    if !sal.status.success() {
        let err = String::from_utf8_lossy(&sal.stderr);
        let ultima = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("sin detalle");
        return Err(match sal.status.code() {
            Some(124) => format!("{destino} no ha respondido en dos minutos."),
            Some(255) => format!("No puedo entrar en {destino} por ssh: {ultima}"),
            _ => format!("El guion ha fallado en {destino}: {ultima}"),
        });
    }
    let t = String::from_utf8_lossy(&sal.stdout);
    let i = t.find('{').ok_or("El servidor no ha devuelto datos.")?;
    serde_json::from_str(&t[i..]).map_err(|e| format!("Respuesta rara del servidor: {e}"))
}

/// Lee y guarda. Devuelve el resumen, una línea por cosa que importa.
pub fn actualizar(e: &Estado, sis: &str) -> Result<String, String> {
    let f = fuente(e, sis)?;
    let conf = nucleo::leer(&f)?["sistema"]["vivo"].clone();
    if conf["ssh"].is_null() {
        return Err("Este sistema no tiene lectura en vivo: falta sistema.vivo.ssh en su modelo.".into());
    }
    let datos = leer(&conf)?;
    // Las máquinas sueltas (servidor2): cada una por su lado; si una no responde, se dice y se sigue.
    let mut maquinas = Vec::new();
    for x in conf["maquinas"].as_array().into_iter().flatten() {
        let r = ejecutar(x["ssh"].as_str().unwrap_or(""), GUION_MAQUINA);
        maquinas.push((x.clone(), r));
    }
    // Se vuelve a leer el modelo justo antes de escribir: la lectura tarda y Claude puede haberlo cambiado entretanto.
    let mut m = nucleo::leer(&f)?;
    let ahora = crate::servidor::ts();
    let mut lineas = nucleo::vivo::aplicar(&mut m, &datos, ahora);
    for (x, r) in maquinas {
        let pieza = x["pieza"].as_str().unwrap_or("");
        match r {
            Ok(d) => lineas.extend(nucleo::vivo::aplicar_maquina(&mut m, &d, pieza, x["sonda"].as_str(), ahora)),
            Err(err) => {
                lineas.push(format!("- {pieza}: no responde ({err})"));
                if let Some(p) = m["piezas"].as_array_mut().and_then(|v| v.iter_mut().find(|p| p["id"].as_str() == Some(pieza))) {
                    p["estado"] = serde_json::json!({"salud": "caida", "detalle": format!("No responde por ssh: {err}"), "ts": ahora, "fuente": "ssh"});
                }
            }
        }
    }
    // Alertas de Grafana que no están en el mapa: si ya están en la rama publicada del repositorio, es que la copia
    // local va atrasada y el análisis no las vio. Se dice, con cuántos cambios va por detrás (git de solo lectura).
    if let Some(l) = atrasadas(&m, &datos) {
        lineas.push(l);
    }
    // El titular cuenta también lo de las máquinas sueltas.
    if lineas.iter().skip(1).any(|l| l.starts_with("- ")) && lineas[0].ends_with("Todo en orden.") {
        lineas[0] = lineas[0].replace(" Todo en orden.", "");
        m["sistema"]["vivo"]["resumen"] = serde_json::json!(lineas[0]);
    }
    // El detalle se guarda con el modelo: así se ve al volver a abrir la página, no solo justo después de leer.
    m["sistema"]["vivo"]["lineas"] = serde_json::json!(lineas.iter().skip(1).collect::<Vec<_>>());
    guardar(e, &f, &m)?;
    Ok(lineas.join("\n"))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn destinos() {
        assert!(destino_valido("root@203.0.113.84"));
        assert!(destino_valido("ops@servidor1.example.org"));
        assert!(!destino_valido("-oProxyCommand=touch /tmp/x"));
        assert!(!destino_valido("root@host; rm -rf /"));
        assert!(!destino_valido("a b"));
        assert!(!destino_valido(""));
    }
}
