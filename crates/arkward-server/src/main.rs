//! Arkward's web server.
//!
//! Configuration comes from the environment (or a `.env` file in the working directory):
//! `DATABASE_URL`, `DISCORD_CLIENT_ID`, `DISCORD_CLIENT_SECRET` (required), `ARKWARD_PUBLIC_URL`
//! (default `https://arkward.lol`) and `ARKWARD_LISTEN` (default `127.0.0.1:8740`; Apache proxies
//! to it) and `ARKWARD_DATA_DIR` (default `data`, for raw upload files).

mod auth;
#[cfg(test)]
mod e2e;
mod pair;
mod upload;
mod util;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

use util::{App, Config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let url = std::env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    let listen: SocketAddr = std::env::var("ARKWARD_LISTEN")
        .unwrap_or_else(|_| "127.0.0.1:8740".into())
        .parse()?;
    let cfg = Config::from_env()?;

    let db = PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await?;
    sqlx::migrate!().run(&db).await?;
    tracing::info!("database ready, schema migrated");

    let http = reqwest::Client::builder()
        .user_agent(concat!("Arkward/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let app = App {
        db,
        cfg: Arc::new(cfg),
        http,
    };

    let router = router(app);

    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("listening on http://{listen}");
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn router(app: App) -> Router {
    Router::new()
        .route("/", get(|| page(include_str!("../static/index.html"))))
        .route("/pair", get(|| page(include_str!("../static/pair.html"))))
        .route(
            "/style.css",
            get(|| asset(include_str!("../static/style.css"), "text/css")),
        )
        .route(
            "/boat.svg",
            get(|| asset(include_str!("../static/boat.svg"), "image/svg+xml")),
        )
        .route("/api/health", get(health))
        .route("/api/auth/discord/login", get(auth::login))
        .route("/api/auth/discord/callback", get(auth::callback))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/me", get(auth::me))
        .route("/api/pair/start", post(pair::start))
        .route("/api/pair/info", get(pair::info))
        .route("/api/pair/approve", post(pair::approve))
        .route("/api/pair/poll", post(pair::poll))
        .route("/api/devices", get(pair::devices))
        .route("/api/devices/{id}", delete(pair::remove_device))
        .route("/api/upload", post(upload::upload))
        .route("/api/roster/delete", post(upload::delete_roster))
        .route("/api/device/unpair", post(upload::unpair))
        .layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(axum::middleware::map_response(security_headers))
        .with_state(app)
}

async fn page(html: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        html,
    )
        .into_response()
}

async fn asset(body: &'static str, kind: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, kind),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        body,
    )
        .into_response()
}

/// Headers on every response. `frame-ancestors 'none'` keeps the approval page out of other
/// sites' frames, so nobody can trick a player into clicking Approve.
async fn security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self'; \
             img-src 'self' https://cdn.discordapp.com; frame-ancestors 'none'; \
             base-uri 'none'; form-action 'self'",
        ),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::STRICT_TRANSPORT_SECURITY,
        HeaderValue::from_static("max-age=31536000"),
    );
    res
}

/// Liveness plus a database round trip.
async fn health(State(app): State<App>) -> Json<Value> {
    let db = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&app.db)
        .await
        .is_ok();
    Json(json!({ "ok": true, "db": db, "version": env!("CARGO_PKG_VERSION") }))
}
