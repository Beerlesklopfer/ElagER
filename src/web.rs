// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Serves the embedded web GUI (built from `frontend/` into `frontend/dist`).

use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "frontend/dist/"]
struct Assets;

pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(f) = Assets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        return ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], f.data).into_response();
    }
    // SPA fallback: unknown paths without file extension get index.html.
    if !path.contains('.') {
        if let Some(f) = Assets::get("index.html") {
            return ([(header::CONTENT_TYPE, "text/html; charset=utf-8".to_string())], f.data).into_response();
        }
    }
    (StatusCode::NOT_FOUND, "Nicht gefunden").into_response()
}

#[cfg(test)]
mod tests {
    /// The code reader of the camera window (WebAssembly) streams only with this type;
    /// otherwise the browser loads it the slower way.
    #[test]
    fn wasm_is_served_as_application_wasm() {
        assert_eq!(mime_guess::from_path("assets/scanread_wasm_bg-x.wasm").first_or_octet_stream().essence_str(), "application/wasm");
    }
}
