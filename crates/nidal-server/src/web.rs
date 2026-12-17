//! Web UI embebida: fallback SPA, caché y cabeceras de seguridad (CSP con hashes).
//!
//! La UI (`web/build`, SvelteKit con adapter-static) se embebe al compilar. Si no se compiló,
//! `cargo build` funciona igual (`allow_missing`) y `/` explica cómo compilarla.

use std::borrow::Cow;
use std::sync::OnceLock;

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Response, StatusCode, Uri};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rust_embed::Embed;
use sha2::{Digest, Sha256};

#[derive(Embed)]
#[folder = "../../web/build"]
#[allow_missing = true]
struct Assets;

const INDEX: &str = "200.html";
const NOTICE: &str = "<!doctype html><html lang=\"es\"><meta charset=\"utf-8\"><title>Nidal</title>\
<body style=\"font-family:sans-serif;max-width:40em;margin:3em auto\"><h1>Nidal</h1>\
<p>La Web UI no est&aacute; incluida en este binario.</p>\
<p>Comp&iacute;lala con <code>cd web &amp;&amp; npm ci &amp;&amp; npm run build</code> y vuelve a \
compilar el servidor. La API sigue disponible en <code>/api/</code>.</p></body></html>";

/// Qué hay que servir para una ruta.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// Ruta de la API que no existe: 404 en JSON.
    Api404,
    /// Un fichero de la UI (sin `/` inicial).
    File(String),
    /// La página de la SPA (`200.html`).
    Index,
    NotFound,
}

/// Resuelve una ruta; `has` dice si el fichero está embebido.
pub fn resolve(path: &str, has: impl Fn(&str) -> bool) -> Target {
    if path == "/api" || path.starts_with("/api/") {
        return Target::Api404;
    }
    let rel = path.trim_start_matches('/');
    if rel.is_empty() {
        return Target::Index;
    }
    if rel
        .split('/')
        .any(|s| matches!(s, "." | "..") || s.contains(['\\', '\0']))
    {
        return Target::NotFound;
    }
    if has(rel) {
        return Target::File(rel.to_owned());
    }
    let last = rel.rsplit('/').next().unwrap_or(rel);
    if last.contains('.') {
        Target::NotFound
    } else {
        Target::Index
    }
}

/// `'sha256-…'` de cada `<script>` con contenido y sin `src`.
pub fn inline_script_hashes(html: &str) -> Vec<String> {
    let mut hashes = vec![];
    let mut rest = html;
    while let Some(start) = rest.find("<script") {
        rest = &rest[start + "<script".len()..];
        // `<scriptx>` no es un script.
        if !rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '>') {
            continue;
        }
        let Some(open_end) = rest.find('>') else {
            break;
        };
        let attrs = &rest[..open_end];
        let body = &rest[open_end + 1..];
        let Some(close) = body.find("</script") else {
            break;
        };
        let has_src = attrs
            .split_whitespace()
            .any(|a| a == "src" || a.starts_with("src="));
        if !has_src && !body[..close].is_empty() {
            let digest = Sha256::digest(&body.as_bytes()[..close]);
            hashes.push(format!("'sha256-{}'", STANDARD.encode(digest)));
        }
        rest = &body[close..];
    }
    hashes
}

fn csp(index_html: Option<&str>) -> String {
    let hashes = index_html.map(inline_script_hashes).unwrap_or_default();
    let scripts = std::iter::once("'self'".to_owned())
        .chain(hashes)
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "default-src 'self'; script-src {scripts}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; \
         worker-src 'self' blob:; object-src 'none'; base-uri 'self'; form-action 'self'; \
         frame-ancestors 'none'"
    )
}

/// Un fichero embebido, con lo necesario para responder.
pub struct Asset {
    data: Cow<'static, [u8]>,
    etag: String,
    mime: String,
}

fn lookup(path: &str) -> Option<Asset> {
    let f = Assets::get(path)?;
    let etag = format!(
        "\"{}\"",
        f.metadata
            .sha256_hash()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    Some(Asset {
        data: f.data,
        etag,
        mime: f.metadata.mimetype().to_owned(),
    })
}

fn security_headers(h: &mut HeaderMap, csp: &str) {
    const COOP: HeaderName = HeaderName::from_static("cross-origin-opener-policy");
    if let Ok(v) = HeaderValue::from_str(csp) {
        h.insert(CONTENT_SECURITY_POLICY, v);
    }
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(COOP, HeaderValue::from_static("same-origin"));
}

fn respond(
    method: &Method,
    path: &str,
    req_headers: &HeaderMap,
    get: &dyn Fn(&str) -> Option<Asset>,
    csp: &str,
) -> Response<Body> {
    let mut res = Response::new(Body::empty());
    let target = resolve(path, |p| get(p).is_some());
    if target == Target::Api404 {
        *res.status_mut() = StatusCode::NOT_FOUND;
        res.headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        *res.body_mut() = Body::from(r#"{"error":"no encontrado"}"#);
        return res;
    }
    security_headers(res.headers_mut(), csp);
    if !matches!(*method, Method::GET | Method::HEAD) {
        *res.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
        return res;
    }
    let (asset, immutable) = match &target {
        Target::File(p) => (get(p), p.starts_with("_app/immutable/")),
        Target::Index => (get(INDEX), false),
        _ => (None, false),
    };
    let h = res.headers_mut();
    let Some(asset) = asset else {
        // Sin UI compilada, `/` explica cómo hacerlo; el resto es un 404.
        if target == Target::Index {
            h.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            );
            h.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            *res.body_mut() = Body::from(NOTICE);
        } else {
            *res.status_mut() = StatusCode::NOT_FOUND;
        }
        return res;
    };
    if let Ok(v) = HeaderValue::from_str(&asset.mime) {
        h.insert(CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&asset.etag) {
        h.insert(ETAG, v);
    }
    h.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(if immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    let fresh = req_headers
        .get(IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == asset.etag));
    if fresh {
        *res.status_mut() = StatusCode::NOT_MODIFIED;
    } else if *method == Method::GET {
        *res.body_mut() = Body::from(asset.data.into_owned());
    }
    res
}

/// Manejador de fallback de la aplicación: todo lo que no es API va a la UI.
pub async fn serve(method: Method, uri: Uri, headers: HeaderMap) -> Response<Body> {
    // Se calcula una vez: los hashes cambian en cada compilación de la UI.
    static CSP: OnceLock<String> = OnceLock::new();
    let csp = CSP.get_or_init(|| {
        let index = Assets::get(INDEX);
        csp(index
            .as_ref()
            .and_then(|f| std::str::from_utf8(&f.data).ok()))
    });
    respond(&method, uri.path(), &headers, &lookup, csp)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axum::body::to_bytes;

    use super::*;

    fn has(p: &str) -> bool {
        ["favicon.png", "_app/immutable/a.js", "robots.txt"].contains(&p)
    }

    #[test]
    fn resolve_table() {
        use Target::*;
        let file = |s: &str| File(s.to_owned());
        for (path, want) in [
            ("/", Index),
            ("/vms", Index),
            ("/vms/abc-123", Index),
            ("/login", Index),
            ("/favicon.png", file("favicon.png")),
            ("/_app/immutable/a.js", file("_app/immutable/a.js")),
            ("/robots.txt", file("robots.txt")),
            ("/no-existe.js", NotFound),
            ("/_app/immutable/b.js", NotFound),
            ("/../etc/passwd", NotFound),
            ("/a/../b", NotFound),
            ("/./x", NotFound),
            ("/a\\b", NotFound),
            ("/api", Api404),
            ("/api/x", Api404),
            ("/api/instances/1/console/vnc", Api404),
            ("/apix", Index),
        ] {
            assert_eq!(resolve(path, has), want, "{path}");
        }
    }

    #[test]
    fn inline_script_hashes_skip_external_and_empty_scripts() {
        let inline = "\n\t\t\t{ const x = 1; }\n\t\t";
        let html = format!(
            "<html><head><script src=\"/a.js\"></script><script type=\"module\" src=\"/b.js\"></script>\
             </head><body><script>{inline}</script><script></script><scripty>no</scripty></body></html>"
        );
        let want = format!(
            "'sha256-{}'",
            STANDARD.encode(Sha256::digest(inline.as_bytes()))
        );
        assert_eq!(inline_script_hashes(&html), vec![want.clone()]);
        let csp = csp(Some(&html));
        assert!(csp.contains(&format!("script-src 'self' {want};")), "{csp}");
        assert!(csp.contains("frame-ancestors 'none'") && csp.contains("object-src 'none'"));
        assert!(super::csp(None).contains("script-src 'self';"));
    }

    fn fake(files: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<Asset> {
        let map: HashMap<_, _> = files.iter().copied().collect();
        move |p| {
            map.get(p).map(|c| Asset {
                data: Cow::Borrowed(c.as_bytes()),
                etag: format!("\"etag-{p}\""),
                mime: if p.ends_with(".html") {
                    "text/html"
                } else {
                    "text/javascript"
                }
                .into(),
            })
        }
    }

    async fn call(
        get: &dyn Fn(&str) -> Option<Asset>,
        method: Method,
        path: &str,
        inm: Option<&str>,
    ) -> (Response<Body>, String) {
        let mut h = HeaderMap::new();
        if let Some(v) = inm {
            h.insert(IF_NONE_MATCH, HeaderValue::from_str(v).unwrap());
        }
        let res = respond(&method, path, &h, get, "default-src 'self'");
        let (parts, body) = res.into_parts();
        let text = String::from_utf8_lossy(&to_bytes(body, usize::MAX).await.unwrap()).into_owned();
        (Response::from_parts(parts, Body::empty()), text)
    }

    #[tokio::test]
    async fn without_a_built_ui_root_shows_the_notice() {
        let get = fake(&[]);
        let (res, body) = call(&get, Method::GET, "/", None).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(body.contains("npm run build"), "{body}");
        assert!(res.headers().contains_key(CONTENT_SECURITY_POLICY));
        let (res, _) = call(&get, Method::GET, "/vms/x", None).await;
        assert_eq!(res.status(), StatusCode::OK);
        let (res, _) = call(&get, Method::GET, "/x.js", None).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn serves_files_with_cache_etag_and_security_headers() {
        let get = fake(&[
            ("200.html", "<html>"),
            ("_app/immutable/a.js", "1"),
            ("r.js", "2"),
        ]);
        let (res, body) = call(&get, Method::GET, "/vms/x", None).await;
        assert_eq!((res.status(), body.as_str()), (StatusCode::OK, "<html>"));
        let h = res.headers();
        assert_eq!(h[CACHE_CONTROL], "no-cache");
        assert_eq!(h[CONTENT_TYPE], "text/html");
        for name in [
            "content-security-policy",
            "x-content-type-options",
            "referrer-policy",
            "x-frame-options",
            "cross-origin-opener-policy",
        ] {
            assert!(h.contains_key(name), "{name}");
        }
        assert_eq!(h[X_FRAME_OPTIONS], "DENY");

        let (res, _) = call(&get, Method::GET, "/_app/immutable/a.js", None).await;
        assert_eq!(
            res.headers()[CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        let (res, body) = call(&get, Method::GET, "/r.js", Some("\"etag-r.js\"")).await;
        assert_eq!(
            (res.status(), body.as_str()),
            (StatusCode::NOT_MODIFIED, "")
        );
        let (res, _) = call(&get, Method::GET, "/r.js", Some("\"otro\"")).await;
        assert_eq!(res.status(), StatusCode::OK);
        let (res, body) = call(&get, Method::HEAD, "/r.js", None).await;
        assert_eq!((res.status(), body.as_str()), (StatusCode::OK, ""));
        let (res, _) = call(&get, Method::POST, "/r.js", None).await;
        assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn unknown_api_paths_are_json_404() {
        let get = fake(&[("200.html", "<html>")]);
        for method in [Method::GET, Method::POST] {
            let (res, body) = call(&get, method, "/api/nope", None).await;
            assert_eq!(res.status(), StatusCode::NOT_FOUND);
            assert_eq!(res.headers()[CONTENT_TYPE], "application/json");
            assert!(body.contains("error"), "{body}");
        }
    }
}
