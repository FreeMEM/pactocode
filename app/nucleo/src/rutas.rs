//! Las rutas de la API que ofrece el backend y las que llama el frontend, para cruzarlas: una llamada a una ruta que no
//! existe es un flujo roto; una ruta que nadie llama puede ser código muerto (o la usa alguien de fuera).
//!
//! Backend: Django (path, re_path, include, routers de DRF con sus @action), Express y parecidos (app.get('/x')),
//! axum (.route("/x")) y Next (app/**/route.ts y pages/api). Frontend: api.get('/x'), axios.post(...), fetch('/x').
//! Todo con expresiones regulares: aproximado, por eso los hallazgos salen sin verificar.

use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone)]
pub struct Ruta {
    /// Normalizada: empieza por '/', los trozos variables son "{}", sin '/' final.
    pub patron: String,
    pub fichero: String,
    pub linea: usize,
    /// Solo para llamadas: sale de un texto suelto ('/api/x'), no de una petición clara. Cuenta como uso de una ruta,
    /// pero no se avisa si no casa (puede ser una base que luego se completa).
    pub suelta: bool,
    /// Quien atiende la ruta, si no es el mismo fichero (en Django, la vista que nombra urls.py): fichero y línea.
    pub vista: Option<(String, usize)>,
}

impl Ruta {
    /// El fichero que de verdad atiende la ruta: la vista si se conoce; si no, donde se declara.
    pub fn atiende(&self) -> &str {
        self.vista.as_ref().map(|v| v.0.as_str()).unwrap_or(&self.fichero)
    }
}

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

fn rel(raiz: &Path, p: &Path) -> String {
    p.strip_prefix(raiz).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn linea(texto: &str, pos: usize) -> usize {
    texto[..pos].matches('\n').count() + 1
}

/// ¿La posición cae en una línea de comentario?
fn comentario(texto: &str, pos: usize) -> bool {
    let ini = texto[..pos].rfind('\n').map_or(0, |i| i + 1);
    let l = texto[ini..pos].trim_start();
    l.starts_with("//") || l.starts_with('#') || l.starts_with('*') || l.starts_with("/*")
}

/// Cambia cada grupo de una expresión regular, con sus paréntesis anidados, por {}.
fn sin_grupos(s: &str) -> String {
    let mut o = String::new();
    let mut prof = 0;
    for ch in s.chars() {
        match ch {
            '(' => { if prof == 0 { o.push_str("{}"); } prof += 1; }
            ')' if prof > 0 => prof -= 1,
            _ if prof > 0 => {}
            _ => o.push(ch),
        }
    }
    o
}

/// Deja una ruta en forma comparable: variables como {}, sin consulta, sin '/' final.
pub fn normalizar(r: &str) -> String {
    static VARS: OnceLock<[Regex; 4]> = OnceLock::new();
    let v = VARS.get_or_init(|| [
        re(r"\$\{[^}]*\}"),          // `${id}` de JS
        re(r"<[^>]+>"),              // <int:pk> de Django
        re(r"\{[^}/]+\}"),           // {id} de axum o FastAPI
        re(r":[A-Za-z_]\w*|\[[^\]/.]+\]"), // :id de Express, [id] de Next
    ]);
    let mut s = if r.contains("(?") { sin_grupos(r) } else { r.split(['?', '#']).next().unwrap_or("").to_string() };
    // [[...path]] y [...path] de Next: cualquier resto.
    s = re(r"\[\[?\.\.\.[^\]]*\]\]?").replace_all(&s, "**").into_owned();
    for x in v {
        s = x.replace_all(&s, "{}").into_owned();
    }
    s = s.replace('^', "").replace("$/", "/").trim_end_matches('$').to_string();
    // Restos de expresiones regulares (grupos anidados, clases): el trozo entero es variable.
    let s: Vec<String> = s.split('/').map(|t| if t != "**" && t.contains(['(', '[', '\\', '*', '+']) { "{}".to_string() } else { t.to_string() }).collect();
    let s = format!("/{}", s.join("/").trim_matches('/'));
    re(r"/+").replace_all(&s, "/").into_owned()
}

fn trozo_casa(llamada: &str, ruta: &str) -> bool {
    if llamada == ruta || ruta == "{}" || llamada == "{}" {
        return true;
    }
    if llamada.contains("{}") {
        let p = format!("^{}$", regex::escape(llamada).replace(r"\{\}", ".*"));
        return Regex::new(&p).map(|r| r.is_match(ruta)).unwrap_or(false);
    }
    false
}

/// ¿Esta llamada del frontend la atiende esta ruta del backend?
pub fn casa(llamada: &str, ruta: &str) -> bool {
    let a: Vec<&str> = llamada.split('/').filter(|t| !t.is_empty()).collect();
    let b: Vec<&str> = ruta.split('/').filter(|t| !t.is_empty()).collect();
    if let Some(i) = b.iter().position(|t| *t == "**") {
        return a.len() >= i && a.iter().zip(&b[..i]).all(|(x, y)| trozo_casa(x, y));
    }
    if a.len() == b.len() {
        return a.iter().zip(&b).all(|(x, y)| trozo_casa(x, y));
    }
    // `/punches/${consulta}`: el último trozo variable puede ser solo la consulta.
    a.len() == b.len() + 1 && a.last() == Some(&"{}") && a.iter().zip(&b).all(|(x, y)| trozo_casa(x, y))
}

// ---------- backend ----------

fn django(raiz: &Path, ficheros: &[PathBuf]) -> Vec<Ruta> {
    let path_re = re(r#"(?s)\b(re_)?path\(\s*r?["']([^"']*)["']\s*,\s*([^\n]*)"#);
    // `urlpatterns = [`, y también `urlpatterns = router.urls + [` y `urlpatterns += [`.
    let lista_re = re(r"(?m)^(\w+)\s*\+?=\s*(?:[\w.]+\s*\+\s*)*\[");
    // Un router sumado a la lista sin include: `urlpatterns = router.urls + [...]`, `urlpatterns += router.urls`,
    // `urlpatterns.extend(router.urls)`.
    let suma_re = re(r"(?m)^(\w+)\s*(?:\+?=|\.extend\()[^\n]*?\b(\w+)\.urls\b");
    let include_re = re(r#"include\(\s*\(?\s*([\w.]+|["'][\w.]+["'])"#);
    let register_re = re(r#"(\w+)\.register\(\s*r?["']([^"']*)["']\s*,\s*(?:\w+\.)*(\w+)"#);
    let accion_re = re(r#"(?s)@action\((.*?)\)\s*\n\s*def\s+(\w+)"#);
    let clase_re = re(r"(?m)^class\s+(\w+)\s*\(");

    // Acciones de cada ViewSet: (ruta extra, detalle).
    let mut acciones: HashMap<String, Vec<(String, bool, String, usize)>> = HashMap::new();
    // Dónde se define cada clase o función (para saber qué vista atiende cada ruta). Solo vale si el nombre es único.
    let def_re = re(r"(?m)^(?:class|def)\s+(\w+)");
    let mut defs: HashMap<String, Vec<(String, usize)>> = HashMap::new();
    let mut textos: Vec<(String, String)> = Vec::new();
    for f in ficheros.iter().filter(|f| f.extension().is_some_and(|e| e == "py")) {
        let r = rel(raiz, f);
        if r.split('/').any(|t| t.starts_with("test") || t == "migrations") {
            continue;
        }
        let Ok(t) = fs::read_to_string(f) else { continue };
        for c in def_re.captures_iter(&t) {
            defs.entry(c[1].to_string()).or_default().push((r.clone(), linea(&t, c.get(0).unwrap().start())));
        }
        if t.contains("@action") {
            let clases: Vec<(usize, String)> = clase_re.captures_iter(&t).map(|c| (c.get(0).unwrap().start(), c[1].to_string())).collect();
            for c in accion_re.captures_iter(&t) {
                let pos = c.get(0).unwrap().start();
                let Some((_, clase)) = clases.iter().rev().find(|(p, _)| *p < pos) else { continue };
                let args = &c[1];
                let detalle = args.contains("detail=True");
                let url = re(r#"url_path\s*=\s*r?["']([^"']+)["']"#).captures(args).map(|x| x[1].to_string()).unwrap_or_else(|| c[2].to_string());
                acciones.entry(clase.clone()).or_default().push((url, detalle, r.clone(), linea(&t, pos)));
            }
        }
        // Solo ficheros de rutas: un `path("static")` en settings.py no es una ruta y confundiría las raíces.
        if (t.contains("path(") && t.contains("urlpatterns")) || t.contains(".register(") {
            textos.push((r, t));
        }
    }

    // Cada lista de rutas (urlpatterns, auth_patterns…) y cada router, con sus entradas relativas.
    #[derive(Clone)]
    enum Entrada { Ruta(String, String, usize, Option<String>), Incluye(String, String) }
    let vista_de = |nombre: &str| defs.get(nombre).filter(|v| v.len() == 1).map(|v| v[0].clone());
    let nombre_re = re(r"^\s*([\w.]+)");
    let mut listas: HashMap<String, Vec<Entrada>> = HashMap::new(); // "modulo:nombre"
    let mut routers: HashMap<String, Vec<(String, String, String, usize)>> = HashMap::new(); // "modulo:router" -> (prefijo, viewset, fichero, línea)
    for (r, t) in &textos {
        let modulo = r.trim_end_matches(".py").replace('/', ".");
        let inicios: Vec<(usize, String)> = lista_re.captures_iter(t).map(|c| (c.get(0).unwrap().start(), c[1].to_string())).collect();
        for c in path_re.captures_iter(t) {
            let pos = c.get(0).unwrap().start();
            let Some((_, lista)) = inicios.iter().rev().find(|(p, _)| *p < pos) else { continue };
            let resto = &c[3];
            let e = if let Some(i) = include_re.captures(resto) {
                let destino = i[1].trim_matches(|x| x == '"' || x == '\'').to_string();
                Entrada::Incluye(c[2].to_string(), destino)
            } else {
                // `ReportView.as_view()`, `views.informe`: el último nombre que no sea as_view.
                let vista = nombre_re.captures(resto).and_then(|n| n[1].split('.').filter(|x| *x != "as_view" && !x.is_empty()).next_back().map(String::from));
                Entrada::Ruta(c[2].to_string(), r.clone(), linea(t, pos), vista)
            };
            listas.entry(format!("{modulo}:{lista}")).or_default().push(e);
        }
        for c in suma_re.captures_iter(t) {
            if !c[0].contains("include(") {
                listas.entry(format!("{modulo}:{}", &c[1])).or_default().push(Entrada::Incluye(String::new(), format!("{}.urls", &c[2])));
            }
        }
        for c in register_re.captures_iter(t) {
            routers.entry(format!("{modulo}:{}", &c[1])).or_default().push((c[2].to_string(), c[3].to_string(), r.clone(), linea(t, c.get(0).unwrap().start())));
        }
    }

    // Se despliega desde las raíces: las urlpatterns que nadie incluye (normalmente config/urls.py).
    let incluidas: HashSet<String> = listas.values().flatten().filter_map(|e| match e { Entrada::Incluye(_, d) => Some(d.clone()), _ => None }).collect();
    let mut out = Vec::new();
    let mut pila: Vec<(String, String, usize)> = listas.keys()
        .filter(|k| k.ends_with(":urlpatterns") && !incluidas.iter().any(|d| k.starts_with(&format!("{d}:")) || k.ends_with(&format!(".{d}:urlpatterns"))))
        .map(|k| (k.clone(), String::new(), 0)).collect();
    let mut vistos = HashSet::new();
    while let Some((clave, prefijo, prof)) = pila.pop() {
        if prof > 6 || !vistos.insert((clave.clone(), prefijo.clone())) {
            continue;
        }
        let modulo = clave.split(':').next().unwrap_or("").to_string();
        // Router: sus rutas y las de sus acciones.
        if let Some(regs) = routers.get(&clave) {
            for (p, vs, f, l) in regs {
                let base = format!("{prefijo}/{p}");
                let v = vista_de(vs);
                out.push(Ruta { vista: v.clone(), suelta: false, patron: normalizar(&base), fichero: f.clone(), linea: *l });
                out.push(Ruta { vista: v.clone(), suelta: false, patron: normalizar(&format!("{base}/{{}}")), fichero: f.clone(), linea: *l });
                for (url, detalle, fa, la) in acciones.get(vs).into_iter().flatten() {
                    let r = if *detalle { format!("{base}/{{}}/{url}") } else { format!("{base}/{url}") };
                    out.push(Ruta { vista: Some((fa.clone(), *la)), suelta: false, patron: normalizar(&r), fichero: fa.clone(), linea: *la });
                }
            }
            continue;
        }
        for e in listas.get(&clave).cloned().unwrap_or_default() {
            match e {
                Entrada::Ruta(p, f, l, v) => out.push(Ruta { vista: v.as_deref().and_then(vista_de), suelta: false, patron: normalizar(&format!("{prefijo}/{p}")), fichero: f, linea: l }),
                Entrada::Incluye(p, destino) => {
                    let nuevo = format!("{prefijo}/{p}");
                    // include(router.urls), include(auth_patterns), include("apps.x.urls")
                    let candidatos: Vec<String> = if let Some(r) = destino.strip_suffix(".urls").filter(|r| !r.contains('.') && routers.contains_key(&format!("{modulo}:{r}"))) {
                        vec![format!("{modulo}:{r}")]
                    } else if listas.contains_key(&format!("{modulo}:{destino}")) {
                        vec![format!("{modulo}:{destino}")]
                    } else {
                        listas.keys().filter(|k| k.starts_with(&format!("{destino}:urlpatterns")) || k.ends_with(&format!(".{destino}:urlpatterns"))).cloned().collect()
                    };
                    for c in candidatos {
                        pila.push((c, nuevo.clone(), prof + 1));
                    }
                }
            }
        }
    }
    out
}

fn otros_backends(raiz: &Path, ficheros: &[PathBuf]) -> Vec<Ruta> {
    let express = re(r#"\b(?:app|router|server|fastify|routes)\.(?:get|post|put|patch|delete|all)\(\s*["'`](/[^"'`]*)["'`]"#);
    let servidor_js = re(r#"(?:require\(|from\s+)["'](?:express|fastify|koa|@koa/router|koa-router|hono|restify)["']"#);
    let axum = re(r#"\.route\(\s*"(/[^"]*)""#);
    let mut out = Vec::new();
    for f in ficheros {
        let r = rel(raiz, f);
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        if r.split('/').any(|t| t.starts_with("test") || t == "node_modules" || t == "__tests__") {
            continue;
        }
        // Next: app/**/route.ts y pages/api/**.
        let nombre = f.file_stem().and_then(|n| n.to_str()).unwrap_or("");
        if matches!(ext, "ts" | "js") && nombre == "route" {
            if let Some(i) = r.find("app/") {
                let d = r[i + 3..].rsplit_once('/').map(|x| x.0).unwrap_or("");
                let d: String = d.split('/').filter(|t| !(t.starts_with('(') && t.ends_with(')'))).collect::<Vec<_>>().join("/");
                out.push(Ruta { vista: None, suelta: false, patron: normalizar(&d), fichero: r.clone(), linea: 1 });
                continue;
            }
        }
        if matches!(ext, "ts" | "js") {
            if let Some(i) = r.find("pages/api/") {
                let d = r[i + 5..].trim_end_matches(&format!(".{ext}")).trim_end_matches("/index").to_string();
                out.push(Ruta { vista: None, suelta: false, patron: normalizar(&d), fichero: r.clone(), linea: 1 });
                continue;
            }
        }
        let re_ = match ext { "js" | "ts" | "mjs" | "cjs" => &express, "rs" => &axum, _ => continue };
        let Ok(t) = fs::read_to_string(f) else { continue };
        // En JS solo cuentan los ficheros de un servidor: el frontend también escribe app.get('/x').
        if ext != "rs" && !servidor_js.is_match(&t) {
            continue;
        }
        for c in re_.captures_iter(&t) {
            if comentario(&t, c.get(0).unwrap().start()) {
                continue;
            }
            out.push(Ruta { vista: None, suelta: false, patron: normalizar(&c[1]), fichero: r.clone(), linea: linea(&t, c.get(0).unwrap().start()) });
        }
    }
    out
}

pub fn backend(raiz: &Path, ficheros: &[PathBuf]) -> Vec<Ruta> {
    let mut v = django(raiz, ficheros);
    v.extend(otros_backends(raiz, ficheros));
    let mut vistos = HashSet::new();
    v.retain(|r| vistos.insert(r.patron.clone()));
    v
}

// ---------- frontend ----------

pub fn llamadas(raiz: &Path, ficheros: &[PathBuf]) -> Vec<Ruta> {
    llamadas_con(raiz, ficheros, &[])
}

/// Como `llamadas`, y además cuenta cualquier texto que empiece por uno de `prefijos` (como '/api/estado' pasado a
/// una función propia que hace la petición).
pub fn llamadas_con(raiz: &Path, ficheros: &[PathBuf], prefijos: &[String]) -> Vec<Ruta> {
    let literal = re(r#"["'`](/[A-Za-z][^"'`\s]*)["'`]"#);
    // El objeto que hace la petición: api, axios, axiosServices, apiClient, httpService, $http… o una función suelta get('/x').
    let cliente = re(r#"(?:\b(?i:[a-z_$]*(?:api|axios|http|client|instance|request|service)[a-z_$]*)\.|[^.\w])(?:get|post|put|patch|delete|del|remove)\(\s*["'`]([^"'`]+)["'`]"#);
    let fetch = re(r#"\bfetch\(\s*["'`]([^"'`]+)["'`]"#);
    // Funciones propias que envuelven la petición: apiAuth('/plans'), request<Plan[]>('/plans'), apiFetch(...), req(...).
    let propia = re(r#"(?:^|[^.\w$])(?:\w*(?:api|Api|API|fetch|Fetch|request|Request)\w*|req|http)(?:<[^>()]*>)?\(\s*["'`]([^"'`]+)["'`]"#);
    // Una base variable delante: `${API_BASE}/auth/me`, `${API_BASE_URL}/media/${id}`.
    let con_base = re(r#"["'`]\$\{\s*[A-Za-z_.]*(?:API|URL|BASE|HOST|Api|Url|Base)[A-Za-z_.]*\s*\}(/[^"'`]+)["'`]"#);
    let web = re(r"(?i)\$\{\s*[a-z_.]*(?:web|site|front|cdn|media|static|asset|page)");
    // Un WebSocket o una dirección armada con el propio servidor: `ws://${location.host}/api/terminal/ws?id=…`.
    let host = re(r#"\$\{\s*(?:window\.)?location\.host\s*\}(/[^"'`?#\s$]*)"#);
    // Un cliente escrito en Rust que llama al mismo servidor: http(puerto, "POST", "/api/foco", …). Si detrás viene
    // `) =>`, es una rama de un match del backend, no una llamada.
    let metodo = re(r#""(?:GET|POST|PUT|PATCH|DELETE)"\s*,\s*"(/[^"\s]*)"(\s*\)\s*=>)?"#);
    let mut out = Vec::new();
    for f in ficheros {
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "js" | "jsx" | "ts" | "tsx" | "vue" | "svelte" | "html" | "mjs" | "rs") {
            continue;
        }
        let r = rel(raiz, f);
        if r.split('/').any(|t| t.starts_with("test") || t == "node_modules" || t == "__tests__" || t == "dist" || t == "e2e") || r.contains(".test.") || r.contains(".spec.") {
            continue;
        }
        let Ok(t) = fs::read_to_string(f) else { continue };
        if ext == "rs" {
            for c in metodo.captures_iter(&t) {
                if c.get(2).is_none() && !comentario(&t, c.get(0).unwrap().start()) {
                    out.push(Ruta { vista: None, suelta: true, patron: normalizar(&c[1]), fichero: r.clone(), linea: linea(&t, c.get(1).unwrap().start()) });
                }
            }
            continue;
        }
        let mut vistos = HashSet::new();
        for c in literal.captures_iter(&t) {
            let u = &c[1];
            let l = linea(&t, c.get(0).unwrap().start());
            if prefijos.iter().any(|p| !p.is_empty() && (u == p || u.starts_with(&format!("{p}/")))) {
                vistos.insert(l);
                if !u.contains(['…', ' ']) {
                    out.push(Ruta { vista: None, suelta: true, patron: normalizar(u), fichero: r.clone(), linea: l });
                }
            } else if con_extension(u) {
                // '/xterm.js', href="/manifest.webmanifest": un fichero que la página pide al servidor.
                out.push(Ruta { vista: None, suelta: true, patron: normalizar(u), fichero: r.clone(), linea: l });
            }
        }
        for c in host.captures_iter(&t) {
            out.push(Ruta { vista: None, suelta: true, patron: normalizar(&c[1]), fichero: r.clone(), linea: linea(&t, c.get(1).unwrap().start()) });
        }
        for re_ in [&cliente, &fetch, &propia, &con_base] {
            let es_base = re_.as_str() == con_base.as_str();
            for c in re_.captures_iter(&t) {
                let u = &c[1];
                // Solo rutas propias: ni direcciones completas ni las que empiezan por una variable.
                // La línea de la ruta, no la de la llamada: `axios.post(` y su ruta pueden ir en líneas distintas.
                let l = linea(&t, c.get(1).unwrap().start());
                if !u.starts_with('/') || u.starts_with("//") || vistos.contains(&l) || comentario(&t, c.get(0).unwrap().start()) {
                    continue;
                }
                // `${WEB_BASE_URL}/legal/terminos` abre una página de la web, no llama al backend.
                if es_base && web.is_match(&c[0]) {
                    continue;
                }
                // Una plantilla cortada por unas comillas de dentro (`${q ? '…' : ''}`) no se puede leer: mejor callar.
                let patron = normalizar(u);
                if u.matches("${").count() > u.matches('}').count() || patron.contains(['$', ')', '(', '?', ':']) {
                    continue;
                }
                out.push(Ruta { vista: None, suelta: false, patron, fichero: r.clone(), linea: l });
                vistos.insert(l);
            }
        }
    }
    out
}

/// La ruta que mejor atiende una llamada: la que más trozos tiene iguales (así `/employees/{}` va a
/// `/employees/{}` y no a `/employees/me`).
pub(crate) fn mejor(llamada: &Ruta, rutas: &[Ruta], pre: &[String]) -> Option<usize> {
    pre.iter().find_map(|p| {
        let c = normalizar(&format!("{p}{}", llamada.patron));
        let iguales = |r: &str| c.split('/').zip(r.split('/')).filter(|(x, y)| x == y).count();
        rutas.iter().enumerate().filter(|(_, r)| casa(&c, &r.patron)).max_by_key(|(_, r)| iguales(&r.patron)).map(|(i, _)| i)
    }).or_else(|| {
        // Un cliente con su propia base (`baseURL: '/api/v1/access-control'`): la llamada es el final de la ruta.
        // Solo si tiene al menos dos trozos y una sola ruta acaba así, para no casar '/list' con cualquier cosa.
        let c = &llamada.patron;
        if c.matches('/').count() < 2 {
            return None;
        }
        let v: Vec<usize> = rutas.iter().enumerate().filter(|(_, r)| r.patron.len() > c.len() && r.patron.ends_with(c.as_str())
            && r.patron[..r.patron.len() - c.len()].starts_with('/')).map(|(i, _)| i).collect();
        (v.len() == 1).then(|| v[0])
    })
}

/// Prefijos con los que el frontend llama al backend sin escribirlos (`baseURL: '/api'`): el más común de las rutas.
pub(crate) fn prefijos(rutas: &[Ruta]) -> Vec<String> {
    let mut cuenta: BTreeMap<String, usize> = BTreeMap::new();
    for r in rutas {
        if let Some(p) = r.patron.split('/').nth(1).filter(|p| !p.is_empty() && *p != "{}") {
            *cuenta.entry(format!("/{p}")).or_default() += 1;
        }
    }
    let mut v: Vec<(String, usize)> = cuenta.into_iter().filter(|(_, n)| *n >= 3).collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    std::iter::once(String::new()).chain(v.into_iter().take(2).map(|x| x.0)).collect()
}

/// `/version.json`, `/logo.png`: ficheros que sirve el propio frontend, no el backend. También las teselas de un
/// mapa (`/espana/{z}/{x}/{y}`), que sirve otro servidor.
pub(crate) fn fichero_estatico(p: &str) -> bool {
    if p.ends_with("/{}/{}/{}") {
        return true;
    }
    p.rsplit('/').next().and_then(|t| t.rsplit_once('.')).is_some_and(|(_, e)| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// '/xterm.js', '/icono-192.png': el último trozo lleva extensión de fichero.
fn con_extension(u: &str) -> bool {
    !u.contains(['…', ' ', '$']) && u.rsplit('/').next().and_then(|t| t.rsplit_once('.'))
        .is_some_and(|(n, e)| !n.is_empty() && (1..=12).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Rutas que normalmente llama alguien de fuera (otra aplicación, un proveedor, el navegador al volver de un login):
/// que el frontend no las llame no significa que sobren.
fn de_fuera(p: &str) -> bool {
    p == "/" || p.ends_with(".html") || p.ends_with(".json") || p.ends_with(".txt") || p.ends_with(".xml") || p.ends_with(".ico") ||
    // El manifest y sus iconos los pide el navegador por su cuenta, desde el manifest o al instalar la página.
    [".webmanifest", ".png", ".svg", ".webp"].iter().any(|x| p.ends_with(x)) ||
    ["health", "webhook", "callback", "sso", "oauth", "admin", "schema", "docs", "swagger", "metrics", "static", "media", "app", "public", "record-delivery", "logout", "eventos", "events"]
        .iter().any(|x| p.split('/').any(|t| t.contains(x)))
}

/// Hallazgos del cruce. `pieza_de` dice a qué pieza pertenece cada fichero.
pub fn cruzar(raiz: &Path, ficheros: &[PathBuf], pieza_de: &dyn Fn(&str) -> Option<String>) -> Vec<Value> {
    cruzar_varios(&[(raiz, ficheros)], pieza_de)
}

/// Pone delante de cada fichero el nombre de su carpeta, salvo en la primera (la del sistema), cuyas rutas
/// son las que entiende `pieza_de`.
pub(crate) fn juntar(raices: &[(&Path, &[PathBuf])], que: &dyn Fn(&Path, &[PathBuf]) -> Vec<Ruta>) -> Vec<Ruta> {
    raices.iter().enumerate().flat_map(|(i, (r, f))| {
        let mut v = que(r, f);
        if i > 0 {
            let n = r.file_name().and_then(|x| x.to_str()).unwrap_or("");
            for x in &mut v {
                x.fichero = format!("{n}/{}", x.fichero);
                if let Some(vi) = x.vista.as_mut() {
                    vi.0 = format!("{n}/{}", vi.0);
                }
            }
        }
        v
    }).collect()
}

/// Como `cruzar`, con el código del sistema repartido en varias carpetas (sistema.fuente.junto).
pub fn cruzar_varios(raices: &[(&Path, &[PathBuf])], pieza_de: &dyn Fn(&str) -> Option<String>) -> Vec<Value> {
    let rutas = juntar(raices, &|r, f| backend(r, f));
    let pre = prefijos(&rutas);
    let llam = juntar(raices, &|r, f| llamadas_con(r, f, &pre));
    if rutas.len() < 3 || llam.is_empty() {
        return Vec::new();
    }
    let mut rotas: BTreeMap<String, Vec<&Ruta>> = BTreeMap::new();
    let mut usadas = HashSet::new();
    for l in &llam {
        match mejor(l, &rutas, &pre) {
            Some(i) => { usadas.insert(i); }
            None if !l.suelta && !pre.contains(&l.patron) && !fichero_estatico(&l.patron) => rotas.entry(l.patron.clone()).or_default().push(l),
            None => {}
        }
    }
    let mut h = Vec::new();
    for (patron, ls) in &rotas {
        let mut x = json!({"tipo": "flujo", "gravedad": "media", "auto": true, "origen": "analisis", "verificado": false,
            "frase": format!("El frontend llama a {patron} y el backend no tiene esa ruta: esa acción fallará."),
            "codigo": ls.iter().take(5).map(|l| json!({"ruta": l.fichero, "linea": l.linea})).collect::<Vec<_>>(),
            "arreglo": "Comprobar si la ruta cambió de nombre en el backend o si falta implementarla. Puede ser un falso aviso si el frontend llama a otro servidor."});
        let ps: Vec<String> = ls.iter().filter_map(|l| pieza_de(&l.fichero)).collect::<HashSet<_>>().into_iter().collect();
        if !ps.is_empty() {
            x["piezas"] = json!(ps);
        }
        h.push(x);
    }
    let sobran: Vec<&Ruta> = rutas.iter().enumerate().filter(|(i, r)| !usadas.contains(i) && !de_fuera(&r.patron)).map(|(_, r)| r).collect();
    // Si el frontend de aquí usa menos de la mitad de las rutas, el cliente principal está en otro sitio (el móvil, otra
    // aplicación): avisar de todas sería ruido.
    if llam.len() >= 10 && !sobran.is_empty() && usadas.len() * 2 >= rutas.len() {
        let nombres: Vec<&str> = sobran.iter().take(12).map(|r| r.patron.as_str()).collect();
        let mut x = json!({"tipo": "muerto", "gravedad": "baja", "auto": true, "origen": "analisis", "verificado": false, "id": "rutas-sin-llamar",
            "frase": format!("{} rutas del backend no las llama el frontend: {}{}.", sobran.len(), nombres.join(", "), if sobran.len() > 12 { "…" } else { "" }),
            "codigo": sobran.iter().take(12).map(|r| json!({"ruta": r.fichero, "linea": r.linea})).collect::<Vec<_>>(),
            "arreglo": "Mirar si las usa alguien de fuera (otra aplicación, el móvil, un proveedor). Si no, sobran: menos código y menos superficie de ataque."});
        let ps: Vec<String> = sobran.iter().filter_map(|r| pieza_de(r.atiende()).or_else(|| pieza_de(&r.fichero))).collect::<HashSet<_>>().into_iter().collect();
        if !ps.is_empty() {
            x["piezas"] = json!(ps);
        }
        h.push(x);
    }
    h
}

/// Las llamadas del frontend a rutas del backend, como conexiones del mapa: de la pieza que llama a la pieza que
/// atiende, con las rutas que lleva y dónde se llama. Así cada pantalla queda unida a la parte del servidor que usa.
pub fn conexiones(raices: &[(&Path, &[PathBuf])], pieza_de: &dyn Fn(&str) -> Option<String>) -> Vec<Value> {
    let rutas = juntar(raices, &|r, f| backend(r, f));
    let pre = prefijos(&rutas);
    let llam = juntar(raices, &|r, f| llamadas_con(r, f, &pre));
    let mut pares: BTreeMap<(String, String), (Vec<String>, Vec<&Ruta>)> = BTreeMap::new();
    for l in &llam {
        let Some(i) = mejor(l, &rutas, &pre) else { continue };
        // La pieza que atiende: la de la vista si se sabe (en Django, la app), si no la del fichero de rutas.
        let (Some(a), Some(b)) = (pieza_de(&l.fichero), pieza_de(rutas[i].atiende()).or_else(|| pieza_de(&rutas[i].fichero))) else { continue };
        if a == b {
            continue;
        }
        let e = pares.entry((a, b)).or_default();
        if !e.0.contains(&rutas[i].patron) {
            e.0.push(rutas[i].patron.clone());
        }
        e.1.push(l);
    }
    pares.into_iter().map(|((a, b), (rs, ls))| {
        let mas = if rs.len() > 3 { format!(" y {} más", rs.len() - 3) } else { String::new() };
        json!({"de": a, "a": b, "efecto": "net.call", "lleva": format!("HTTP {}{mas}", rs.iter().take(3).cloned().collect::<Vec<_>>().join(", ")),
            "codigo": ls.iter().take(3).map(|l| json!({"ruta": l.fichero, "linea": l.linea})).collect::<Vec<_>>(), "origen": "analisis"})
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normaliza_y_casa() {
        assert_eq!(normalizar("api/sso/start/<slug:slug>/"), "/api/sso/start/{}");
        assert_eq!(normalizar(r"^api/help/articles/(?P<slug>[a-z0-9]+(?:[.\-][a-z0-9]+)*)/$"), "/api/help/articles/{}");
        assert_eq!(normalizar("/absences/${id}/justification/?x=1"), "/absences/{}/justification");
        assert!(casa("/absences/{}/justification", "/absences/{}/justification"));
        assert!(casa("/punches/{}", "/punches"));
        assert!(casa("/punches/items{}", "/punches/items-por-dia"));
        assert!(!casa("/punches/x", "/shifts/x"));
        assert_eq!(normalizar("/api/avisos/[[...path]]"), "/api/avisos/**");
        assert_eq!(normalizar("/api/applications/{}/credentials/(?P<credential>[^/.]+)/revoke"), "/api/applications/{}/credentials/{}/revoke");
        assert!(casa("/api/avisos/{}/apoyo", "/api/avisos/**"));
        assert!(casa("/api/avisos", "/api/avisos/**"));
        // Un cliente con su propia base: la llamada casa con el final de una sola ruta.
        let r = |p: &str| Ruta { vista: None, patron: p.into(), fichero: String::new(), linea: 1, suelta: false };
        let rutas = [r("/api/v1/access-control/records/{}/exit"), r("/api/v1/list"), r("/api/v2/list")];
        assert_eq!(mejor(&r("/records/{}/exit"), &rutas, &["".into()]), Some(0));
        assert_eq!(mejor(&r("/list"), &rutas, &["".into()]), None);
    }

    #[test]
    fn django_con_router_include_y_acciones() {
        let d = std::env::temp_dir().join(format!("pc-rutas-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("config")).unwrap();
        fs::create_dir_all(d.join("apps")).unwrap();
        fs::write(d.join("config/urls.py"), "router = DefaultRouter()\nrouter.register(\"punches\", PunchViewSet, basename=\"p\")\nauth = [\n    path(\"me/\", MeView.as_view()),\n]\nurlpatterns = [\n    path(\"api/auth/\", include((auth, \"auth\"))),\n    path(\"api/\", include(router.urls)),\n]\n").unwrap();
        fs::write(d.join("apps/views.py"), "class PunchViewSet(ViewSet):\n    @action(detail=False, methods=[\"get\"])\n    def today(self, request):\n        pass\n").unwrap();
        let fs_ = vec![d.join("config/urls.py"), d.join("apps/views.py")];
        let mut v: Vec<String> = backend(&d, &fs_).into_iter().map(|r| r.patron).collect();
        v.sort();
        assert_eq!(v, ["/api/auth/me", "/api/punches", "/api/punches/today", "/api/punches/{}"]);
        // Un router sumado a la lista sin include, como parques/reports/urls.py.
        fs::create_dir_all(d.join("informes")).unwrap();
        fs::write(d.join("config/urls.py"), "urlpatterns = [\n    path(\"api/v1/\", include((\"informes.urls\", \"i\"))),\n]\n").unwrap();
        fs::write(d.join("informes/urls.py"), "router = DefaultRouter()\nrouter.register(r\"reports\", ReportViewSet)\nurlpatterns = router.urls + [\n    path(\"reports/<int:pk>/images/\", vista),\n]\n").unwrap();
        fs::write(d.join("informes/views.py"), "class ReportViewSet(ModelViewSet):\n    @action(detail=True, methods=[\"post\"], url_path=\"pdf-tandas\")\n    def pdf_tandas(self, request, pk=None):\n        pass\n").unwrap();
        let fs_ = vec![d.join("config/urls.py"), d.join("informes/urls.py"), d.join("informes/views.py")];
        let mut v: Vec<String> = backend(&d, &fs_).into_iter().map(|r| r.patron).collect();
        v.sort();
        assert_eq!(v, ["/api/v1/reports", "/api/v1/reports/{}", "/api/v1/reports/{}/images", "/api/v1/reports/{}/pdf-tandas"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn ficheros_websocket_y_cliente_en_rust_cuentan_como_llamadas() {
        let d = std::env::temp_dir().join(format!("pc-llamadas-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("index.html"), "<link rel=\"manifest\" href=\"/manifest.webmanifest\">\n<script>js('/xterm.js');\nnew WebSocket(`ws://${location.host}/api/terminal/ws?id=${id}`);\n</script>\n").unwrap();
        fs::write(d.join("mcp.rs"), "http(e.puerto, \"POST\", \"/api/foco\", Some(&v))?;\n").unwrap();
        fs::write(d.join("servidor.rs"), "match (m, r) {\n    (\"GET\", \"/api/estado\") => estado(),\n}\n").unwrap();
        let fs_ = vec![d.join("index.html"), d.join("mcp.rs"), d.join("servidor.rs")];
        let mut v: Vec<String> = llamadas(&d, &fs_).into_iter().map(|r| r.patron).collect();
        v.sort();
        assert_eq!(v, ["/api/foco", "/api/terminal/ws", "/manifest.webmanifest", "/xterm.js"]);
        let _ = fs::remove_dir_all(&d);
    }
}

/// Texto para la IA (`pactocode --rutas` y la herramienta MCP): las rutas del backend con quién las llama, y las
/// llamadas que no atiende nadie.
pub fn informe(raiz: &Path) -> String {
    informe_varios(&[raiz])
}

/// Como `informe`, con el código repartido en varias carpetas (el frontend y el backend en repositorios distintos):
/// las rutas y las llamadas de todas se cruzan juntas, y cada fichero lleva delante el nombre de su carpeta.
pub fn informe_varios(raices: &[&Path]) -> String {
    let varias = raices.len() > 1;
    let pon = |raiz: &Path, mut v: Vec<Ruta>| {
        if varias {
            let n = raiz.file_name().and_then(|x| x.to_str()).unwrap_or("");
            for r in &mut v {
                r.fichero = format!("{n}/{}", r.fichero);
            }
        }
        v
    };
    let listas: Vec<(&Path, Vec<PathBuf>)> = raices.iter().map(|r| (*r, crate::detectar::recorrer(r))).collect();
    let rutas: Vec<Ruta> = listas.iter().flat_map(|(r, f)| pon(r, backend(r, f))).collect();
    let pre = prefijos(&rutas);
    let llam: Vec<Ruta> = listas.iter().flat_map(|(r, f)| pon(r, llamadas_con(r, f, &pre))).collect();
    let raiz = raices.iter().map(|r| r.display().to_string()).collect::<Vec<_>>().join(" + ");
    let mut quien: Vec<Vec<&Ruta>> = vec![Vec::new(); rutas.len()];
    let mut rotas = Vec::new();
    for l in &llam {
        match mejor(l, &rutas, &pre) {
            Some(i) => quien[i].push(l),
            None if !l.suelta && !pre.contains(&l.patron) && !fichero_estatico(&l.patron) => rotas.push(l),
            None => {}
        }
    }
    let mut o = format!("# Rutas de {} ({} en el backend, {} llamadas desde el frontend; prefijos probados: {:?})\n", raiz, rutas.len(), llam.len(), pre);
    for (r, q) in rutas.iter().zip(&quien) {
        let quienes: Vec<String> = q.iter().take(3).map(|l| format!("{}:{}", l.fichero, l.linea)).collect();
        o.push_str(&format!("{}  [{}:{}]  <- {}\n", r.patron, r.fichero, r.linea, if quienes.is_empty() { "nadie".into() } else { format!("{}{}", quienes.join(", "), if q.len() > 3 { format!(" (+{})", q.len() - 3) } else { String::new() }) }));
    }
    if rutas.len() < 3 && !rotas.is_empty() {
        o.push_str(&format!("\nNo encuentro las rutas del backend aquí: {} llamadas sin cruzar. Si el backend vive en otro repositorio, pásalo también.\n", rotas.len()));
    } else if !rotas.is_empty() {
        o.push_str("\n## Llamadas sin ruta en el backend\n");
        for l in rotas {
            o.push_str(&format!("{}  [{}:{}]\n", l.patron, l.fichero, l.linea));
        }
    }
    o
}
