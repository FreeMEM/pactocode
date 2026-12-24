//! Quién puede llamar a cada vista de Django REST Framework sin sesión.
//!
//! Lee las clases de vista y las funciones con `@api_view`: su `permission_classes` (o el decorador
//! `@permission_classes`, o el de `@action`) y si escriben (métodos post/put/patch/delete, create/update/destroy, o una
//! base que los trae, como ModelViewSet). Si una vista abierta (`AllowAny`) escribe y su nombre no dice que sea
//! pública por diseño (login, SSO, webhooks…), es un aviso. También avisa si el proyecto no pone un permiso por defecto.

use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Vista {
    pub nombre: String,
    pub fichero: String,
    pub linea: usize,
    pub abierta: bool,
    pub escribe: bool,
    pub publica: bool,
}

const ESCRIBEN_BASES: &[&str] = &["ModelViewSet", "CreateAPIView", "UpdateAPIView", "DestroyAPIView", "ListCreateAPIView",
    "RetrieveUpdateAPIView", "RetrieveDestroyAPIView", "RetrieveUpdateDestroyAPIView", "CreateModelMixin", "UpdateModelMixin", "DestroyModelMixin"];
const ESCRIBEN_METODOS: &[&str] = &["post", "put", "patch", "delete", "create", "update", "partial_update", "destroy", "perform_create",
    "perform_update", "perform_destroy"];
const PUBLICAS: &[&str] = &["login", "logout", "sso", "oauth", "oidc", "saml", "callback", "password", "reset", "register", "signup",
    "invite", "invitation", "token", "refresh", "health", "ping", "status", "version", "public", "webhook", "hook", "delivery", "schema",
    "docs", "swagger", "redoc", "csrf", "unsubscribe", "verify", "confirm", "magic", "otp", "metrics", "manifest", "config",
    "signin", "signout", "entrar", "salir", "contrasena", "segundopaso", "2fa", "mfa", "totp", "baja", "introspect", "revoke"];

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

fn sangria(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// Lee las vistas de un fichero de Python.
pub fn vistas(texto: &str, fichero: &str) -> Vec<Vista> {
    static CLASE: OnceLock<Regex> = OnceLock::new();
    static PERM: OnceLock<Regex> = OnceLock::new();
    static DEF: OnceLock<Regex> = OnceLock::new();
    let clase = CLASE.get_or_init(|| re(r"^(\s*)class\s+(\w+)\s*\(([^)]*)\)\s*:"));
    let perm = PERM.get_or_init(|| re(r"permission_classes\s*(?::[^=]*)?=\s*[\[(]([^\])]*)"));
    let def = DEF.get_or_init(|| re(r"^\s*(?:async\s+)?def\s+(\w+)\s*\("));
    let lineas: Vec<&str> = texto.lines().collect();
    let publica = |n: &str| { let n = n.to_lowercase(); PUBLICAS.iter().any(|p| n.contains(p)) };
    let mut v = Vec::new();
    let mut i = 0;
    while i < lineas.len() {
        let l = lineas[i];
        if let Some(c) = clase.captures(l) {
            let bases = c[3].to_string();
            let es_vista = bases.contains("APIView") || bases.contains("ViewSet") || bases.contains("Mixin") || bases.contains("GenericAPIView");
            let ind = c[1].len();
            let nombre = c[2].to_string();
            let mut j = i + 1;
            // Por nombre entero: `ReadOnlyModelViewSet` lleva dentro el texto `ModelViewSet` y no escribe.
            let clases: Vec<&str> = bases.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
            let (mut abierta, mut vacia, mut escribe) = (false, false, ESCRIBEN_BASES.iter().any(|b| clases.contains(b)));
            // Otra llave que no es la sesión: un mixin de API key o firma, o una autenticación propia (token de máquina).
            let mut propia = ["APIKey", "ApiKey", "Signature", "Hmac", "Firma", "Token", "Secret"].iter().any(|k| bases.contains(k));
            let mut acciones_abiertas = Vec::new();
            let mut pendiente_abierta = false;
            while j < lineas.len() {
                let lj = lineas[j];
                if !lj.trim().is_empty() && sangria(lj) <= ind && !lj.trim_start().starts_with('#') && !lj.trim_start().starts_with(')') {
                    break;
                }
                if let Some(a) = lj.trim_start().strip_prefix("authentication_classes") {
                    let dentro = a.split(['[', '(']).nth(1).unwrap_or("").split([']', ')']).next().unwrap_or("").trim();
                    if !dentro.is_empty() && !dentro.split(',').all(|x| x.contains("Session") || x.contains("Basic") || x.trim().is_empty()) {
                        propia = true;
                    }
                }
                if let Some(p) = perm.captures(lj) {
                    let dentro = p[1].trim();
                    let en_accion = lj.contains("@action") || lj.trim_start().starts_with("permission_classes=");
                    if dentro.contains("AllowAny") {
                        if en_accion { pendiente_abierta = true } else { abierta = true }
                    } else if dentro.is_empty() && !en_accion {
                        vacia = true;
                    }
                }
                if let Some(d) = def.captures(lj) {
                    let m = d[1].to_string();
                    if ESCRIBEN_METODOS.contains(&m.as_str()) {
                        escribe = true;
                    }
                    if pendiente_abierta {
                        acciones_abiertas.push((m, j + 1));
                        pendiente_abierta = false;
                    }
                }
                j += 1;
            }
            if es_vista {
                if abierta || vacia {
                    v.push(Vista { publica: publica(&nombre) || propia, nombre: nombre.clone(), fichero: fichero.into(), linea: i + 1, abierta: true, escribe });
                }
                for (m, ln) in acciones_abiertas {
                    let ancho = lineas.get(ln.saturating_sub(4)..ln).map(|x| x.join(" ")).unwrap_or_default();
                    let escribe_a = ancho.contains("post") || ancho.contains("put") || ancho.contains("patch") || ancho.contains("delete") || ancho.contains("detail=True");
                    v.push(Vista { publica: publica(&m) || publica(&nombre), nombre: format!("{nombre}.{m}"), fichero: fichero.into(), linea: ln, abierta: true, escribe: escribe_a });
                }
            }
            i = j;
            continue;
        }
        // Vistas de función: @api_view([...]) con @permission_classes([AllowAny]).
        if l.trim_start().starts_with("@api_view") {
            let mut k = i;
            let mut abierta = false;
            while k < lineas.len() && lineas[k].trim_start().starts_with('@') {
                if lineas[k].contains("permission_classes") && lineas[k].contains("AllowAny") {
                    abierta = true;
                }
                k += 1;
            }
            let escribe = ["POST", "PUT", "PATCH", "DELETE"].iter().any(|m| l.contains(m));
            if abierta {
                if let Some(d) = lineas.get(k).and_then(|x| def.captures(x)) {
                    let n = d[1].to_string();
                    v.push(Vista { publica: publica(&n), nombre: n, fichero: fichero.into(), linea: k + 1, abierta: true, escribe });
                }
            }
            i = k.max(i + 1);
            continue;
        }
        i += 1;
    }
    v
}

/// Serializers cuyo `validate` llama a `clean()`/`full_clean()` solo dentro de `if not self.instance:` (o
/// `if self.instance is None:`): al editar por PUT/PATCH las reglas del modelo no se comprueban. Da clase y línea.
pub fn validan_solo_al_crear(texto: &str) -> Vec<(String, usize)> {
    let lineas: Vec<&str> = texto.lines().collect();
    let al_crear = re(r"^\s*if\s+(not\s+self\.instance|self\.instance\s+is\s+None)\s*:");
    let limpia = re(r"\.(full_)?clean\(");
    // Las clases abiertas con su sangría: la de `Meta`, por dentro, no es la del serializer.
    let mut clases: Vec<(usize, String)> = Vec::new();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lineas.len() {
        let l = lineas[i];
        if !l.trim().is_empty() && !l.trim_start().starts_with('#') {
            let s = sangria(l);
            while clases.last().is_some_and(|(c, _)| *c >= s) { clases.pop(); }
            if let Some(c) = l.trim_start().strip_prefix("class ") {
                clases.push((s, c.split(['(', ':']).next().unwrap_or("").trim().to_string()));
            }
        }
        if !l.trim_start().starts_with("def validate(self") {
            i += 1;
            continue;
        }
        let clase = clases.last().map(|(_, c)| c.clone()).unwrap_or_default();
        let d = sangria(l);
        let (mut dentro, mut fuera) = (None, false);
        let mut bloque: Option<usize> = None;
        let mut j = i + 1;
        while j < lineas.len() {
            let lj = lineas[j];
            if lj.trim().is_empty() || lj.trim_start().starts_with('#') { j += 1; continue; }
            let s = sangria(lj);
            if s <= d { break; }
            if bloque.is_some_and(|b| s <= b) { bloque = None; }
            if bloque.is_none() && al_crear.is_match(lj) { bloque = Some(s); j += 1; continue; }
            if limpia.is_match(lj) {
                if bloque.is_some() { dentro.get_or_insert(j + 1); } else { fuera = true; }
            }
            j += 1;
        }
        if let (Some(_), false) = (dentro, fuera) {
            out.push((clase.clone(), i + 1));
        }
        i = j;
    }
    out
}

/// Avisos de permisos para un proyecto.
pub fn revisar(raiz: &Path, ficheros: &[PathBuf], pieza_de: &dyn Fn(&str) -> Option<String>) -> Vec<Value> {
    let mut todas = Vec::new();
    let mut usa_drf = false;
    let mut defecto = false;
    let mut solo_crear: Vec<(String, String, usize)> = Vec::new();
    for f in ficheros {
        if f.extension().is_none_or(|x| x != "py") {
            continue;
        }
        let rel = f.strip_prefix(raiz).unwrap_or(f).to_string_lossy().replace('\\', "/");
        if rel.contains("/tests/") || rel.contains("/migrations/") || rel.split('/').next_back().is_some_and(|n| n.starts_with("test")) {
            continue;
        }
        let Ok(t) = std::fs::read_to_string(raiz.join(&rel)) else { continue };
        if t.contains("rest_framework") {
            usa_drf = true;
        }
        if t.contains("DEFAULT_PERMISSION_CLASSES") {
            defecto = true;
        }
        if t.contains("permission_classes") {
            todas.extend(vistas(&t, &rel));
        }
        if t.contains("self.instance") && t.contains("clean(") {
            solo_crear.extend(validan_solo_al_crear(&t).into_iter().map(|(c, l)| (c, rel.clone(), l)));
        }
    }
    let mut h = Vec::new();
    for (clase, fichero, linea) in &solo_crear {
        let mut x = json!({"tipo": "seguridad", "gravedad": "media", "auto": true, "origen": "analisis", "verificado": false,
            "frase": format!("{clase} comprueba las reglas del modelo (clean) solo al crear: al editar por PUT o PATCH no se comprueban."),
            "codigo": [{"ruta": fichero, "linea": linea}],
            "arreglo": "Llamar a clean() también al editar, con los datos actuales mezclados con los nuevos; o quitar PUT y PATCH de la vista si no se debe poder editar."});
        x["piezas"] = json!(pieza_de(fichero).into_iter().collect::<Vec<_>>());
        h.push(x);
    }
    if usa_drf && !defecto {
        h.push(json!({"tipo": "seguridad", "gravedad": "media", "auto": true, "origen": "analisis", "verificado": false,
            "frase": "El proyecto usa Django REST Framework y no fija DEFAULT_PERMISSION_CLASSES: la vista que olvide poner permission_classes queda abierta a cualquiera.",
            "arreglo": "Poner en REST_FRAMEWORK de settings \"DEFAULT_PERMISSION_CLASSES\": [\"rest_framework.permissions.IsAuthenticated\"] y abrir a mano solo lo público.", "piezas": [], "codigo": []}));
    }
    for v in todas.iter().filter(|v| v.escribe && !v.publica) {
        let mut x = json!({"tipo": "seguridad", "gravedad": "media", "auto": true, "origen": "analisis", "verificado": false,
            "frase": format!("La vista {} acepta escrituras sin sesión (AllowAny) y su nombre no dice que sea pública.", v.nombre),
            "codigo": [{"ruta": v.fichero, "linea": v.linea}],
            "arreglo": "Comprobar si de verdad debe poder usarla cualquiera. Si no, quitar AllowAny; si sí, que valide otra cosa (firma, token de un solo uso, límite de peticiones)."});
        x["piezas"] = json!(pieza_de(&v.fichero).into_iter().collect::<Vec<_>>());
        h.push(x);
    }
    let resto: Vec<&Vista> = todas.iter().filter(|v| !v.escribe || v.publica).collect();
    if !resto.is_empty() {
        let mut ps: Vec<String> = resto.iter().filter_map(|v| pieza_de(&v.fichero)).collect();
        ps.sort();
        ps.dedup();
        h.push(json!({"tipo": "seguridad", "gravedad": "baja", "auto": true, "origen": "analisis", "verificado": false, "id": "vistas-sin-sesion",
            "frase": format!("{} vistas se pueden usar sin sesión (AllowAny), públicas a propósito por su nombre, de solo lectura o con su propia llave (token de máquina, API key): {}.", resto.len(),
                resto.iter().take(8).map(|v| v.nombre.as_str()).collect::<Vec<_>>().join(", ") + if resto.len() > 8 { "…" } else { "" }),
            "codigo": resto.iter().take(20).map(|v| json!({"ruta": v.fichero, "linea": v.linea})).collect::<Vec<_>>(), "piezas": ps,
            "arreglo": "Repasar la lista: cada una debería tener límite de peticiones y no devolver datos de otras personas."}));
    }
    h
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn valida_solo_al_crear() {
        let malo = "class VotoS(serializers.ModelSerializer):\n    class Meta:\n        model = Vote\n\n    def validate(self, data):\n        if not self.instance:\n            v = Vote(**data)\n            v.clean()\n        return data\n";
        let bueno = "class SitioS(serializers.ModelSerializer):\n    def validate(self, attrs):\n        if not self.instance:\n            attrs['user'] = 1\n        i = Sitio(**attrs)\n        i.full_clean()\n        return attrs\n";
        let otro = "class T(serializers.Serializer):\n    def validate(self, attrs):\n        if self.instance is None:\n            return attrs\n        x.clean()\n";
        assert_eq!(validan_solo_al_crear(malo), vec![("VotoS".to_string(), 5)]);
        assert!(validan_solo_al_crear(bueno).is_empty());
        assert!(validan_solo_al_crear(otro).is_empty());
    }

    #[test]
    fn solo_lectura_no_escribe() {
        let v = vistas("class Resultados(viewsets.ReadOnlyModelViewSet):\n    permission_classes = [AllowAny]\n\n    @action(detail=False, methods=[\"get\"])\n    def stats(self, request):\n        pass\n\nclass Votos(viewsets.ModelViewSet):\n    permission_classes = [AllowAny]\n", "v.py");
        let r: Vec<(&str, bool)> = v.iter().map(|x| (x.nombre.as_str(), x.escribe)).collect();
        assert_eq!(r, vec![("Resultados", false), ("Votos", true)]);
    }

    #[test]
    fn ve_vistas_abiertas() {
        let t = r#"
class LoginView(APIView):
    permission_classes = [AllowAny]

    def post(self, request):
        pass

class NotasViewSet(viewsets.ModelViewSet):
    permission_classes: ClassVar[list] = [AllowAny]
    queryset = Nota.objects.all()

class Lista(generics.ListAPIView):
    permission_classes = [IsAuthenticated]

class Mixta(viewsets.GenericViewSet):
    permission_classes = [IsAuthenticated]

    @action(detail=False, methods=["post"], permission_classes=[AllowAny])
    def importar(self, request):
        pass

class Webhook(APIView):
    authentication_classes = [ChirpTokenAuthentication]
    permission_classes = [AllowAny]

    def post(self, request):
        pass

@api_view(["POST"])
@permission_classes([AllowAny])
def recibir(request):
    pass
"#;
        let v = vistas(t, "app/views.py");
        let r: Vec<(String, bool, bool)> = v.iter().map(|x| (x.nombre.clone(), x.escribe, x.publica)).collect();
        assert_eq!(r, [("LoginView".into(), true, true), ("NotasViewSet".into(), true, false), ("Mixta.importar".into(), true, false), ("Webhook".into(), true, true), ("recibir".into(), true, false)]);
    }
}
