//! Antes de mandar a un agente lo que se pide desde la pantalla, mira si ya está hecho: el problema ya está arreglado
//! (o lo arregla un cambio aplicado), el cambio ya se aplicó, o el PR ya está fusionado, cerrado o revisado en ese
//! mismo commit. La pantalla puede ir por detrás (otra sesión lo hizo hace un rato, o se fusionó en GitHub), y cada
//! petición que el agente contesta con "ya estaba hecho" gasta tokens y deja la sensación de no saber qué pasa.
//! Lee el modelo del disco y, si hace falta, el PR en GitHub (solo lectura). No cambia nada.

use crate::servidor::Estado;
use serde_json::Value;

/// Un cambio ya aplicado: con estado "aplicado", con el título acabado en "(ya aplicado)" o con la nota `aplicado`
/// que deja el agente al aplicarlo (aunque se le olvide cambiar el estado).
pub fn cambio_aplicado(c: &Value) -> bool {
    c["estado"] == "aplicado"
        || c["titulo"].as_str().is_some_and(|t| t.trim_end().ends_with("(ya aplicado)"))
        || (c["estado"] != "rechazado" && c["aplicado"].as_str().is_some_and(|t| !t.trim().is_empty()))
}

/// El cambio aplicado que arregla este problema (lo nombra en sus hallazgos), si lo hay.
pub fn arreglado_por<'a>(m: &'a Value, frase: &str) -> Option<&'a Value> {
    m["cambios"].as_array()?.iter().find(|c| cambio_aplicado(c) && c["hallazgos"].as_array().is_some_and(|l| l.iter().any(|h| h.as_str() == Some(frase))))
}

/// El modelo de un sistema tal como está ahora en el disco, ya fusionado con lo que saca el análisis.
fn modelo(e: &Estado, sis: &str) -> Option<Value> {
    e.ficheros().into_iter().find_map(|f| {
        let m = nucleo::leer(&f).ok()?;
        (m["sistema"]["id"] == sis).then(|| nucleo::fusionar(&m, f.parent().unwrap_or(&e.carpeta())))
    })
}

/// Cómo está un PR en GitHub ahora mismo ("OWNER/REPO#N"): estado, cuándo se fusionó y su último commit.
fn pr_ahora(id: &str) -> Option<Value> {
    let (repo, n) = id.rsplit_once('#')?;
    crate::github::ver_pr(repo, n, "state,mergedAt,closedAt,headRefOid").ok()
}

fn dia(t: &Value) -> String {
    t.as_str().and_then(|t| t.get(..10)).map(|d| format!(" el {d}")).unwrap_or_default()
}

/// Dónde está lo hecho por un cambio: su rama y su PR, y si el PR sigue abierto o ya se fusionó.
fn donde(c: &Value) -> String {
    let mut o = format!("el cambio {} (\"{}\")", c["id"].as_str().unwrap_or(""), c["titulo"].as_str().unwrap_or(""));
    if let Some(pr) = c["pr"].as_str() {
        o += &match pr_ahora(pr) {
            Some(p) if p["state"] == "MERGED" => format!(", en el PR {pr}, que ya se fusionó{}", dia(&p["mergedAt"])),
            Some(p) if p["state"] == "OPEN" => format!(", en el PR {pr}, abierto y sin fusionar: lo tienes en PR por fusionar"),
            Some(p) if p["state"] == "CLOSED" => format!(", en el PR {pr}, que se cerró sin fusionar{}", dia(&p["closedAt"])),
            _ => format!(", en el PR {pr}"),
        };
    } else if let Some(r) = c["rama"].as_str() {
        o += &format!(", en la rama {r}");
    }
    o
}

fn hallazgo<'a>(m: &'a Value, frase: &str) -> Option<&'a Value> {
    m["hallazgos"].as_array()?.iter().find(|h| h["frase"].as_str() == Some(frase))
}

/// Si el problema ya no hay que arreglarlo, por qué.
fn problema_hecho(m: &Value, frase: &str) -> Option<String> {
    if let Some(h) = hallazgo(m, frase) {
        match h["estado"].as_str() {
            Some("arreglado") => return Some("ya figura como arreglado.".into()),
            Some("aceptado") => return Some("lo aceptaste como está (figura como aceptado).".into()),
            _ => {}
        }
    }
    arreglado_por(m, frase).map(|c| format!("lo arregla {}.", donde(c)))
}

/// "Pedir al agente que las repase" tras traer commits (plantilla.html, avisoAlDia): ya está hecho si el hallazgo de la
/// copia al día, cuya frase va entre comillas al final del texto, figura como arreglado o aceptado. El otro botón,
/// "Pedir al agente que lo ponga al día", no se mira aquí: su aviso también sale por cambios sin commit, con el mismo
/// fuente.commit, y lo daríamos por hecho sin estarlo.
fn estudio_hecho(m: &Value, r: &str, texto: &str) -> Option<String> {
    if !r.starts_with("al-dia-repasar:") {
        return None;
    }
    let frase = texto.split_once("el hallazgo \"")?.1.strip_suffix("\".")?;
    match hallazgo(m, frase)?["estado"].as_str()? {
        "arreglado" | "aceptado" => Some("Ya está repasado: el hallazgo de la copia al día figura como arreglado. No se lo he mandado al agente.".into()),
        _ => None,
    }
}

/// Lo que ya está hecho de esta petición, en una frase para la persona, o None si hay que mandarla al agente.
pub fn mirar(e: &Estado, p: &Value) -> Option<String> {
    let sis = p["sis"].as_str()?;
    let r = p["ref"].as_str().unwrap_or("");
    let m = modelo(e, sis)?;
    match p["tipo"].as_str().unwrap_or("") {
        "aplicar" => {
            let id = r.strip_prefix("cambio:")?;
            let c = m["cambios"].as_array()?.iter().find(|c| c["id"] == id)?;
            if cambio_aplicado(c) {
                return Some(format!("Ya estaba aplicado: {}. No se lo he mandado al agente.", donde(c)));
            }
            // Un cambio que revisa un PR: si el PR ya se fusionó o se cerró, no queda nada que aplicar.
            let pr = c["pr"].as_str()?;
            let g = pr_ahora(pr)?;
            match g["state"].as_str()? {
                "MERGED" => Some(format!("El PR {pr} ya se fusionó{}: no queda nada que aplicar. No se lo he mandado al agente.", dia(&g["mergedAt"]))),
                "CLOSED" => Some(format!("El PR {pr} se cerró sin fusionar{}: no hay nada que aplicar. No se lo he mandado al agente.", dia(&g["closedAt"]))),
                _ => None,
            }
        }
        "arreglar" => {
            let frase = r.strip_prefix("arreglar:")?;
            problema_hecho(&m, frase).map(|t| format!("No hace falta arreglarlo: {t} No se lo he mandado al agente."))
        }
        "estudiar" => estudio_hecho(&m, r, p["texto"].as_str().unwrap_or("")),
        "issue" => {
            let (_, frase) = r.split_once('|')?;
            problema_hecho(&m, frase).map(|t| format!("No abro la issue: {t} No se lo he mandado al agente."))
        }
        "github" => {
            let id = r.strip_prefix("gh-revisar:")?;
            let g = pr_ahora(id)?;
            match g["state"].as_str()? {
                "MERGED" => return Some(format!("El PR {id} ya se fusionó{}: no queda nada que revisar. No se lo he mandado al agente.", dia(&g["mergedAt"]))),
                "CLOSED" => return Some(format!("El PR {id} se cerró sin fusionar{}: no queda nada que revisar. No se lo he mandado al agente.", dia(&g["closedAt"]))),
                _ => {}
            }
            // Ya revisado en este mismo commit: el agente apunta el commit en el cambio de su revisión.
            let sha: String = g["headRefOid"].as_str()?.chars().take(7).collect();
            let c = m["cambios"].as_array()?.iter().find(|c| c["pr"] == id && sha.len() == 7 && c.to_string().contains(&sha))?;
            let t = c["titulo"].as_str().unwrap_or("");
            Some(if cambio_aplicado(c) {
                format!("Este PR es el del cambio \"{t}\", que aplicó el agente, y sigue en el mismo commit ({sha}): el antes y el después están en Revisar. No se lo he mandado otra vez.")
            } else {
                format!("Ya lo revisó el agente en este mismo commit ({sha}): lo tienes en Revisar como \"{t}\". No se lo he mandado otra vez.")
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use serde_json::json;

    #[test]
    fn aplicado_por_estado_titulo_o_nota() {
        assert!(cambio_aplicado(&json!({"estado": "aplicado"})));
        assert!(cambio_aplicado(&json!({"estado": "propuesto", "titulo": "Algo (ya aplicado)"})));
        assert!(cambio_aplicado(&json!({"estado": "propuesto", "aplicado": "Aplicado el 2026-12-20, commit 12f022d."})));
        assert!(!cambio_aplicado(&json!({"estado": "propuesto", "aplicado": "  "})));
        assert!(!cambio_aplicado(&json!({"estado": "rechazado", "aplicado": "Aplicado y luego rechazado"})));
        assert!(!cambio_aplicado(&json!({"estado": "propuesto"})));
    }

    #[test]
    fn problema_arreglado_por_un_cambio_aplicado() {
        let m = json!({"hallazgos": [{"frase": "La pantalla suma", "estado": "abierto"}, {"frase": "Otro"}],
            "cambios": [{"id": "media", "titulo": "Usar la media", "estado": "aplicado", "rama": "fix/media", "hallazgos": ["La pantalla suma"]},
                        {"id": "otro", "estado": "propuesto", "hallazgos": ["Otro"]}]});
        assert_eq!(problema_hecho(&m, "La pantalla suma").as_deref(), Some("lo arregla el cambio media (\"Usar la media\"), en la rama fix/media."));
        assert_eq!(problema_hecho(&m, "Otro"), None);
        let m2 = json!({"hallazgos": [{"frase": "X", "estado": "aceptado"}]});
        assert!(problema_hecho(&m2, "X").unwrap().contains("aceptado"));
    }

    #[test]
    fn repaso_de_la_copia_al_dia_ya_hecho() {
        let frase = "La descripción de esta pieza es de antes de traer 2 commits (a..b): Uno. Hay que repasarla con el código nuevo.";
        let texto = format!("He puesto al día la copia de X (a..b, 2 commits). Repasa… y marca como arreglado el hallazgo \"{frase}\".");
        let con = |estado: &str| json!({"hallazgos": [{"frase": frase, "estado": estado}]});
        assert!(estudio_hecho(&con("arreglado"), "al-dia-repasar:b", &texto).unwrap().contains("Ya está repasado"));
        assert!(estudio_hecho(&con("aceptado"), "al-dia-repasar:", &texto).is_some());
        assert_eq!(estudio_hecho(&con("abierto"), "al-dia-repasar:b", &texto), None);
        assert_eq!(estudio_hecho(&json!({"hallazgos": []}), "al-dia-repasar:b", &texto), None);
        // Otros estudios, y el botón del mapa viejo, siempre van al agente.
        assert_eq!(estudio_hecho(&con("arreglado"), "poner-al-dia:b", &texto), None);
        assert_eq!(estudio_hecho(&con("arreglado"), "", &texto), None);
    }
}
