//! Public static shell only. Browser requests use the existing scoped bearer.
use axum::{Router, routing::get};

const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub fn install(mut app: Router, enabled: bool, live: bool) -> Router {
    if !enabled {
        return app;
    }
    let html = include_str!("dashboard/index.html");
    for (path, kind, body) in [
        (
            "/",
            "text/html; charset=utf-8",
            if live {
                html.replace("data-mode=\"history\"", "data-mode=\"live\"")
            } else {
                html.to_owned()
            },
        ),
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
