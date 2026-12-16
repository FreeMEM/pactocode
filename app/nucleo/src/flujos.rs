//! Los flujos de GitHub Actions que una persona puede lanzar a mano (`workflow_dispatch`) y que despliegan algo.
//! Se leen de `.github/workflows/` en la copia local del repo; no se llama a GitHub ni se cambia nada.

use serde_json::{json, Value};
use std::path::Path;
use yaml_rust2::{Yaml, YamlLoader};

const DESPLIEGUE: [&str; 8] = ["deploy", "desplegar", "despliegue", "release", "publicar", "publish", "produccion", "producción"];

/// ¿El nombre de un flujo dice que despliega?
pub fn es_despliegue(nombre: &str) -> bool {
    let n = nombre.to_lowercase();
    DESPLIEGUE.iter().any(|k| n.contains(k))
}

/// Un flujo leído de su texto: nombre, entornos de GitHub que usa (los que pueden pedir aprobación), entradas que pide
/// al lanzarlo y las primeras líneas de comentario de la cabecera, que suelen decir qué hace. `None` si no se puede
/// lanzar a mano.
pub fn leer(texto: &str, fichero: &str) -> Option<Value> {
    let doc = YamlLoader::load_from_str(texto).ok()?.into_iter().next()?;
    let on = &doc["on"];
    let disparo = match on {
        Yaml::String(s) if s == "workflow_dispatch" => Yaml::Null,
        Yaml::Array(a) if a.iter().any(|x| x.as_str() == Some("workflow_dispatch")) => Yaml::Null,
        Yaml::Hash(h) => h.get(&Yaml::String("workflow_dispatch".into())).cloned()?,
        _ => return None,
    };
    let nombre = doc["name"].as_str().map(String::from).unwrap_or_else(|| fichero.to_string());
    let mut entornos: Vec<String> = Vec::new();
    if let Yaml::Hash(jobs) = &doc["jobs"] {
        for (_, j) in jobs {
            let e = match &j["environment"] {
                Yaml::String(s) => Some(s.clone()),
                Yaml::Hash(_) => j["environment"]["name"].as_str().map(String::from),
                _ => None,
            };
            if let Some(e) = e.filter(|e| !e.contains("${{") && !entornos.contains(e)) {
                entornos.push(e);
            }
        }
    }
    let entradas: Vec<Value> = match &disparo["inputs"] {
        Yaml::Hash(h) => h.iter().filter_map(|(k, v)| Some(json!({"nombre": k.as_str()?, "que": v["description"].as_str().unwrap_or(""),
            "obligatoria": v["required"].as_bool().unwrap_or(false), "por_defecto": match &v["default"] { Yaml::String(s) => json!(s), Yaml::Boolean(b) => json!(b), Yaml::Integer(i) => json!(i), _ => Value::Null },
            "opciones": v["options"].as_vec().map(|o| o.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>()).unwrap_or_default()}))).collect(),
        _ => Vec::new(),
    };
    let que: Vec<String> = texto.lines().take_while(|l| l.starts_with('#')).map(|l| l.trim_start_matches('#').trim().to_string())
        .take_while(|l| !l.is_empty()).take(2).collect();
    Some(json!({"fichero": fichero, "flujo": nombre, "entornos": entornos, "entradas": entradas, "que": que.join(" ")}))
}

/// Los flujos de despliegue que se pueden lanzar a mano en la copia local de un repo.
pub fn lanzables(dir: &Path) -> Vec<Value> {
    let mut fs: Vec<_> = std::fs::read_dir(dir.join(".github/workflows")).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "yml" || e == "yaml")).collect();
    fs.sort();
    fs.iter().filter_map(|p| {
        let t = std::fs::read_to_string(p).ok()?;
        let f = p.file_name()?.to_str()?;
        leer(&t, f).filter(|v| es_despliegue(v["flujo"].as_str().unwrap_or("")) || es_despliegue(f))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_un_flujo_a_mano() {
        let t = "# Despliegue de PRODUCCIÓN.\n#\n# Más cosas.\nname: Desplegar producción\non:\n  workflow_dispatch:\n    inputs:\n      motivo:\n        description: Por qué\n        required: true\njobs:\n  d:\n    environment: produccion\n    runs-on: x\n  e:\n    environment:\n      name: devel\n";
        let v = leer(t, "desplegar-produccion.yml").unwrap();
        assert_eq!(v["flujo"], "Desplegar producción");
        assert_eq!(v["entornos"], json!(["produccion", "devel"]));
        assert_eq!(v["entradas"][0]["nombre"], "motivo");
        assert_eq!(v["entradas"][0]["obligatoria"], true);
        assert_eq!(v["que"], "Despliegue de PRODUCCIÓN.");
        assert!(leer("name: x\non: push\njobs: {}\n", "x.yml").is_none());
        assert!(leer("name: x\non: [push, workflow_dispatch]\njobs: {}\n", "x.yml").is_some());
    }
}
