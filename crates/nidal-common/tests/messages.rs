//! Todo lo que Nidal le dice al usuario tiene su inglés en `web/src/lib/i18n/messages.json`
//! (docs/fase69-plan.md): aquí se buscan los mensajes en el código.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, TokenStream, TokenTree};

/// Lo que no ve el usuario: el diario del servicio, las consultas y lo que solo sale si hay un fallo.
const SKIP: &[&str] = &[
    "trace",
    "debug",
    "info",
    "warn",
    "error",
    "info_span",
    "expect",
    "panic",
    "unreachable",
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "query",
    "query_as",
    "query_scalar",
    "query_as_unchecked",
];
/// Lo que va siempre al usuario, parezca español o no.
const SHOWN: &[&str] = &[
    "bail",
    "anyhow",
    "ensure",
    "context",
    "with_context",
    "Conflict",
    "NotFound",
    "Forbidden",
    "TooLarge",
    "message",
];
/// Órdenes, ficheros y consultas: empiezan así.
const CODE: &[&str] = &[
    "#",
    "-",
    "/",
    " && ",
    "[Unit]",
    "{NOTE}",
    "ExecStopPost=",
    "mount -t ",
    "ip link ",
    "link ",
    "qdisc ",
    "table ",
    "stty ",
    "set -",
    "apt-get ",
    "drive_",
    "{proto} dport",
    "INSERT ",
    "UPDATE ",
    "DELETE ",
    "waiting_store ",
    "M{x}",
];
/// Iguales en los dos idiomas.
const SAME: &[&str] = &[
    "Error: ",
    "No space left",
    "dumpe2fs",
    "stdin",
    "pause",
    "reset",
    "resume",
    "local",
    "cpu.stat",
    "Cloudflare",
    "DuckDNS",
    "no such table",
    "{cmd}: {e}",
    "{status}: {msg}",
    "«{}»",
    "error: {e:#}",
    "HTTP: {0}",
    "JSON: {0}",
    "QEMU: {}",
    "QMP {class}: {desc}",
];
/// Las que se ven sueltas, sin otra palabra que las delate.
const ONE_WORD: &[&str] = &["descargada", "hibernarla"];
const SPANISH: &str = " a al algo antes aquí así aún como con contra cada cuando de del desde donde e el ella en \
    entre es esa ese eso esta este está están falta fue ha hace hasta hay la las le lo los más muy ni no nodo o \
    otra otro para pero por porque primero puede que se sea si sin sobre solo son su sus también te tiene todo tu \
    un una uno usa va ya y borrada clonando comprobado comprobada contenedor copia copiando deben demasiada demasiadas \
    demasiado demasiados descargando descargados desconocido detenida disco exige hibernando inesperado iniciada larga \
    llave mandando migrando quitada reiniciada tarea verificado ";

fn is_spanish(s: &str) -> bool {
    ONE_WORD.contains(&s)
        || s.chars()
            .any(|c| "áéíóúüñ¿¡«»".contains(c.to_ascii_lowercase()))
        || s.contains(' ')
            && s.split(|c: char| !c.is_alphabetic())
                .any(|w| !w.is_empty() && SPANISH.contains(&format!(" {} ", w.to_lowercase())))
}

fn walk(tokens: TokenStream, shown: bool, found: &mut Vec<String>) {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let mut name = String::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                // Un atributo; `#[cfg(test)]` se lleva también lo que sigue, hasta su bloque o su `;`.
                let at =
                    i + 1 + usize::from(matches!(tokens.get(i + 1), Some(TokenTree::Punct(_))));
                if let Some(TokenTree::Group(g)) = tokens.get(at) {
                    i = at;
                    let attr = g.stream().to_string().replace(' ', "");
                    if attr.starts_with("error(") {
                        // De thiserror: es el mensaje.
                        walk(g.stream().into_iter().skip(1).collect(), true, found);
                    }
                    if attr == "cfg(test)" {
                        while i + 1 < tokens.len() {
                            i += 1;
                            match &tokens[i] {
                                TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => break,
                                TokenTree::Punct(p) if p.as_char() == ';' => break,
                                _ => {}
                            }
                        }
                    }
                }
            }
            TokenTree::Ident(id) => name = id.to_string(),
            TokenTree::Group(g) => {
                let code = g.delimiter() == Delimiter::Brace;
                if code || !SKIP.contains(&name.as_str()) {
                    walk(
                        g.stream(),
                        !code && (shown || SHOWN.contains(&name.as_str())),
                        found,
                    );
                }
                name.clear();
            }
            TokenTree::Literal(l) => {
                if let Ok(s) = syn::parse_str::<syn::LitStr>(&l.to_string()) {
                    let s = s.value();
                    let shown = shown || name == "message";
                    let code = CODE.iter().any(|c| s.starts_with(c)) || SAME.contains(&s.as_str());
                    let words = s.chars().filter(|c| c.is_alphabetic()).count() > 3;
                    if !code && (is_spanish(&s) || shown && words) {
                        found.push(s);
                    }
                }
            }
            TokenTree::Punct(p) if ";,".contains(p.as_char()) => name.clear(),
            TokenTree::Punct(_) => {}
        }
        i += 1;
    }
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("testutil.rs") {
            out.push(p);
        }
    }
}

/// Cada mensaje del código y dónde está. Van también las descripciones de las unidades, que salen en «Servicios».
fn messages() -> BTreeMap<String, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut all = BTreeMap::new();
    for krate in ["nidal-common", "nidal-agent", "nidal-control", "nidal-cli"] {
        let mut files = vec![];
        sources(&root.join(krate).join("src"), &mut files);
        for f in files {
            let code: TokenStream = std::fs::read_to_string(&f).unwrap().parse().unwrap();
            let mut found = vec![];
            walk(code, false, &mut found);
            let file = f.strip_prefix(root).unwrap().display().to_string();
            all.extend(found.into_iter().map(|m| (m, file.clone())));
        }
    }
    for e in std::fs::read_dir(root.join("../packaging/deb")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "service") {
            let unit = std::fs::read_to_string(&p).unwrap();
            let about = unit
                .lines()
                .find_map(|l| l.strip_prefix("Description="))
                .unwrap();
            all.insert(about.to_owned(), p.display().to_string());
        }
    }
    all
}

fn catalog() -> BTreeMap<String, String> {
    serde_json::from_str(include_str!("../../../web/src/lib/i18n/messages.json")).unwrap()
}

#[test]
fn every_message_is_in_english_too() {
    let (all, catalog) = (messages(), catalog());
    let missing: Vec<_> = all
        .iter()
        .filter(|(m, _)| !catalog.contains_key(*m))
        .map(|(m, file)| format!("{file}: {m:?}"))
        .collect();
    assert!(
        missing.is_empty(),
        "falta su inglés en messages.json:\n{}",
        missing.join("\n")
    );
    let old: Vec<_> = catalog.keys().filter(|m| !all.contains_key(*m)).collect();
    assert!(
        old.is_empty(),
        "ya no están en el código, quítalos de messages.json: {old:#?}"
    );
}

/// Los huecos (nombres, cifras) son los mismos en los dos idiomas.
#[test]
fn both_languages_have_the_same_holes() {
    let holes = |s: &str| {
        let s = s.replace("{{", "").replace("}}", "");
        let mut all: Vec<_> = s
            .split('{')
            .skip(1)
            .map(|h| h.split('}').next().unwrap().to_owned())
            .collect();
        all.sort();
        all
    };
    for (es, en) in catalog() {
        assert_eq!(holes(&es), holes(&en), "{es}");
        assert!(
            !en.trim().is_empty() && !en.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ', '«', '¿']),
            "{en}"
        );
    }
}
