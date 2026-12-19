//! The public shell contains no observations. The JSON routes require the
//! credential already configured for that listener.
use axum::{
    Router,
    http::{HeaderMap, StatusCode, Uri},
    routing::get,
};
use prometheus::Registry;

mod activity;

const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub fn live(app: Router, registry: Registry, auth: crate::access::Bearer) -> Router {
    let usage = get(move |headers: HeaderMap, uri: Uri| async move {
        if !auth.accepts(
            headers
                .get("authorization")
                .map(axum::http::HeaderValue::as_bytes),
        ) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        if uri.query().is_some() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let body = activity::snapshot(&registry).ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        Ok((
            [
                ("content-type", "application/json"),
                ("cache-control", "no-store"),
            ],
            body,
        ))
    });
    // Keep a single authorization and projection path for existing clients.
    let app = app
        .route("/api/v1/usage/live", usage.clone())
        .route("/api/v1/activity", usage);
    shell(app, "live")
}

pub fn history(app: Router) -> Router {
    shell(app, "history")
}

fn shell(mut app: Router, mode: &'static str) -> Router {
    let html = include_str!("dashboard/index.html").replace("{{mode}}", mode);
    for (path, kind, body) in [
        ("/", "text/html; charset=utf-8", html),
        (
            "/app.css",
            "text/css; charset=utf-8",
            include_str!("dashboard/app.css").to_owned(),
        ),
        (
            "/app.js",
            "text/javascript; charset=utf-8",
            include_str!("dashboard/app.js").to_owned(),
        ),
    ] {
        app = app.route(
            path,
            get(move || async move {
                (
                    [
                        ("content-type", kind),
                        ("cache-control", "no-store"),
                        ("content-security-policy", POLICY),
                        ("x-content-type-options", "nosniff"),
                        ("referrer-policy", "no-referrer"),
                    ],
                    body,
                )
            }),
        );
    }
    app
}

/// Bounded file-backed read on the explicitly authenticated live listener.
pub(crate) fn private_json(
    app: axum::Router,
    endpoint: &'static str,
    auth: crate::access::Bearer,
    render: impl Fn() -> crate::Result<serde_json::Value> + Clone + Send + Sync + 'static,
) -> axum::Router {
    use axum::{
        http::{HeaderMap, StatusCode, Uri},
        routing::get,
    };
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    app.route(
        endpoint,
        get(move |headers: HeaderMap, uri: Uri| {
            let slots = slots.clone();
            let render = render.clone();
            async move {
                if !auth.accepts(
                    headers
                        .get("authorization")
                        .map(axum::http::HeaderValue::as_bytes),
                ) {
                    return Err(StatusCode::UNAUTHORIZED);
                }
                if uri.query().is_some() {
                    return Err(StatusCode::BAD_REQUEST);
                }
                let permit = slots
                    .try_acquire_owned()
                    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
                let data = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    render()
                })
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                Ok((
                    [
                        ("content-type", "application/json"),
                        ("cache-control", "no-store"),
                    ],
                    data.to_string(),
                ))
            }
        }),
    )
}
