//! Secretos y datos personales con forma conocida: la lista común de `auditar` (buscar secretos escritos en el código),
//! `fragmento::tapar` (tapar lo que se enseña del código) y el correo (tapar antes de entregar un mensaje a la IA).
//!
//! Los patrones de credenciales salen de los nuestros de antes y de la lista de "Memory Defense" de Hindsight
//! (hindsight-api-slim/hindsight_api/extensions/memory_defense.py, MIT; 46 patrones en el código, 45 en su
//! documentación), comparados uno a uno el 2026-12-20. Los datos personales se comprueban además con su dígito de
//! control (Luhn para tarjetas, módulo 97 para IBAN, la letra para DNI y NIE), para no tapar cualquier número largo.

use regex::Regex;
use std::sync::OnceLock;

/// Un patrón: su nombre corto, qué es en palabras ("un token de GitHub"), su gravedad y si es un dato personal (no una
/// credencial).
pub struct Patron {
    pub nombre: &'static str,
    pub que: &'static str,
    pub grave: &'static str,
    pub personal: bool,
    pub re: Regex,
    valida: fn(&str) -> bool,
}

fn siempre(_: &str) -> bool { true }

fn digitos(t: &str) -> Vec<u32> { t.chars().filter_map(|c| c.to_digit(10)).collect() }

/// Tarjeta: 13 a 19 cifras, Luhn bien y no todas iguales.
fn luhn(t: &str) -> bool {
    let d = digitos(t);
    if !(13..=19).contains(&d.len()) || d.iter().all(|x| *x == d[0]) { return false; }
    let s: u32 = d.iter().rev().enumerate().map(|(i, &x)| if i % 2 == 1 { let y = x * 2; if y > 9 { y - 9 } else { y } } else { x }).sum();
    s % 10 == 0
}

/// IBAN: el módulo 97 de sus cifras (con las letras como números y las cuatro primeras al final) da 1.
fn iban(t: &str) -> bool {
    let s: String = t.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    if s.len() < 15 || s.len() > 34 { return false; }
    let r = format!("{}{}", &s[4..], &s[..4]);
    let mut m: u64 = 0;
    for c in r.chars() {
        let v = if c.is_ascii_digit() { c as u64 - '0' as u64 } else { c as u64 - 'A' as u64 + 10 };
        m = if v >= 10 { (m * 100 + v) % 97 } else { (m * 10 + v) % 97 };
    }
    m == 1
}

/// DNI o NIE español: la letra de control cuadra con el número.
fn dni(t: &str) -> bool {
    let t = t.to_uppercase();
    let (num, letra) = t.split_at(t.len() - 1);
    let num = match num.chars().next() {
        Some('X') => format!("0{}", &num[1..]),
        Some('Y') => format!("1{}", &num[1..]),
        Some('Z') => format!("2{}", &num[1..]),
        _ => num.to_string(),
    };
    let Ok(n) = num.parse::<u64>() else { return false };
    "TRWAGMYFPDXBNJZSQVHLCKE".chars().nth((n % 23) as usize).map(String::from).as_deref() == Some(letra)
}

/// La lista entera, en orden: de lo más concreto a lo más general (`sk-ant-` antes que `sk-`).
pub fn patrones() -> &'static [Patron] {
    static P: OnceLock<Vec<Patron>> = OnceLock::new();
    P.get_or_init(|| {
        // `\b` delante y detrás: un token no empieza ni acaba a mitad de una palabra.
        let t = |nombre, re: &str, que, grave| Patron { nombre, que, grave, personal: false, re: Regex::new(&format!(r"\b(?:{re})\b")).unwrap(), valida: siempre };
        let crudo = |nombre, re: &str, que, grave| Patron { nombre, que, grave, personal: false, re: Regex::new(re).unwrap(), valida: siempre };
        let pers = |nombre, re: &str, que, valida| Patron { nombre, que, grave: "media", personal: true, re: Regex::new(re).unwrap(), valida };
        vec![
            crudo("clave_privada", r"-----BEGIN (?:RSA |EC |DSA |OPENSSH |PGP |ENCRYPTED )?PRIVATE KEY(?: BLOCK)?-----", "una clave privada", "alta"),
            // IA
            t("anthropic", r"sk-ant-[A-Za-z0-9_-]{20,}", "una clave de API de Anthropic", "alta"),
            t("openai_proyecto", r"sk-proj-[A-Za-z0-9_-]{40,}", "una clave de API de OpenAI", "alta"),
            t("openai_admin", r"sk-admin-[A-Za-z0-9_-]{40,}", "una clave de administración de OpenAI", "alta"),
            t("stripe", r"[sr]k_(?:live|test)_[A-Za-z0-9]{20,}", "una clave de Stripe", "alta"),
            t("sk", r"sk-[A-Za-z0-9_-]{20,}", "una clave de API (sk-…)", "alta"),
            t("google", r"AIza[0-9A-Za-z_-]{35}", "una clave de Google", "media"),
            t("google_oauth", r"ya29\.[0-9A-Za-z_-]{20,}", "un token de acceso de Google", "alta"),
            t("xai", r"xai-[A-Za-z0-9]{40,}", "una clave de xAI", "alta"),
            t("groq", r"gsk_[A-Za-z0-9]{20,}", "una clave de Groq", "alta"),
            t("huggingface", r"hf_[A-Za-z0-9]{30,}", "un token de Hugging Face", "alta"),
            t("replicate", r"r8_[A-Za-z0-9]{30,}", "un token de Replicate", "alta"),
            t("perplexity", r"pplx-[A-Za-z0-9]{40,}", "una clave de Perplexity", "alta"),
            t("databricks", r"dapi[a-f0-9]{32}", "un token de Databricks", "alta"),
            t("hindsight", r"hsk_(?:sys_)?[0-9a-f]{32}(?:_[0-9a-f]{8,})?", "una clave de Hindsight", "alta"),
            // Nube
            t("aws", r"(?:AKIA|ASIA)[0-9A-Z]{16}", "una clave de acceso de AWS", "alta"),
            crudo("aws_secreta", r#"(?i)aws.{0,20}?(?:secret|private)?[\s_-]?access[\s_-]?key[\s_-]?["']?\s*[:=]\s*["']?[A-Za-z0-9/+=]{40}\b"#, "una clave secreta de AWS", "alta"),
            t("digitalocean", r"do[por]_v1_[a-f0-9]{64}", "un token de DigitalOcean", "alta"),
            // Código e integración continua
            t("github", r"gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{40,}", "un token de GitHub", "alta"),
            t("gitlab", r"glpat-[A-Za-z0-9_-]{20,}", "un token de GitLab", "alta"),
            t("npm", r"npm_[A-Za-z0-9]{36}", "un token de npm", "alta"),
            t("pypi", r"pypi-AgEIcHlwaS5vcmc[A-Za-z0-9_-]{20,}", "un token de PyPI", "alta"),
            // Pagos
            t("square", r"sq0(?:atp|csp)-[A-Za-z0-9_-]{22,}", "un token de Square", "alta"),
            t("braintree", r"access_token\$production\$[a-z0-9]{16}\$[a-f0-9]{32}", "un token de Braintree", "alta"),
            // Comunicaciones
            t("slack", r"xox[abeprs]-[0-9A-Za-z-]{10,}", "un token de Slack", "alta"),
            crudo("slack_webhook", r"https://hooks\.slack\.com/services/T[A-Za-z0-9_]{8,}/B[A-Za-z0-9_]{8,}/[A-Za-z0-9_]{20,}", "un webhook de Slack", "alta"),
            t("twilio", r"SK[0-9a-f]{32}", "una clave de Twilio", "alta"),
            t("sendgrid", r"SG\.[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}", "una clave de SendGrid", "alta"),
            t("mailgun", r"key-[a-f0-9]{32}", "una clave de Mailgun", "alta"),
            t("discord", r"[MNO][A-Za-z0-9_-]{23,25}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,38}", "un token de bot de Discord", "alta"),
            t("telegram", r"[0-9]{8,10}:AA[A-Za-z0-9_-]{33}", "un token de bot de Telegram", "alta"),
            t("shopify", r"shp(?:at|ss|ca|pa)_[a-fA-F0-9]{32}", "un token de Shopify", "alta"),
            // Bases de datos con usuario y contraseña en la dirección
            crudo("url_con_clave", r"\b(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis|rediss|amqps?)://[^\s:/@]+:[^\s/@]+@[^\s'\x22]+", "una dirección con usuario y contraseña", "alta"),
            t("jwt", r"eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}", "un token JWT", "media"),
            // Datos personales
            pers("tarjeta", r"\b(?:\d{4}[ -]?){3}\d{1,7}\b", "un número de tarjeta", luhn),
            pers("iban", r"\b[A-Z]{2}\d{2}(?:[ ]?[A-Z0-9]{4}){2,7}(?:[ ]?[A-Z0-9]{1,4})?\b", "un IBAN", iban),
            pers("dni", r"\b(?:\d{8}|[XYZ]\d{7})[A-Z]\b", "un DNI o NIE", dni),
            pers("ssn", r"\b\d{3}-\d{2}-\d{4}\b", "un número de la Seguridad Social de EE. UU.", siempre),
        ]
    })
}

/// Lo que se encontró en un texto: el patrón y dónde (bytes).
pub struct Hallado { pub patron: &'static Patron, pub ini: usize, pub fin: usize }

/// Todo lo que casa en `t`, sin solapes (gana el que empieza antes; a igual inicio, el que va antes en la lista).
pub fn buscar(t: &str, personales: bool) -> Vec<Hallado> {
    buscar_si(t, &|p| personales || !p.personal)
}

/// Como `buscar`, solo con los patrones que `usar` acepta.
pub fn buscar_si(t: &str, usar: &dyn Fn(&Patron) -> bool) -> Vec<Hallado> {
    let mut v: Vec<Hallado> = Vec::new();
    for p in patrones() {
        if !usar(p) { continue; }
        for m in p.re.find_iter(t) {
            if (p.valida)(m.as_str()) { v.push(Hallado { patron: p, ini: m.start(), fin: m.end() }); }
        }
    }
    let pos = |p: &Patron| patrones().iter().position(|x| std::ptr::eq(x, p)).unwrap_or(usize::MAX);
    v.sort_by(|a, b| a.ini.cmp(&b.ini).then(pos(a.patron).cmp(&pos(b.patron))));
    let mut o: Vec<Hallado> = Vec::new();
    for h in v {
        if o.last().is_none_or(|u| h.ini >= u.fin) { o.push(h); }
    }
    o
}

/// Tapa en `t` todo lo que tiene forma conocida y dice qué tapó ("un token de GitHub", …, sin repetir).
pub fn tapar(t: &str, personales: bool) -> (String, Vec<&'static str>) {
    tapar_si(t, &|p| personales || !p.personal)
}

/// Para el correo: las credenciales y las tarjetas se tapan; el IBAN, el DNI y el NIE no, porque leer una factura o un
/// trámite los necesita y son de quien escribe o recibe el correo.
pub fn tapar_correo(t: &str) -> (String, Vec<&'static str>) {
    tapar_si(t, &|p| !p.personal || p.nombre == "tarjeta")
}

/// Como `tapar`, solo con los patrones que `usar` acepta.
pub fn tapar_si(t: &str, usar: &dyn Fn(&Patron) -> bool) -> (String, Vec<&'static str>) {
    let h = buscar_si(t, usar);
    if h.is_empty() { return (t.to_string(), vec![]); }
    let mut o = String::with_capacity(t.len());
    let mut ult = 0;
    let mut que: Vec<&'static str> = Vec::new();
    for x in &h {
        o.push_str(&t[ult..x.ini]);
        // De una dirección con clave se deja ver el esquema: "postgres://•••".
        if x.patron.nombre == "url_con_clave" {
            let e = t[x.ini..x.fin].find("://").map_or(0, |i| i + 3);
            o.push_str(&t[x.ini..x.ini + e]);
        }
        o.push_str("•••");
        ult = x.fin;
        if !que.contains(&x.patron.que) { que.push(x.patron.que); }
    }
    o.push_str(&t[ult..]);
    (o, que)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Un cuerpo de prueba de `n` caracteres de `alfabeto`. Los ejemplos se arman al ejecutar, para que este fichero no
    /// lleve nada con forma de token (los detectores de secretos de GitHub no deben saltar con él).
    fn c(n: usize, alfabeto: &str) -> String { alfabeto.chars().cycle().take(n).collect() }
    const AN: &str = "aB3dE5fG7hJ9kL1mN2pQ4rS6tU8vW0xYz";
    const HEX: &str = "0a1b2c3d4e5f6789";
    const MAY: &str = "A1B2C3D4E5F6G7H8J9K0";

    /// Un ejemplo que debe casar con cada patrón de credencial, por su nombre.
    fn ejemplos() -> Vec<(&'static str, String)> {
        vec![
            ("clave_privada", ["-----BEGIN RSA ", "PRIVATE KEY-----"].concat()),
            ("anthropic", format!("{}{}", ["sk-", "ant-api03-"].concat(), c(40, AN))),
            ("openai_proyecto", format!("{}{}", ["sk-", "proj-"].concat(), c(48, AN))),
            ("openai_admin", format!("{}{}", ["sk-", "admin-"].concat(), c(48, AN))),
            ("stripe", format!("{}{}", ["sk_", "live_"].concat(), c(24, AN))),
            ("sk", format!("{}{}", "sk-", c(32, AN))),
            ("google", format!("{}{}", ["AI", "za"].concat(), c(35, AN))),
            ("google_oauth", format!("{}{}", ["ya", "29."].concat(), c(30, AN))),
            ("xai", format!("{}{}", ["xa", "i-"].concat(), c(48, AN))),
            ("groq", format!("{}{}", ["gs", "k_"].concat(), c(40, AN))),
            ("huggingface", format!("{}{}", ["h", "f_"].concat(), c(34, AN))),
            ("replicate", format!("{}{}", ["r", "8_"].concat(), c(34, AN))),
            ("perplexity", format!("{}{}", ["pp", "lx-"].concat(), c(48, AN))),
            ("databricks", format!("{}{}", ["da", "pi"].concat(), c(32, HEX))),
            ("hindsight", format!("{}{}", ["hs", "k_"].concat(), c(32, HEX))),
            ("aws", format!("{}{}", ["AK", "IA"].concat(), c(16, MAY))),
            ("aws_secreta", format!("aws_secret_access_key = {}", c(40, AN))),
            ("digitalocean", format!("{}{}", ["do", "p_v1_"].concat(), c(64, HEX))),
            ("github", format!("{}{}", ["gh", "p_"].concat(), c(36, AN))),
            ("gitlab", format!("{}{}", ["gl", "pat-"].concat(), c(20, AN))),
            ("npm", format!("{}{}", ["np", "m_"].concat(), c(36, AN))),
            ("pypi", format!("{}{}", ["pypi-", "AgEIcHlwaS5vcmc"].concat(), c(40, AN))),
            ("square", format!("{}{}", ["sq0", "atp-"].concat(), c(22, AN))),
            ("braintree", format!("{}{}${}", ["access_token", "$production$"].concat(), c(16, "a1b2c3"), c(32, HEX))),
            ("slack", format!("{}{}", ["xo", "xb-"].concat(), c(24, AN))),
            ("slack_webhook", format!("{}T{}/B{}/{}", ["https://hooks.", "slack.com/services/"].concat(), c(9, MAY), c(9, MAY), c(24, AN))),
            ("twilio", format!("{}{}", ["S", "K"].concat(), c(32, HEX))),
            ("sendgrid", format!("{}{}.{}", ["S", "G."].concat(), c(22, AN), c(43, AN))),
            ("mailgun", format!("{}{}", ["ke", "y-"].concat(), c(32, HEX))),
            ("discord", format!("M{}.{}.{}", c(23, AN), c(6, AN), c(27, AN))),
            ("telegram", format!("123456789:{}{}", ["A", "A"].concat(), c(33, AN))),
            ("shopify", format!("{}{}", ["shp", "at_"].concat(), c(32, HEX))),
            ("url_con_clave", format!("{}usuario:{}@db.ejemplo.org:5432/base", ["postgres", "://"].concat(), c(12, AN))),
            ("jwt", format!("{}{}.{}{}.{}", ["ey", "J"].concat(), c(20, AN), ["ey", "J"].concat(), c(20, AN), c(20, AN))),
        ]
    }

    #[test]
    fn cada_credencial_se_tapa() {
        let ej = ejemplos();
        for p in patrones().iter().filter(|p| !p.personal) {
            let (_, e) = ej.iter().find(|x| x.0 == p.nombre).unwrap_or_else(|| panic!("falta un ejemplo de {}", p.nombre));
            let linea = format!("    valor = \"{e}\"  # fin");
            let h = buscar(&linea, false);
            assert_eq!(h.len(), 1, "{}: {linea}", p.nombre);
            assert_eq!(h[0].patron.nombre, p.nombre, "{linea}");
            let (t, que) = tapar(&linea, false);
            assert!(!t.contains(&e[e.len().saturating_sub(12)..]), "{}: no se tapó: {t}", p.nombre);
            assert!(t.starts_with("    valor = \"") && t.ends_with("\"  # fin"), "{}: tapó de más: {t}", p.nombre);
            assert_eq!(que, vec![p.que]);
        }
    }

    #[test]
    fn datos_personales_con_su_control() {
        // Tarjeta de prueba de Visa (Luhn bien) y la misma con una cifra cambiada.
        assert_eq!(tapar("pago con 4111 1111 1111 1111 ayer", true).0, "pago con ••• ayer");
        assert!(buscar("pago con 4111 1111 1111 1112", true).is_empty());
        assert!(buscar("pedido 2026-12-20-0001 y 1234567890123", true).is_empty());
        // IBAN de ejemplo del Banco de España y uno con el control mal.
        assert_eq!(tapar("IBAN: ES91 2100 0418 4502 0005 1332.", true).0, "IBAN: •••.");
        assert!(buscar("ES92 2100 0418 4502 0005 1332", true).is_empty());
        // DNI y NIE con su letra; con la letra mal no.
        assert_eq!(tapar("DNI 12345678Z", true).0, "DNI •••");
        assert_eq!(tapar("NIE X1234567L", true).0, "NIE •••");
        assert!(buscar("DNI 12345678A", true).is_empty());
        assert_eq!(tapar("SSN 078-05-1120", true).0, "SSN •••");
        // Sin personales, solo credenciales.
        assert!(buscar("4111 1111 1111 1111", false).is_empty());
    }

    #[test]
    fn no_tapa_lo_que_no_es() {
        for l in ["let sk = skip_the_rest(); // task-ant-farm", "uuid 550e8400-e29b-41d4-a716-446655440000", "https://user@github.com/x/y",
                  "postgres://localhost:5432/base", "fecha 2026-12-20", "SKU-12", "version 1.2.3.4"] {
            assert!(buscar(l, true).is_empty(), "tapó: {l}");
        }
    }

    #[test]
    fn el_correo_tapa_claves_y_tarjetas_pero_no_el_iban() {
        let (t, que) = tapar_correo(&format!("Tu clave {}{} y la tarjeta 4111-1111-1111-1111. IBAN ES91 2100 0418 4502 0005 1332, DNI 12345678Z", ["gh", "p_"].concat(), c(36, AN)));
        assert_eq!(t, "Tu clave ••• y la tarjeta •••. IBAN ES91 2100 0418 4502 0005 1332, DNI 12345678Z");
        assert_eq!(que, vec!["un token de GitHub", "un número de tarjeta"]);
    }

    #[test]
    fn la_direccion_deja_ver_el_esquema() {
        let l = format!("DATABASE_URL={}u:{}@h/db", ["mysql", "://"].concat(), c(10, AN));
        assert_eq!(tapar(&l, false).0, "DATABASE_URL=mysql://•••");
    }
}
