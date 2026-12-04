//! Embedded frontend: the whole Vite `dist/` lives inside the binary and is
//! served with pre-compressed `.br` / `.gz` variants when they were built.

use axum::http::{header, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "web/dist"]
struct Assets;

pub async fn handler(uri: Uri, headers: axum::http::HeaderMap) -> Response {
    let raw = uri.path();
    let decoded = percent_encoding::percent_decode_str(raw)
        .decode_utf8_lossy()
        .to_string();
    let path = decoded.trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };

    match Assets::get(path) {
        Some(asset) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let etag = format!("\"{}\"", hex(&asset.metadata.sha256_hash()));
            if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
                if inm.split(',').any(|t| t.trim() == etag) {
                    return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
                }
            }
            let accept = headers
                .get(header::ACCEPT_ENCODING)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let (body, encoding) = pick_encoding(path, asset.data.as_ref(), accept);
            let mut res = body.into_response();
            let h = res.headers_mut();
            h.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_str(mime.as_ref())
                    .unwrap_or(HeaderValue::from_static("application/octet-stream")),
            );
            h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            if let Ok(v) = HeaderValue::from_str(&etag) {
                h.insert(header::ETAG, v);
            }
            if let Some(enc) = encoding {
                h.insert(header::CONTENT_ENCODING, HeaderValue::from_static(enc));
            }
            // Hashed assets are immutable; everything else revalidates cheaply.
            let cache = if path.starts_with("assets/") && path.contains('.') {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
            res
        }
        None => {
            // SPA fallback: unknown paths render the app shell.
            match Assets::get("index.html") {
                Some(index) => {
                    let mut res = index.data.to_vec().into_response();
                    res.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("text/html; charset=utf-8"),
                    );
                    res.headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
                    res
                }
                None => (
                    StatusCode::NOT_FOUND,
                    "frontend is not embedded in this binary — run ./build.sh",
                )
                    .into_response(),
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Prefer a pre-compressed sibling (`<path>.br` / `<path>.gz`) when the client
/// accepts it; otherwise serve the original bytes untouched.
fn pick_encoding(
    path: &str,
    data: &[u8],
    accept: &str,
) -> (axum::body::Body, Option<&'static str>) {
    let accepts = |needle: &str| {
        accept
            .split(',')
            .any(|p| p.trim().split(';').next().unwrap_or("") == needle)
    };
    if accepts("br") {
        if let Some(a) = Assets::get(&format!("{path}.br")) {
            return (a.data.to_vec().into(), Some("br"));
        }
    }
    if accepts("gzip") {
        if let Some(a) = Assets::get(&format!("{path}.gz")) {
            return (a.data.to_vec().into(), Some("gzip"));
        }
    }
    (data.to_vec().into(), None)
}
