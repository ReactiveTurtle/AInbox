//! Public static Angular shell only. This does not authorize consumer/admin APIs.

use std::path::Path;

use axum::{Router, http::HeaderValue, response::Response};
use tower_http::services::{ServeDir, ServeFile};

pub(super) fn attach(router: Router, directory: &Path) -> Router {
    let public = Router::new()
        .route_service("/", ServeFile::new(directory.join("index.html")))
        .nest_service("/ui-assets", ServeDir::new(directory))
        .layer(axum::middleware::map_response(headers));
    // No SPA fallback on unknown API paths. /v1/unknown must remain a 404.
    router.merge(public)
}

async fn headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert("cache-control", HeaderValue::from_static("no-store"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("content-security-policy", HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; base-uri 'self'; frame-ancestors 'none'; object-src 'none'"));
    response
}
